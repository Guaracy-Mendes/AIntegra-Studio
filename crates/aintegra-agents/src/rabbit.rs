//! RabbitMQ (AMQP 0-9-1): `rabbit.publish` sends the body (or `message`) to an exchange/queue; `rabbit.get`
//! pulls a single message from a queue (basic.get, acked on success) so polling workflows need no consumer process.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use lapin::{options::*, types::FieldTable, BasicProperties, Connection, ConnectionProperties};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) { r.register(Publish).register(Get); }

async fn channel(ctx: &AgentCtx) -> Result<(Connection, lapin::Channel), AgentError> {
    let url = ctx.require_str("url")?.to_string();
    let redact = |m: String| m.replace(&url, "<url>");
    let con = Connection::connect(&url, ConnectionProperties::default()).await.map_err(|e| AgentError::new("AMQP_CONNECT", redact(e.to_string())).retryable())?;
    let ch = con.create_channel().await.map_err(|e| AgentError::new("AMQP_ERROR", redact(e.to_string())).retryable())?;
    Ok((con, ch))
}

fn amqp_err(e: lapin::Error) -> AgentError { AgentError::new("AMQP_ERROR", e.to_string()).retryable() }

pub struct Publish;
#[async_trait]
impl Agent for Publish {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("rabbit.publish", "RabbitMQ publish", "Connectors", "Publish a message to an exchange or queue").schema(json!({
            "type":"object","required":["url"],"properties":{"url":{"type":"string","description":"amqp://user:pass@host:5672/%2f — use ${secret.name}"},
            "exchange":{"type":"string"},"routing_key":{"type":"string","description":"queue name when exchange is empty"},"message":{},"declare_queue":{"type":"boolean"},"persistent":{"type":"boolean"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        if c.get("url").and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push("`url` is required".to_string()); }
        if c.get("routing_key").and_then(|v| v.as_str()).unwrap_or("").is_empty() && c.get("exchange").and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push("`routing_key` or `exchange` is required".to_string()); }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let (con, ch) = channel(ctx).await?;
        let (exchange, key) = (ctx.cfg_str_or("exchange", ""), ctx.cfg_str_or("routing_key", ""));
        if ctx.config.get("declare_queue").and_then(|v| v.as_bool()).unwrap_or(false) && exchange.is_empty() {
            ch.queue_declare(key.into(), QueueDeclareOptions { durable: true, ..Default::default() }, FieldTable::default()).await.map_err(amqp_err)?;
        }
        let payload = serde_json::to_vec(ctx.config.get("message").unwrap_or(&input.body)).unwrap_or_default();
        let props = BasicProperties::default().with_content_type("application/json".into()).with_delivery_mode(if ctx.config.get("persistent").and_then(|v| v.as_bool()).unwrap_or(true) { 2 } else { 1 })
            .with_correlation_id(input.correlation_id.clone().unwrap_or_default().into());
        ctx.info(format!("publish exchange='{exchange}' key='{key}' ({} bytes)", payload.len()));
        let confirm = ch.basic_publish(exchange.into(), key.into(), BasicPublishOptions::default(), &payload, props).await.map_err(amqp_err)?;
        confirm.await.map_err(amqp_err)?;
        let _ = con.close(200, "done".into()).await;
        Ok(input.with_body(json!({"published": true, "bytes": payload.len()})))
    }
}

/// Fetch (and ack) one message; `None` when the queue is empty. Used by the queue-polling trigger.
pub async fn fetch_one(url: &str, queue: &str) -> Result<Option<Value>, AgentError> {
    let redact = |m: String| m.replace(url, "<url>");
    let con = Connection::connect(url, ConnectionProperties::default()).await.map_err(|e| AgentError::new("AMQP_CONNECT", redact(e.to_string())).retryable())?;
    let ch = con.create_channel().await.map_err(amqp_err)?;
    let msg = ch.basic_get(queue.into(), BasicGetOptions { no_ack: false }).await.map_err(amqp_err)?;
    let out = match msg {
        None => None,
        Some(m) => {
            let text = String::from_utf8_lossy(&m.delivery.data).to_string();
            m.delivery.ack(BasicAckOptions::default()).await.map_err(amqp_err)?;
            Some(serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)))
        }
    };
    let _ = con.close(200, "done".into()).await;
    Ok(out)
}

pub struct Get;
#[async_trait]
impl Agent for Get {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("rabbit.get", "RabbitMQ get", "Connectors", "Take one message from a queue (null body when empty)")
            .schema(json!({"type":"object","required":["url","queue"],"properties":{"url":{"type":"string"},"queue":{"type":"string"}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let (con, ch) = channel(ctx).await?;
        let msg = ch.basic_get(ctx.require_str("queue")?.into(), BasicGetOptions { no_ack: false }).await.map_err(amqp_err)?;
        let out = match msg {
            None => json!({"message": null, "empty": true}),
            Some(m) => {
                let text = String::from_utf8_lossy(&m.delivery.data).to_string();
                let parsed = serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text));
                m.delivery.ack(BasicAckOptions::default()).await.map_err(amqp_err)?;
                json!({"message": parsed, "empty": false})
            }
        };
        let _ = con.close(200, "done".into()).await;
        Ok(input.with_body(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    #[tokio::test]
    async fn publish_then_get_roundtrip() {
        let Ok(url) = std::env::var("AINTEGRA_TEST_AMQP_URL") else { eprintln!("skipped: no AINTEGRA_TEST_AMQP_URL"); return };
        let q = format!("aintegra-test-{}", aintegra_core::new_id("q"));
        let inp = Envelope::new("e", json!({"order": 7}));
        let p = Publish.execute(&ctx(json!({"url": url, "routing_key": q, "declare_queue": true})), inp).await.unwrap();
        assert_eq!(p.body["published"], true);
        let g = Get.execute(&ctx(json!({"url": url, "queue": q})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(g.body, json!({"message": {"order": 7}, "empty": false}));
        let again = Get.execute(&ctx(json!({"url": url, "queue": q})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(again.body["empty"], true);
    }
    #[test]
    fn validation() {
        assert!(Publish.validate(&json!({"url":"amqp://x"})).is_err());
        assert!(Publish.validate(&json!({"url":"amqp://x","routing_key":"q"})).is_ok());
    }
    #[tokio::test]
    async fn unreachable_broker_is_retryable_and_hides_credentials() {
        let url = "amqp://u:hunter2@127.0.0.1:1/%2f";
        let e = Publish.execute(&ctx(json!({"url": url, "routing_key": "q"})), Envelope::new("e", json!(1))).await.unwrap_err();
        assert!(e.retryable && !e.message.contains("hunter2"), "{}", e.message);
    }
}

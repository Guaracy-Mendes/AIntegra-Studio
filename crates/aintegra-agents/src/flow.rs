//! Trigger pass-through agents and simple flow agents (respond, delay). Control flow that needs
//! graph awareness (decision, loop, try/catch, parallel) is executed by the engine.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;

pub fn register(r: &mut Registry) {
    for (id, label, desc) in [
        ("trigger.webhook", "Webhook", "HTTP endpoint that starts the workflow"),
        ("trigger.manual", "Manual", "Run from the UI or API"),
        ("trigger.schedule", "Schedule", "Cron or interval"),
        ("trigger.wf", "Workflow event", "Started by another workflow"),
        ("trigger.file", "File watcher", "One execution per file appearing in a folder (dir, pattern, poll_ms, after: delete|move)"),
        ("trigger.kafka", "Kafka consumer", "One execution per record (brokers, topic, partition, from: latest|earliest, poll_ms)"),
        ("trigger.db", "Database poll", "One execution per new row of a PostgreSQL query (url, query, cursor_column, poll_ms)"),
        ("trigger.rabbit", "RabbitMQ consumer", "One execution per message taken from a queue (url, queue, poll_ms)"),
    ] { r.register(Trigger { id, label, desc }); }
    r.register(Respond).register(Delay).register(MockSource);
}

/// Triggers *produce* the initial envelope; the ingress builds it, the agent normalises it.
pub struct Trigger { id: &'static str, label: &'static str, desc: &'static str }
#[async_trait]
impl Agent for Trigger {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new(self.id, self.label, "Triggers", self.desc).schema(json!({"type":"object","properties":{
            "path":{"type":"string"},"method":{"enum":["POST","PUT","GET"]},"auth":{"type":"string"},"secret":{"type":"string"},"cron":{"type":"string"}}}))
    }
    async fn execute(&self, _ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> { Ok(input) }
}

pub struct Respond;
#[async_trait]
impl Agent for Respond {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("flow.respond", "Respond", "Flow control", "Return a response to the caller of a sync workflow")
            .schema(json!({"type":"object","properties":{"status":{},"body":{},"headers":{"type":"object"}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let status = match ctx.config.get("status") { Some(Value::Number(n)) => n.as_u64().unwrap_or(200), Some(Value::String(s)) => s.parse().unwrap_or(200), _ => 200 };
        let mut out = match ctx.config.get("body") {
            Some(Value::String(s)) if s.trim_start().starts_with('{') || s.trim_start().starts_with('[') => input.with_body(serde_json::from_str(s).unwrap_or(Value::String(s.clone()))),
            Some(b) => input.with_body(b.clone()),
            None => input,
        };
        out.attributes.insert("http".into(), json!({"status": status}));
        if let Some(h) = ctx.config.get("headers").and_then(|v| v.as_object()) { for (k, v) in h { out.headers.insert(k.clone(), v.clone()); } }
        Ok(out)
    }
}

pub struct Delay;
#[async_trait]
impl Agent for Delay {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("flow.delay", "Delay", "Flow control", "Wait before continuing").schema(json!({"type":"object","properties":{"ms":{"type":"integer"}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let ms = ctx.config.get("ms").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0).min(60_000);
        tokio::time::sleep(Duration::from_millis(ms)).await;
        Ok(input)
    }
}

pub struct MockSource;
#[async_trait]
impl Agent for MockSource {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("mock.source", "Mock source", "Mock & Test", "Emit fixed data").schema(json!({"type":"object","properties":{"data":{}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        Ok(input.with_body(ctx.config.get("data").cloned().unwrap_or(Value::Null)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    #[tokio::test] async fn respond_sets_status_and_body() {
        let o = Respond.execute(&ctx(json!({"status": "202", "body": "{\"ok\":true}"})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(o.attributes["http"]["status"], 202);
        assert_eq!(o.body, json!({"ok": true}));
    }
    #[tokio::test] async fn mock_source_emits_data() {
        let o = MockSource.execute(&ctx(json!({"data": [1, 2]})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(o.body, json!([1, 2]));
    }
}

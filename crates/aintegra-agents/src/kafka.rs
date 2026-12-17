//! Kafka over the native protocol (pure Rust client, no librdkafka): `kafka.produce` and `kafka.consume`
//! (read a batch from a partition at an offset). Plaintext brokers only for now.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use chrono::Utc;
use rskafka::{client::{partition::{Compression, OffsetAt, UnknownTopicHandling}, ClientBuilder}, record::Record};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub fn register(r: &mut Registry) { r.register(Produce).register(Consume); }

/// Client with optional TLS (`tls: true`, built-in roots plus an optional `ca_cert` PEM) and SASL (`sasl_username` / `sasl_password`,
/// mechanism `PLAIN` by default or `SCRAM-SHA-256` / `SCRAM-SHA-512`).
async fn build_client(cfg: &Value, brokers: Vec<String>) -> Result<rskafka::client::Client, AgentError> {
    use rskafka::client::SaslConfig;
    let mut b = ClientBuilder::new(brokers);
    if cfg.get("tls").and_then(|v| v.as_bool()).unwrap_or(false) {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        if let Some(pem) = cfg.get("ca_cert").and_then(|v| v.as_str()) {
            use rustls::pki_types::{pem::PemObject, CertificateDer};
            for c in CertificateDer::pem_slice_iter(pem.as_bytes()) { roots.add(c.map_err(|e| AgentError::config(format!("bad ca_cert: {e}")))?).map_err(|e| AgentError::config(format!("bad ca_cert: {e}")))?; }
        }
        let cfg = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions()
            .map_err(|e| AgentError::config(e.to_string()))?.with_root_certificates(roots).with_no_client_auth();
        b = b.tls_config(std::sync::Arc::new(cfg));
    }
    if let Some(user) = cfg.get("sasl_username").and_then(|v| v.as_str()) {
        let cred = rskafka::client::Credentials::new(user.to_string(), cfg.get("sasl_password").and_then(|v| v.as_str()).unwrap_or("").to_string());
        b = b.sasl_config(match cfg.get("sasl_mechanism").and_then(|v| v.as_str()).unwrap_or("PLAIN") { "PLAIN" => SaslConfig::Plain(cred), "SCRAM-SHA-256" => SaslConfig::ScramSha256(cred), "SCRAM-SHA-512" => SaslConfig::ScramSha512(cred), m => return Err(AgentError::config(format!("unsupported sasl_mechanism `{m}`"))) });
    }
    tokio::time::timeout(std::time::Duration::from_secs(10), b.build()).await.map_err(|_| AgentError::new("TIMEOUT", "Kafka connect timed out").retryable())?.map_err(net)
}

fn brokers(ctx: &AgentCtx) -> Result<Vec<String>, AgentError> {
    let b = ctx.require_str("brokers")?;
    Ok(b.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect())
}
fn net(e: impl std::fmt::Display) -> AgentError { AgentError::new("KAFKA_ERROR", e.to_string()).retryable() }
fn partition(ctx: &AgentCtx) -> i32 { ctx.config.get("partition").and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(0) as i32 }

/// Connects and (optionally) creates the topic first, so a fresh broker works without manual setup.
async fn open(ctx: &AgentCtx) -> Result<rskafka::client::partition::PartitionClient, AgentError> {
    let topic = ctx.require_str("topic")?.to_string();
    let c = build_client(&ctx.config, brokers(ctx)?).await?;
    if ctx.config.get("create_topic").and_then(|v| v.as_bool()).unwrap_or(true) {
        if let Ok(list) = c.list_topics().await { if !list.iter().any(|t| t.name == topic) {
            let _ = c.controller_client().map_err(net)?.create_topic(&topic, 1, 1, 5_000).await; // racing creators are fine
        } }
    }
    c.partition_client(topic, partition(ctx), UnknownTopicHandling::Retry).await.map_err(net)
}

pub struct Produce;
#[async_trait]
impl Agent for Produce {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("kafka.produce", "Kafka produce", "Connectors", "Publish a record to a topic").schema(json!({
            "type":"object","required":["brokers","topic"],"properties":{"brokers":{"type":"string","description":"host:port[,host:port]"},"topic":{"type":"string"},
            "key":{"type":"string"},"value":{},"headers":{"type":"object"},"partition":{"type":"integer"},"create_topic":{"type":"boolean"},"tls":{"type":"boolean"},"ca_cert":{"type":"string"},"sasl_username":{"type":"string"},"sasl_password":{"type":"string"},"sasl_mechanism":{"enum":["PLAIN","SCRAM-SHA-256","SCRAM-SHA-512"]}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let value = ctx.config.get("value").unwrap_or(&input.body);
        let bytes = match value { Value::String(s) => s.clone().into_bytes(), o => serde_json::to_vec(o).unwrap_or_default() };
        let headers: BTreeMap<String, Vec<u8>> = ctx.config.get("headers").and_then(|h| h.as_object()).map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().map(|s| s.as_bytes().to_vec()).unwrap_or_else(|| v.to_string().into_bytes()))).collect()).unwrap_or_default();
        let rec = Record { key: ctx.cfg_str("key").map(|k| k.as_bytes().to_vec()), value: Some(bytes), headers, timestamp: Utc::now() };
        let pc = open(ctx).await?;
        let offsets = pc.produce(vec![rec], Compression::NoCompression).await.map_err(net)?;
        ctx.info(format!("produced to {} at offset {}", ctx.require_str("topic")?, offsets[0]));
        Ok(input.with_body(json!({"topic": ctx.require_str("topic")?, "partition": partition(ctx), "offset": offsets[0]})))
    }
}

/// For triggers: read from `offset` (None = start at the end of the log) and return the records with the next offset.
pub async fn poll(cfg: &Value, brokers: &str, topic: &str, partition: i32, offset: Option<i64>, max: usize) -> Result<(Vec<Value>, i64), AgentError> {
    let c = build_client(cfg, brokers.split(',').map(|s| s.trim().to_string()).collect()).await?;
    let pc = c.partition_client(topic.to_string(), partition, UnknownTopicHandling::Retry).await.map_err(net)?;
    let Some(start) = offset else { return Ok((vec![], pc.get_offset(OffsetAt::Latest).await.map_err(net)?)) };
    let (recs, _) = pc.fetch_records(start, 1..1_048_576, 200).await.map_err(net)?;
    let text = |b: Option<Vec<u8>>| b.map(|b| String::from_utf8_lossy(&b).to_string());
    let items: Vec<Value> = recs.into_iter().take(max).map(|r| { let v = text(r.record.value);
        json!({"offset": r.offset, "key": text(r.record.key), "value": v.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_else(|| v.map(Value::String).unwrap_or(Value::Null))}) }).collect();
    let next = items.last().and_then(|i| i["offset"].as_i64()).map(|o| o + 1).unwrap_or(start);
    Ok((items, next))
}

pub struct Consume;
#[async_trait]
impl Agent for Consume {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("kafka.consume", "Kafka consume", "Connectors", "Read a batch of records from a partition").schema(json!({
            "type":"object","required":["brokers","topic"],"properties":{"brokers":{"type":"string"},"topic":{"type":"string"},"partition":{"type":"integer"},
            "offset":{"description":"number, \"earliest\" or \"latest\""},"max_records":{"type":"integer"},"wait_ms":{"type":"integer"}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let pc = open(ctx).await?;
        let start = match ctx.config.get("offset") {
            Some(Value::Number(n)) => n.as_i64().unwrap_or(0),
            Some(Value::String(s)) if s == "latest" => pc.get_offset(OffsetAt::Latest).await.map_err(net)?,
            Some(Value::String(s)) if s.parse::<i64>().is_ok() => s.parse().unwrap(),
            _ => pc.get_offset(OffsetAt::Earliest).await.map_err(net)?,
        };
        let max = ctx.config.get("max_records").and_then(|v| v.as_u64()).unwrap_or(100) as usize;
        let wait = ctx.config.get("wait_ms").and_then(|v| v.as_i64()).unwrap_or(1000).clamp(0, 30_000) as i32;
        let (recs, high) = pc.fetch_records(start, 1..1_048_576, wait).await.map_err(net)?;
        let items: Vec<Value> = recs.into_iter().take(max).map(|r| {
            let text = |b: Option<Vec<u8>>| b.map(|b| String::from_utf8_lossy(&b).to_string());
            let v = text(r.record.value);
            json!({"offset": r.offset, "key": text(r.record.key), "value": v.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or_else(|| v.map(Value::String).unwrap_or(Value::Null)),
                   "headers": r.record.headers.into_iter().map(|(k, v)| (k, Value::String(String::from_utf8_lossy(&v).to_string()))).collect::<serde_json::Map<_, _>>(), "timestamp": r.record.timestamp})
        }).collect();
        let next = items.last().and_then(|i| i["offset"].as_i64()).map(|o| o + 1).unwrap_or(start);
        Ok(input.with_body(json!({"records": items, "next_offset": next, "high_watermark": high})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[tokio::test]
    async fn produce_then_consume_roundtrip() {
        let Ok(b) = std::env::var("AINTEGRA_TEST_KAFKA") else { eprintln!("skipped: no AINTEGRA_TEST_KAFKA"); return };
        let topic = format!("t-{}", aintegra_core::new_id("k"));
        let e = || Envelope::new("e", json!(null));
        let p1 = Produce.execute(&ctx(json!({"brokers": b, "topic": topic, "key": "k1", "value": {"order": 1}, "headers": {"src": "test"}})), e()).await.unwrap();
        assert_eq!(p1.body["offset"], 0);
        Produce.execute(&ctx(json!({"brokers": b, "topic": topic, "value": "plain text"})), e()).await.unwrap();
        let c = Consume.execute(&ctx(json!({"brokers": b, "topic": topic, "offset": "earliest"})), e()).await.unwrap().body;
        assert_eq!(c["records"][0]["value"], json!({"order": 1}));
        assert_eq!((c["records"][0]["key"].as_str(), c["records"][0]["headers"]["src"].as_str()), (Some("k1"), Some("test")));
        assert_eq!(c["records"][1]["value"], "plain text");
        assert_eq!(c["next_offset"], 2);
        let again = Consume.execute(&ctx(json!({"brokers": b, "topic": topic, "offset": 2, "wait_ms": 100})), e()).await.unwrap().body;
        assert_eq!(again["records"], json!([]));
    }

    #[tokio::test]
    async fn sasl_plain_authentication() {
        let Ok(b) = std::env::var("AINTEGRA_TEST_KAFKA_SASL") else { eprintln!("skipped: no AINTEGRA_TEST_KAFKA_SASL"); return };
        let topic = format!("s-{}", aintegra_core::new_id("k"));
        let e = || Envelope::new("e", json!(null));
        let good = json!({"brokers": b, "topic": topic, "value": {"ok": true}, "sasl_username": "demo", "sasl_password": "demopass"});
        assert_eq!(Produce.execute(&ctx(good.clone()), e()).await.unwrap().body["offset"], 0);
        let mut read = good.clone(); read["offset"] = json!("earliest");
        assert_eq!(Consume.execute(&ctx(read), e()).await.unwrap().body["records"][0]["value"], json!({"ok": true}));
        let mut bad = good.clone(); bad["sasl_password"] = json!("wrong");
        assert!(Produce.execute(&ctx(bad), e()).await.is_err());
        let mut none = good; none.as_object_mut().unwrap().remove("sasl_username");
        assert!(Produce.execute(&ctx(none), e()).await.is_err()); // the broker requires authentication
    }

    #[tokio::test]
    async fn sasl_scram_authentication() {
        let Ok(b) = std::env::var("AINTEGRA_TEST_KAFKA_SCRAM") else { eprintln!("skipped: no AINTEGRA_TEST_KAFKA_SCRAM"); return };
        let e = || Envelope::new("e", json!(null));
        for mech in ["SCRAM-SHA-256", "SCRAM-SHA-512"] {
            let topic = format!("sc-{}", aintegra_core::new_id("k"));
            let good = json!({"brokers": b, "topic": topic, "value": {"m": mech}, "sasl_username": "demo", "sasl_password": "demopass", "sasl_mechanism": mech});
            assert_eq!(Produce.execute(&ctx(good.clone()), e()).await.unwrap().body["offset"], 0, "{mech}");
            let mut read = good.clone(); read["offset"] = json!("earliest");
            assert_eq!(Consume.execute(&ctx(read), e()).await.unwrap().body["records"][0]["value"], json!({"m": mech}));
            let mut bad = good; bad["sasl_password"] = json!("wrong");
            assert!(Produce.execute(&ctx(bad), e()).await.is_err(), "{mech} accepted a wrong password");
        }
    }

    #[tokio::test]
    async fn unreachable_broker_is_retryable() {
        let e = Produce.execute(&ctx(json!({"brokers": "127.0.0.1:1", "topic": "x", "value": 1})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
    }
}

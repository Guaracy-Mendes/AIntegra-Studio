//! `redis`: run one Redis command. Replies are converted to JSON (bulk strings → strings, nil → null,
//! arrays → arrays, maps → objects). Destructive server-level commands are refused.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Value};

pub fn register(r: &mut Registry) { r.register(RedisCmd); }

const DENIED: &[&str] = &["FLUSHALL", "FLUSHDB", "SHUTDOWN", "CONFIG", "DEBUG", "SLAVEOF", "REPLICAOF", "MIGRATE", "ACL", "MODULE", "EVAL", "EVALSHA", "SCRIPT", "KEYS"];

fn to_json(v: redis::Value) -> Value {
    use redis::Value as R;
    match v {
        R::Nil => Value::Null,
        R::Int(i) => json!(i),
        R::Okay => json!("OK"),
        R::SimpleString(s) => json!(s),
        R::BulkString(b) => match String::from_utf8(b) { Ok(s) => json!(s), Err(e) => json!(format!("base64:{}", e.into_bytes().len())) },
        R::Array(a) | R::Set(a) => Value::Array(a.into_iter().map(to_json).collect()),
        R::Map(m) => Value::Object(m.into_iter().map(|(k, v)| (match to_json(k) { Value::String(s) => s, o => o.to_string() }, to_json(v))).collect()),
        R::Double(d) => json!(d),
        R::Boolean(b) => json!(b),
        R::VerbatimString { text, .. } => json!(text),
        R::BigNumber(n) => json!(n.to_string()),
        other => json!(format!("{other:?}")),
    }
}

pub struct RedisCmd;
#[async_trait]
impl Agent for RedisCmd {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("redis", "Redis", "Connectors", "Run a Redis command (GET, SET, HGETALL, LPUSH, PUBLISH, …)")
            .schema(json!({"type":"object","required":["url","command"],"properties":{"url":{"type":"string","description":"redis://[:password@]host:port/db — use ${secret.name}"},
                "command":{"type":"string"},"args":{"type":"array"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        if c.get("url").and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push("`url` is required".to_string()); }
        match c.get("command").and_then(|v| v.as_str()) {
            None | Some("") => e.push("`command` is required".to_string()),
            Some(cmd) if DENIED.contains(&cmd.to_ascii_uppercase().as_str()) => e.push(format!("`{cmd}` is not allowed")),
            _ => {}
        }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let url = ctx.require_str("url")?.to_string();
        let command = ctx.require_str("command")?.to_ascii_uppercase();
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let redact = |m: String| m.replace(&url, "<url>");
        let client = redis::Client::open(url.as_str()).map_err(|e| AgentError::config(redact(e.to_string())))?;
        let mut con = client.get_multiplexed_async_connection().await.map_err(|e| AgentError::new("REDIS_CONNECT", redact(e.to_string())).retryable())?;
        let mut cmd = redis::cmd(&command);
        for a in ctx.config.get("args").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
            match a { Value::String(s) => { cmd.arg(s); } Value::Number(n) => { cmd.arg(n.to_string()); } Value::Bool(b) => { cmd.arg(b.to_string()); } Value::Null => { cmd.arg(""); } o => { cmd.arg(o.to_string()); } }
        }
        ctx.info(format!("{command}"));
        let r: redis::Value = cmd.query_async(&mut con).await.map_err(|e| {
            let io = e.is_io_error() || e.is_connection_dropped();
            let ae = AgentError::new(if io { "REDIS_UNAVAILABLE" } else { "REDIS_ERROR" }, redact(e.to_string()));
            if io { ae.retryable() } else { ae }
        })?;
        let mut out = to_json(r);
        if command == "HGETALL" { // RESP2 replies with a flat [k, v, k, v…] list
            if let Value::Array(a) = &out { out = Value::Object(a.chunks(2).filter(|c| c.len() == 2).map(|c| (c[0].as_str().unwrap_or("").to_string(), c[1].clone())).collect()); }
        }
        Ok(input.with_body(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    #[tokio::test]
    async fn commands_against_real_redis() {
        let Ok(url) = std::env::var("AINTEGRA_TEST_REDIS_URL") else { eprintln!("skipped: no AINTEGRA_TEST_REDIS_URL"); return };
        let run = |cfg: Value| { let c = ctx(cfg); async move { RedisCmd.execute(&c, Envelope::new("e", json!(null))).await } };
        assert_eq!(run(json!({"url": url, "command": "set", "args": ["agent:k", "v1"]})).await.unwrap().body, json!("OK"));
        assert_eq!(run(json!({"url": url, "command": "GET", "args": ["agent:k"]})).await.unwrap().body, json!("v1"));
        assert_eq!(run(json!({"url": url, "command": "INCR", "args": ["agent:n"]})).await.unwrap().body.is_i64(), true);
        run(json!({"url": url, "command": "HSET", "args": ["agent:h", "a", 1, "b", "x"]})).await.unwrap();
        assert_eq!(run(json!({"url": url, "command": "HGETALL", "args": ["agent:h"]})).await.unwrap().body, json!({"a":"1","b":"x"}));
        assert_eq!(run(json!({"url": url, "command": "GET", "args": ["agent:missing"]})).await.unwrap().body, Value::Null);
        run(json!({"url": url, "command": "DEL", "args": ["agent:k", "agent:n", "agent:h"]})).await.unwrap();
    }
    #[test]
    fn dangerous_commands_are_refused() {
        assert!(RedisCmd.validate(&json!({"url":"redis://x","command":"flushall"})).is_err());
        assert!(RedisCmd.validate(&json!({"url":"redis://x","command":"GET"})).is_ok());
    }
    #[tokio::test]
    async fn unreachable_server_is_retryable_without_leaking_the_url() {
        let url = "redis://:topsecret@127.0.0.1:1/0";
        let e = RedisCmd.execute(&ctx(json!({"url": url, "command": "GET", "args": ["k"]})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable && !e.message.contains("topsecret"), "{} {}", e.code, e.message);
    }
}

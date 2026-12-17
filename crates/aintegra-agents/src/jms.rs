//! `jms`: ActiveMQ / Artemis (and any STOMP 1.2 broker) queues and topics, spoken over STOMP so no JVM is needed.
//! `send` publishes a message; `receive` takes up to `max` messages from a queue (acknowledged after delivery).
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

pub fn register(r: &mut Registry) { r.register(Jms); }

struct Frame { command: String, headers: Vec<(String, String)>, body: Vec<u8> }
impl Frame {
    fn header(&self, k: &str) -> Option<&str> { self.headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str()) }
}

fn esc(s: &str) -> String { s.replace('\\', "\\\\").replace('\n', "\\n").replace(':', "\\c").replace('\r', "\\r") }
fn unesc(s: &str) -> String { s.replace("\\n", "\n").replace("\\c", ":").replace("\\r", "\r").replace("\\\\", "\\") }

async fn send_frame(s: &mut TcpStream, cmd: &str, headers: &[(&str, String)], body: &[u8]) -> std::io::Result<()> {
    let mut out = format!("{cmd}\n");
    for (k, v) in headers { out += &format!("{k}:{}\n", esc(v)); }
    out += "\n";
    let mut b = out.into_bytes(); b.extend_from_slice(body); b.push(0);
    s.write_all(&b).await
}

/// Reads one frame (heart-beat newlines are skipped).
async fn read_frame(r: &mut BufReader<TcpStream>) -> Result<Frame, AgentError> {
    let mut buf = Vec::new();
    loop {
        let b = r.read_u8().await.map_err(|e| net(e))?;
        if b == 0 && !buf.iter().all(|c: &u8| *c == b'\n' || *c == b'\r') { break; }
        if b == 0 { buf.clear(); continue; }
        buf.push(b);
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    let text = text.trim_start_matches(['\n', '\r']);
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let mut lines = head.lines();
    let command = lines.next().unwrap_or("").trim().to_string();
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.to_string(), unesc(v))).collect();
    Ok(Frame { command, headers, body: body.as_bytes().to_vec() })
}
fn net(e: impl std::fmt::Display) -> AgentError { AgentError::new("JMS_UNAVAILABLE", e.to_string()).retryable() }

pub struct Jms;
#[async_trait]
impl Agent for Jms {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("jms", "ActiveMQ / JMS", "Connectors", "Send to and receive from queues and topics (STOMP)").schema(json!({
            "type":"object","required":["host","operation","destination"],"properties":{"host":{"type":"string"},"port":{"type":"integer","description":"STOMP port, default 61613"},
            "username":{"type":"string"},"password":{"type":"string"},"operation":{"enum":["send","receive"]},
            "destination":{"type":"string","description":"queue name, or /topic/name; plain names are queues"},"message":{},"headers":{"type":"object"},"max":{"type":"integer"},"wait_ms":{"type":"integer"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        for k in ["host", "destination"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")); } }
        if !matches!(c.get("operation").and_then(|v| v.as_str()), Some("send" | "receive")) { e.push("`operation` must be send or receive".into()); }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let (host, port) = (ctx.require_str("host")?, ctx.config.get("port").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(61613));
        let dest = ctx.require_str("destination")?;
        let dest = if dest.starts_with('/') { dest.to_string() } else { format!("/queue/{dest}") };
        let mut stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect((host, port as u16))).await
            .map_err(|_| AgentError::new("TIMEOUT", "connect timed out").retryable())?.map_err(|e| net(format!("cannot connect to {host}:{port}: {e}")))?;
        let mut login = vec![("accept-version", "1.2".to_string()), ("host", host.to_string())];
        if let Some(u) = ctx.cfg_str("username") { login.push(("login", u.to_string())); login.push(("passcode", ctx.cfg_str_or("password", "").to_string())); }
        send_frame(&mut stream, "CONNECT", &login, b"").await.map_err(net)?;
        let mut rd = BufReader::new(stream);
        let f = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut rd)).await.map_err(|_| AgentError::new("TIMEOUT", "broker did not answer CONNECT").retryable())??;
        if f.command != "CONNECTED" { return Err(AgentError::new("JMS_AUTH", f.header("message").unwrap_or("connection refused").to_string())); }
        let body = match ctx.require_str("operation")? {
            "send" => {
                let msg = ctx.config.get("message").unwrap_or(&input.body);
                let (bytes, ct) = match msg { Value::String(s) => (s.clone().into_bytes(), "text/plain"), o => (serde_json::to_vec(o).unwrap_or_default(), "application/json") };
                let mut h: Vec<(String, String)> = vec![("destination".into(), dest.clone()), ("content-type".into(), ct.into()), ("content-length".into(), bytes.len().to_string()), ("receipt".into(), "r1".into())];
                if let Some(extra) = ctx.config.get("headers").and_then(|v| v.as_object()) { for (k, v) in extra { h.push((k.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()))); } }
                let hs: Vec<(&str, String)> = h.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
                send_frame(rd.get_mut(), "SEND", &hs, &bytes).await.map_err(net)?;
                let r = tokio::time::timeout(Duration::from_secs(10), read_frame(&mut rd)).await.map_err(|_| AgentError::new("TIMEOUT", "no receipt from broker").retryable())??;
                if r.command != "RECEIPT" { return Err(AgentError::new("JMS_ERROR", r.header("message").unwrap_or("send rejected").to_string())); }
                json!({"sent": dest, "bytes": bytes.len()})
            }
            _ => {
                let max = ctx.config.get("max").and_then(|v| v.as_u64()).unwrap_or(10).clamp(1, 1000) as usize;
                let wait = Duration::from_millis(ctx.config.get("wait_ms").and_then(|v| v.as_u64()).unwrap_or(1000).min(30_000));
                send_frame(rd.get_mut(), "SUBSCRIBE", &[("id", "0".into()), ("destination", dest.clone()), ("ack", "client-individual".into()), ("activemq.prefetchSize", max.to_string())], b"").await.map_err(net)?;
                let mut msgs = vec![];
                let deadline = tokio::time::Instant::now() + wait;
                while msgs.len() < max {
                    let Ok(f) = tokio::time::timeout_at(deadline, read_frame(&mut rd)).await else { break };
                    let f = f?;
                    if f.command == "ERROR" { return Err(AgentError::new("JMS_ERROR", f.header("message").unwrap_or("broker error").to_string())); }
                    if f.command != "MESSAGE" { continue; }
                    if let Some(id) = f.header("ack") { send_frame(rd.get_mut(), "ACK", &[("id", id.to_string())], b"").await.map_err(net)?; }
                    let text = String::from_utf8_lossy(&f.body).to_string();
                    let hdrs: Map<String, Value> = f.headers.iter().filter(|(k, _)| !matches!(k.as_str(), "ack" | "subscription" | "content-length")).map(|(k, v)| (k.clone(), json!(v))).collect();
                    msgs.push(json!({"body": serde_json::from_str::<Value>(&text).ok().filter(|_| f.header("content-type").map(|c| c.contains("json")).unwrap_or(false)).unwrap_or(Value::String(text)), "headers": hdrs}));
                }
                json!({"messages": msgs})
            }
        };
        let _ = send_frame(rd.get_mut(), "DISCONNECT", &[], b"").await;
        Ok(input.with_body(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[test]
    fn header_escaping_roundtrips() { assert_eq!(unesc(&esc("a:b\nc\\d")), "a:b\nc\\d"); }

    #[tokio::test]
    async fn queue_roundtrip_against_real_activemq() {
        let Ok(hp) = std::env::var("AINTEGRA_TEST_STOMP") else { eprintln!("skipped: no AINTEGRA_TEST_STOMP"); return };
        let (host, port) = hp.split_once(':').unwrap();
        let q = format!("t-{}", aintegra_core::new_id("q"));
        let run = |cfg: Value| { let mut c = json!({"host": host, "port": port, "username": "admin", "password": "admin", "destination": q}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { Jms.execute(&c, Envelope::new("e", json!(null))).await } };
        run(json!({"operation":"send","message":{"order":1},"headers":{"tenant":"acme"}})).await.unwrap();
        run(json!({"operation":"send","message":"plain: text"})).await.unwrap();
        let r = run(json!({"operation":"receive","max":5,"wait_ms":1500})).await.unwrap().body;
        let m = r["messages"].as_array().unwrap();
        assert_eq!(m.len(), 2, "{r}");
        assert_eq!((m[0]["body"].clone(), m[0]["headers"]["tenant"].as_str()), (json!({"order": 1}), Some("acme")));
        assert_eq!(m[1]["body"], "plain: text");
        assert_eq!(run(json!({"operation":"receive","wait_ms":300})).await.unwrap().body["messages"], json!([])); // acknowledged, so not redelivered
    }

    #[tokio::test]
    async fn unreachable_broker_is_retryable() {
        let e = Jms.execute(&ctx(json!({"host":"127.0.0.1","port":1,"operation":"send","destination":"q","message":"x"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
    }
}

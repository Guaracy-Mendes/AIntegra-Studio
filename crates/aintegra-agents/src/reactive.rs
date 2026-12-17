//! `reactive`: consume a Server-Sent Events stream (the HTTP form of reactive streams) for a bounded time or
//! event count, and return the events. Unbounded subscriptions would hold a worker forever, so both limits apply.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::Duration;

pub fn register(r: &mut Registry) { r.register(Reactive); }

pub struct Reactive;

/// Incremental SSE parser: feed text chunks, get completed events.
#[derive(Default)]
struct Sse { buf: String, event: Option<String>, data: Vec<String>, id: Option<String> }
impl Sse {
    fn push(&mut self, chunk: &str) -> Vec<Value> {
        self.buf.push_str(&chunk.replace("\r\n", "\n"));
        let mut out = vec![];
        while let Some(i) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=i).collect();
            let line = line.trim_end_matches('\n');
            if line.is_empty() {
                if !self.data.is_empty() {
                    let text = self.data.join("\n");
                    out.push(json!({"event": self.event.take().unwrap_or_else(|| "message".into()), "id": self.id.clone(), "data": serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text))}));
                }
                self.data.clear(); self.event = None;
            } else if let Some(rest) = line.strip_prefix("data:") { self.data.push(rest.strip_prefix(' ').unwrap_or(rest).to_string()); }
            else if let Some(rest) = line.strip_prefix("event:") { self.event = Some(rest.trim().to_string()); }
            else if let Some(rest) = line.strip_prefix("id:") { self.id = Some(rest.trim().to_string()); }
        }
        out
    }
}

#[async_trait]
impl Agent for Reactive {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("reactive", "Reactive stream (SSE)", "Connectors", "Collect events from a Server-Sent Events stream").schema(json!({
            "type":"object","required":["url"],"properties":{"url":{"type":"string"},"headers":{"type":"object"},"max_events":{"type":"integer"},"max_wait_ms":{"type":"integer"},"event":{"type":"string","description":"only keep this event name"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        match c.get("url").and_then(|v| v.as_str()) { Some(u) if u.starts_with("http://") || u.starts_with("https://") => Ok(()), _ => Err(vec!["`url` must be an http(s) URL".into()]) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let url = ctx.require_str("url")?;
        let max = ctx.config.get("max_events").and_then(|v| v.as_u64()).unwrap_or(10).clamp(1, 10_000) as usize;
        let wait = Duration::from_millis(ctx.config.get("max_wait_ms").and_then(|v| v.as_u64()).unwrap_or(5_000).min(300_000));
        let only = ctx.cfg_str("event").map(String::from);
        let mut rb = crate::http::client().get(url).header("accept", "text/event-stream");
        if let Some(h) = ctx.config.get("headers").and_then(|v| v.as_object()) { for (k, v) in h { rb = rb.header(k, v.as_str().unwrap_or_default()); } }
        let resp = rb.send().await.map_err(|e| AgentError::new("UPSTREAM_ERROR", format!("cannot connect to {url}: {e}")).retryable())?;
        if !resp.status().is_success() { return Err(AgentError::new(if resp.status().is_server_error() { "UPSTREAM_ERROR" } else { "HTTP_ERROR" }, format!("HTTP {} from {url}", resp.status()))); }
        let (mut events, mut sse, mut stream) = (Vec::<Value>::new(), Sse::default(), resp.bytes_stream());
        let deadline = tokio::time::Instant::now() + wait;
        let mut timed_out = false;
        while events.len() < max {
            match tokio::time::timeout_at(deadline, stream.next()).await {
                Err(_) => { timed_out = true; break }
                Ok(None) => break,
                Ok(Some(Err(e))) => return Err(AgentError::new("UPSTREAM_ERROR", format!("stream error: {e}")).retryable()),
                Ok(Some(Ok(b))) => for ev in sse.push(&String::from_utf8_lossy(&b)) { if only.as_deref().map(|o| ev["event"] == o).unwrap_or(true) && events.len() < max { events.push(ev); } },
            }
        }
        Ok(input.with_body(json!({"events": events, "count": events.len(), "ended": if timed_out { "timeout" } else if events.len() >= max { "max_events" } else { "closed" }})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn sse_server(payload: &'static str, hold: bool) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { loop { if let Ok((mut s, _)) = l.accept().await { tokio::spawn(async move {
            let mut b = [0u8; 2048]; let _ = s.read(&mut b).await;
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\n\r\n").await;
            let _ = s.write_all(payload.as_bytes()).await;
            if hold { tokio::time::sleep(Duration::from_secs(30)).await; }
        }); } } });
        format!("http://{addr}/stream")
    }

    #[test]
    fn parser_handles_split_chunks_and_multiline_data() {
        let mut p = Sse::default();
        assert!(p.push("event: tick\nda").is_empty());
        let e = p.push("ta: {\"n\":1}\n\ndata: a\ndata: b\n\n");
        assert_eq!(e[0], json!({"event":"tick","id":null,"data":{"n":1}}));
        assert_eq!(e[1]["data"], "a\nb");
    }

    #[tokio::test]
    async fn collects_until_the_stream_closes() {
        let u = sse_server("event: price\ndata: {\"p\":1}\n\nevent: other\ndata: x\n\ndata: {\"p\":2}\nid: 7\n\n", false).await;
        let r = Reactive.execute(&ctx(json!({"url": u})), Envelope::new("e", json!(null))).await.unwrap().body;
        assert_eq!((r["count"].clone(), r["ended"].clone()), (json!(3), json!("closed")), "{r}");
        let f = Reactive.execute(&ctx(json!({"url": u, "event": "price"})), Envelope::new("e", json!(null))).await.unwrap().body;
        assert_eq!(f["count"], 1);
    }

    #[tokio::test]
    async fn stops_on_max_events_or_timeout() {
        let u = sse_server("data: 1\n\ndata: 2\n\ndata: 3\n\n", true).await;
        let r = Reactive.execute(&ctx(json!({"url": u, "max_events": 2})), Envelope::new("e", json!(null))).await.unwrap().body;
        assert_eq!((r["count"].clone(), r["ended"].clone()), (json!(2), json!("max_events")));
        let t = Reactive.execute(&ctx(json!({"url": u, "max_wait_ms": 300})), Envelope::new("e", json!(null))).await.unwrap().body;
        assert_eq!((t["count"].clone(), t["ended"].clone()), (json!(3), json!("timeout")));
    }
}

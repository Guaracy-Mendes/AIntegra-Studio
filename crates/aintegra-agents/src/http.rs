//! HTTP/S request agent (direct call, no catalog).
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// W3C trace context: continue the caller's `traceparent` (same trace id, fresh span id) or start a trace
/// derived from the execution id, so downstream services can correlate with an AIntegra execution.
pub fn traceparent(input: &aintegra_core::Envelope) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write(input.id.as_bytes());
    let span = format!("{:016x}", h.finish() | 1);
    let inbound = input.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("traceparent")).and_then(|(_, v)| v.as_str());
    let trace = inbound.and_then(|t| { let p: Vec<&str> = t.split('-').collect(); (p.len() == 4 && p[1].len() == 32 && p[1].bytes().all(|b| b.is_ascii_hexdigit())).then(|| p[1].to_lowercase()) })
        .unwrap_or_else(|| { let mut h = std::collections::hash_map::DefaultHasher::new(); h.write(input.execution_id.as_bytes()); let a = h.finish(); h.write_u8(1); format!("{a:016x}{:016x}", h.finish()) });
    format!("00-{trace}-{span}-01")
}

pub fn register(r: &mut Registry) {
    r.register(HttpRequest { id: "api.http" });
    r.register(HttpRequest { id: "http.request" });
    r.register(HttpRequest { id: "webhook.out" });
}

pub struct HttpRequest { id: &'static str }

pub fn client() -> reqwest::Client {
    reqwest::Client::builder().user_agent("aintegra/0.1").build().expect("http client")
}

pub async fn call(c: &reqwest::Client, method: &str, url: &str, headers: Option<&Map<String, Value>>, query: Option<&Map<String, Value>>, body: Option<&Value>, timeout_ms: u64) -> Result<Value, AgentError> {
    if !(url.starts_with("http://") || url.starts_with("https://")) { return Err(AgentError::config(format!("unsupported URL scheme in `{url}`"))); }
    let m = reqwest::Method::from_bytes(method.to_ascii_uppercase().as_bytes()).map_err(|_| AgentError::config(format!("bad method `{method}`")))?;
    let mut rb = c.request(m, url).timeout(Duration::from_millis(timeout_ms));
    if let Some(h) = headers { for (k, v) in h { rb = rb.header(k, match v { Value::String(s) => s.clone(), o => o.to_string() }); } }
    if let Some(q) = query { let pairs: Vec<(String, String)> = q.iter().map(|(k, v)| (k.clone(), match v { Value::String(s) => s.clone(), o => o.to_string() })).collect(); rb = rb.query(&pairs); }
    if let Some(b) = body { if !b.is_null() { rb = match b { Value::String(s) => rb.body(s.clone()), other => rb.json(other) }; } }
    let resp = rb.send().await.map_err(|e| {
        let ae = AgentError::new(if e.is_timeout() { "TIMEOUT" } else { "UPSTREAM_ERROR" }, format!("request to {url} failed")).retryable();
        ae.caused_by(if e.is_timeout() { "Timeout" } else if e.is_connect() { "ConnectError" } else { "RequestError" }, e.to_string())
    })?;
    let status = resp.status();
    let hdrs: Map<String, Value> = resp.headers().iter().map(|(k, v)| (k.to_string(), json!(v.to_str().unwrap_or_default()))).collect();
    let is_json = hdrs.get("content-type").and_then(|v| v.as_str()).map(|s| s.contains("json")).unwrap_or(false);
    let text = resp.text().await.map_err(|e| AgentError::new("UPSTREAM_ERROR", "failed to read response body").retryable().caused_by("ReadError", e.to_string()))?;
    let body = if is_json { serde_json::from_str(&text).unwrap_or(Value::String(text.clone())) } else { Value::String(text.clone()) };
    let out = json!({"status": status.as_u16(), "headers": hdrs, "body": body});
    if status.is_server_error() || status.as_u16() == 429 {
        return Err(AgentError::new("UPSTREAM_ERROR", format!("HTTP {} from {url}", status)).retryable().with_details(out));
    }
    if status.is_client_error() {
        return Err(AgentError::new("HTTP_ERROR", format!("HTTP {} from {url}", status)).with_details(out));
    }
    Ok(out)
}

#[async_trait]
impl Agent for HttpRequest {
    fn descriptor(&self) -> AgentDescriptor {
        let (label, desc) = match self.id { "webhook.out" => ("Webhook (outbound)", "Signed POST to a URL"), "api.http" => ("HTTP/S API call", "REST call with method, headers, query and body"), _ => ("HTTP/S request", "Direct HTTP call, no catalog") };
        AgentDescriptor::new(self.id, label, if self.id == "webhook.out" { "Connectors" } else { "API calls" }, desc).schema(json!({
            "type":"object","required":["url"],"properties":{"method":{"enum":["GET","POST","PUT","PATCH","DELETE"]},"url":{"type":"string"},
            "headers":{"type":"object"},"query":{"type":"object"},"body":{},"timeout_ms":{"type":"integer"},"secret":{"type":"string","description":"webhook.out: sign the body with HMAC-SHA256 in X-Signature"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> { if c.get("url").is_none() { Err(vec!["`url` is required".into()]) } else { Ok(()) } }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let url = ctx.require_str("url")?;
        let method = ctx.cfg_str_or("method", if self.id == "webhook.out" { "POST" } else { "GET" });
        let mut headers = ctx.config.get("headers").and_then(|v| v.as_object()).cloned();
        if !headers.as_ref().is_some_and(|h| h.keys().any(|k| k.eq_ignore_ascii_case("traceparent"))) {
            headers.get_or_insert_with(Default::default).insert("traceparent".into(), json!(traceparent(&input)));
        }
        let query = ctx.config.get("query").and_then(|v| v.as_object());
        let timeout = ctx.config.get("timeout_ms").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(15_000);
        ctx.info(format!("{method} {url}"));
        // `webhook.out` with a `secret` signs the exact body bytes: `X-Signature: sha256=<hmac>` (what our own webhook ingress verifies)
        let mut body = ctx.config.get("body").cloned();
        if self.id == "webhook.out" {
            if let Some(secret) = ctx.cfg_str("secret").filter(|s| !s.is_empty()) {
                use hmac::{Hmac, KeyInit, Mac};
                let raw = match body.as_ref() { Some(Value::String(s)) => s.clone(), Some(Value::Null) | None => input.body.to_string(), Some(o) => o.to_string() };
                let mut mac = <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(secret.as_bytes()).map_err(|e| AgentError::config(e.to_string()))?;
                mac.update(raw.as_bytes());
                let h = headers.get_or_insert_with(Default::default);
                h.insert("x-signature".into(), json!(format!("sha256={}", hex::encode(mac.finalize().into_bytes()))));
                h.entry("content-type").or_insert(json!("application/json"));
                body = Some(Value::String(raw));
            }
        }
        let out = call(&client(), method, url, headers.as_ref(), query, body.as_ref(), timeout).await?;
        let mut env = input.with_body(out["body"].clone());
        env.attributes.insert("http".into(), json!({"status": out["status"], "headers": out["headers"]}));
        Ok(env)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[tokio::test]
    async fn webhook_out_signs_the_exact_body() {
        use hmac::{Hmac, KeyInit, Mac};
        use std::sync::{Arc, Mutex};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(String::new())); let s2 = seen.clone();
        tokio::spawn(async move { if let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 8192]; let mut n = 0;
            loop { let k = s.read(&mut buf[n..]).await.unwrap_or(0); n += k; let t = String::from_utf8_lossy(&buf[..n]).to_string(); if let Some(h) = t.find("\r\n\r\n") { if n >= h + 4 + 7 || k == 0 { break; } } if k == 0 { break; } }
            *s2.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok").await;
        } });
        HttpRequest { id: "webhook.out" }.execute(&ctx(json!({"url": format!("http://{addr}/h"), "secret": "s3cret", "body": {"a": 1}})), aintegra_core::Envelope::new("e", json!(null))).await.unwrap();
        let req = seen.lock().unwrap().clone();
        let body = req.split("\r\n\r\n").nth(1).unwrap();
        let mut mac = <Hmac<sha2::Sha256> as KeyInit>::new_from_slice(b"s3cret").unwrap();
        mac.update(body.as_bytes());
        assert!(req.to_lowercase().contains(&format!("x-signature: sha256={}", hex::encode(mac.finalize().into_bytes()))), "{req}");
        assert_eq!(body, r#"{"a":1}"#);
    }

    #[test]
    fn traceparent_continues_or_starts_a_trace() {
        let mut e = aintegra_core::Envelope::new("exec1", json!(null));
        let fresh = traceparent(&e);
        assert!(fresh.starts_with("00-") && fresh.len() == 55 && fresh.ends_with("-01"), "{fresh}");
        assert_eq!(fresh[3..35], traceparent(&e)[3..35]); // trace id is stable per execution, span id is not
        e.headers.insert("Traceparent".into(), json!("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"));
        let t = traceparent(&e);
        assert!(t.contains("4bf92f3577b34da6a3ce929d0e0e4736") && !t.contains("00f067aa0ba902b7"), "{t}");
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Minimal one-shot HTTP server used instead of an external dependency.
    async fn serve(status: &'static str, ctype: &'static str, body: &'static str) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                if let Ok((mut s, _)) = l.accept().await {
                    let mut buf = [0u8; 2048]; let _ = s.read(&mut buf).await;
                    let r = format!("HTTP/1.1 {status}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = s.write_all(r.as_bytes()).await;
                }
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test] async fn get_json() {
        let u = serve("200 OK", "application/json", "{\"id\":\"C-1\"}").await;
        let o = HttpRequest { id: "api.http" }.execute(&ctx(json!({"url": u})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(o.body, json!({"id": "C-1"}));
        assert_eq!(o.attributes["http"]["status"], 200);
    }
    #[tokio::test] async fn server_error_is_retryable() {
        let u = serve("502 Bad Gateway", "text/plain", "bad").await;
        let e = HttpRequest { id: "api.http" }.execute(&ctx(json!({"url": u})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert_eq!((e.code.as_str(), e.retryable), ("UPSTREAM_ERROR", true));
    }
    #[tokio::test] async fn client_error_is_not_retryable() {
        let u = serve("404 Not Found", "text/plain", "nope").await;
        let e = HttpRequest { id: "api.http" }.execute(&ctx(json!({"url": u})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert_eq!((e.code.as_str(), e.retryable), ("HTTP_ERROR", false));
    }
    #[tokio::test] async fn connect_error_is_retryable() {
        let e = HttpRequest { id: "api.http" }.execute(&ctx(json!({"url": "http://127.0.0.1:1/", "timeout_ms": 500})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable);
    }
    #[tokio::test] async fn rejects_non_http_scheme() {
        let e = HttpRequest { id: "api.http" }.execute(&ctx(json!({"url": "file:///etc/passwd"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert_eq!(e.code, "CONFIG_ERROR");
    }
}

/// The rustls crypto provider for connectors that set up TLS themselves (Kafka, FTPS): *ring*, matching the `ring`
/// features their TLS dependencies (tokio-rustls, suppaftp) are built with. rustls 0.23.48 deprecated this constructor
/// only because *ring* lacks post-quantum key exchange; moving these connectors to aws-lc-rs is a separate change.
#[allow(deprecated)]
pub fn tls_provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> { std::sync::Arc::new(rustls::crypto::ring::default_provider()) }

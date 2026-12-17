//! `email.send`: send a plain-text and/or HTML message over SMTP (`smtp://` plain or STARTTLS, `smtps://` implicit TLS).
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use lettre::{message::{header::ContentType, Mailbox, MultiPart, SinglePart}, transport::smtp::authentication::Credentials, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) { r.register(Email); }

fn addrs(v: Option<&Value>) -> Vec<String> {
    match v { Some(Value::String(s)) => s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(), Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(), _ => vec![] }
}

pub struct Email;
#[async_trait]
impl Agent for Email {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("email.send", "Send email", "Connectors", "Send a message over SMTP").schema(json!({
            "type":"object","required":["host","from","to","subject"],"properties":{"host":{"type":"string"},"port":{"type":"integer"},"tls":{"enum":["none","starttls","tls"],"description":"default: starttls on 587, tls on 465, none otherwise"},
            "username":{"type":"string"},"password":{"type":"string"},"from":{"type":"string"},"to":{"description":"address, comma list or array"},"cc":{},"bcc":{},"reply_to":{"type":"string"},
            "subject":{"type":"string"},"text":{"type":"string"},"html":{"type":"string"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        for k in ["host", "from", "subject"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")); } }
        if addrs(c.get("to")).is_empty() { e.push("`to` needs at least one address".into()); }
        if c.get("text").is_none() && c.get("html").is_none() { e.push("`text` or `html` is required".into()); }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let mb = |s: &str| s.parse::<Mailbox>().map_err(|e| AgentError::config(format!("bad address `{s}`: {e}")));
        let mut m = Message::builder().from(mb(ctx.require_str("from")?)?).subject(ctx.require_str("subject")?);
        for a in addrs(ctx.config.get("to")) { m = m.to(mb(&a)?); }
        for a in addrs(ctx.config.get("cc")) { m = m.cc(mb(&a)?); }
        for a in addrs(ctx.config.get("bcc")) { m = m.bcc(mb(&a)?); }
        if let Some(r) = ctx.cfg_str("reply_to") { m = m.reply_to(mb(r)?); }
        let msg = match (ctx.cfg_str("text"), ctx.cfg_str("html")) {
            (Some(t), Some(h)) => m.multipart(MultiPart::alternative().singlepart(SinglePart::plain(t.to_string())).singlepart(SinglePart::html(h.to_string()))),
            (Some(t), None) => m.header(ContentType::TEXT_PLAIN).body(t.to_string()),
            (None, Some(h)) => m.header(ContentType::TEXT_HTML).body(h.to_string()),
            _ => unreachable!(),
        }.map_err(|e| AgentError::config(e.to_string()))?;
        let host = ctx.require_str("host")?;
        let port = ctx.config.get("port").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).map(|p| p as u16);
        let tls = ctx.cfg_str("tls").unwrap_or(match port { Some(587) => "starttls", Some(465) => "tls", _ => "none" });
        let mut b = match tls { "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(host), "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(host), _ => Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)) }
            .map_err(|e| AgentError::config(e.to_string()))?.timeout(Some(std::time::Duration::from_secs(20)));
        if let Some(p) = port { b = b.port(p); }
        if let Some(u) = ctx.cfg_str("username") { b = b.credentials(Credentials::new(u.to_string(), ctx.cfg_str_or("password", "").to_string())); }
        let resp = b.build().send(msg).await.map_err(|e| {
            let a = AgentError::new(if e.is_permanent() { "SMTP_REJECTED" } else { "SMTP_UNAVAILABLE" }, e.to_string());
            if e.is_permanent() { a } else { a.retryable() }
        })?;
        Ok(input.with_body(json!({"accepted": true, "response": resp.message().collect::<Vec<_>>().join(" ")})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[test]
    fn validation_lists_problems() {
        let e = Email.validate(&json!({"host":"h","to":[]})).unwrap_err();
        assert!(e.iter().any(|m| m.contains("from")) && e.iter().any(|m| m.contains("`to`")) && e.iter().any(|m| m.contains("text")), "{e:?}");
    }

    #[tokio::test]
    async fn delivers_to_a_real_smtp_server() {
        let (Ok(smtp), Ok(api)) = (std::env::var("AINTEGRA_TEST_SMTP"), std::env::var("AINTEGRA_TEST_MAILPIT_API")) else { eprintln!("skipped: no AINTEGRA_TEST_SMTP"); return };
        let (host, port) = smtp.split_once(':').unwrap();
        let subject = format!("hello {}", aintegra_core::new_id("m"));
        let r = Email.execute(&ctx(json!({"host": host, "port": port, "from": "AIntegra <noreply@example.org>", "to": ["ana@example.org", "Bob <bob@example.org>"], "subject": subject, "text": "plain body", "html": "<b>rich</b> body"})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(r.body["accepted"], true);
        let list: Value = crate::http::client().get(format!("http://{api}/api/v1/search?query=subject:%22{}%22", subject.replace(' ', "%20"))).send().await.unwrap().json().await.unwrap();
        assert_eq!(list["messages_count"], 1, "{list}");
        assert_eq!(list["messages"][0]["To"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn unreachable_server_is_retryable() {
        let e = Email.execute(&ctx(json!({"host":"127.0.0.1","port":1,"from":"a@b.co","to":"c@d.co","subject":"s","text":"t"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
    }
}

//! `smpp`: send SMS through an SMSC with SMPP 3.4 (`bind_transmitter` + `submit_sm`). Text that is plain ASCII goes as
//! the default alphabet; anything else is sent as UCS-2. Texts over 254 bytes use the `message_payload` option.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub fn register(r: &mut Registry) { r.register(Smpp); }

const BIND_TRANSMITTER: u32 = 0x0000_0002;
const SUBMIT_SM: u32 = 0x0000_0004;
const UNBIND: u32 = 0x0000_0006;
const RESP: u32 = 0x8000_0000;

fn cstr(out: &mut Vec<u8>, s: &str) { out.extend_from_slice(s.as_bytes()); out.push(0); }
fn pdu(cmd: u32, seq: u32, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(16 + body.len());
    p.extend_from_slice(&((16 + body.len()) as u32).to_be_bytes());
    p.extend_from_slice(&cmd.to_be_bytes()); p.extend_from_slice(&0u32.to_be_bytes()); p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(body); p
}
#[cfg(test)]
async fn read_pdu(s: &mut TcpStream) -> Result<(u32, u32, Vec<u8>), AgentError> {
    let mut h = [0u8; 16];
    s.read_exact(&mut h).await.map_err(net)?;
    let len = u32::from_be_bytes(h[0..4].try_into().unwrap()) as usize;
    if !(16..=65_536).contains(&len) { return Err(AgentError::new("SMPP_ERROR", "malformed PDU from SMSC")); }
    let mut body = vec![0u8; len - 16];
    s.read_exact(&mut body).await.map_err(net)?;
    Ok((u32::from_be_bytes(h[4..8].try_into().unwrap()), u32::from_be_bytes(h[12..16].try_into().unwrap()), body))
}
fn net(e: impl std::fmt::Display) -> AgentError { AgentError::new("SMPP_UNAVAILABLE", e.to_string()).retryable() }
fn status_text(s: u32) -> &'static str { match s { 0x01 => "invalid message length", 0x0B => "invalid destination address", 0x0D => "bind failed", 0x0E => "invalid password", 0x0F => "invalid system id", 0x45 => "submit failed", 0x58 => "throttled", _ => "rejected by SMSC" } }

/// Reads the next response PDU and returns its body, or an error carrying the SMSC status.
async fn expect(s: &mut TcpStream, cmd: u32, seq: u32) -> Result<Vec<u8>, AgentError> {
    let mut h = [0u8; 16];
    s.read_exact(&mut h).await.map_err(net)?;
    let len = u32::from_be_bytes(h[0..4].try_into().unwrap()) as usize;
    let (got, status, rseq) = (u32::from_be_bytes(h[4..8].try_into().unwrap()), u32::from_be_bytes(h[8..12].try_into().unwrap()), u32::from_be_bytes(h[12..16].try_into().unwrap()));
    if !(16..=65_536).contains(&len) { return Err(AgentError::new("SMPP_ERROR", "malformed PDU from SMSC")); }
    let mut body = vec![0u8; len - 16];
    s.read_exact(&mut body).await.map_err(net)?;
    if got != cmd | RESP || rseq != seq { return Err(AgentError::new("SMPP_ERROR", format!("unexpected response 0x{got:08x}"))); }
    if status != 0 {
        let e = AgentError::new(if status == 0x0D || status == 0x0E || status == 0x0F { "SMPP_AUTH" } else { "SMPP_ERROR" }, format!("{} (status 0x{status:02x})", status_text(status)));
        return Err(if status == 0x58 { e.retryable() } else { e });
    }
    Ok(body)
}

pub struct Smpp;
#[async_trait]
impl Agent for Smpp {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("smpp", "SMPP (SMS)", "Connectors", "Send an SMS through an SMSC").schema(json!({
            "type":"object","required":["host","system_id","password","to","text"],"properties":{"host":{"type":"string"},"port":{"type":"integer","description":"default 2775"},
            "system_id":{"type":"string"},"password":{"type":"string"},"system_type":{"type":"string"},"from":{"type":"string"},"to":{"type":"string"},"text":{"type":"string"},
            "delivery_receipt":{"type":"boolean"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        for k in ["host", "system_id", "to", "text"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")); } }
        if let Some(to) = c.get("to").and_then(|v| v.as_str()) { if !to.trim_start_matches('+').chars().all(|c| c.is_ascii_digit()) || to.len() > 21 { e.push("`to` must be a phone number in digits".into()); } }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let (host, port) = (ctx.require_str("host")?, ctx.config.get("port").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(2775) as u16);
        let mut s = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect((host, port))).await
            .map_err(|_| AgentError::new("TIMEOUT", "connect timed out").retryable())?.map_err(|e| net(format!("cannot connect to {host}:{port}: {e}")))?;
        let mut b = Vec::new();
        cstr(&mut b, ctx.require_str("system_id")?); cstr(&mut b, ctx.cfg_str_or("password", "")); cstr(&mut b, ctx.cfg_str_or("system_type", ""));
        b.extend_from_slice(&[0x34, 0, 0]); cstr(&mut b, "");
        s.write_all(&pdu(BIND_TRANSMITTER, 1, &b)).await.map_err(net)?;
        tokio::time::timeout(Duration::from_secs(10), expect(&mut s, BIND_TRANSMITTER, 1)).await.map_err(|_| AgentError::new("TIMEOUT", "bind timed out").retryable())??;
        let text = ctx.require_str("text")?;
        let (data, coding) = if text.is_ascii() { (text.as_bytes().to_vec(), 0u8) } else { (text.encode_utf16().flat_map(|u| u.to_be_bytes()).collect(), 8u8) };
        let to = ctx.require_str("to")?.trim_start_matches('+');
        let mut m = Vec::new();
        cstr(&mut m, ""); m.extend_from_slice(&[if ctx.cfg_str("from").map(|f| f.chars().all(|c| c.is_ascii_digit())).unwrap_or(true) { 1 } else { 5 }, 0]);
        cstr(&mut m, ctx.cfg_str_or("from", "")); m.extend_from_slice(&[1, 1]); cstr(&mut m, to);
        let receipt = ctx.config.get("delivery_receipt").and_then(|v| v.as_bool()).unwrap_or(false) as u8;
        m.extend_from_slice(&[0, 0, 0]); cstr(&mut m, ""); cstr(&mut m, ""); m.extend_from_slice(&[receipt, 0, coding, 0]);
        if data.len() <= 254 { m.push(data.len() as u8); m.extend_from_slice(&data); }
        else { m.push(0); m.extend_from_slice(&0x0424u16.to_be_bytes()); m.extend_from_slice(&(data.len() as u16).to_be_bytes()); m.extend_from_slice(&data); } // message_payload TLV
        s.write_all(&pdu(SUBMIT_SM, 2, &m)).await.map_err(net)?;
        let resp = tokio::time::timeout(Duration::from_secs(15), expect(&mut s, SUBMIT_SM, 2)).await.map_err(|_| AgentError::new("TIMEOUT", "submit timed out").retryable())??;
        let id = resp.split(|b| *b == 0).next().map(|b| String::from_utf8_lossy(b).to_string()).unwrap_or_default();
        let _ = s.write_all(&pdu(UNBIND, 3, &[])).await;
        ctx.info(format!("SMS accepted, message id {id}"));
        Ok(input.with_body(json!({"message_id": id, "to": to, "encoding": if coding == 0 { "gsm" } else { "ucs2" }, "bytes": data.len()})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    use std::sync::{Arc, Mutex};

    /// A one-connection SMSC: accepts binds for system `esme`/`pw`, records submit_sm bodies, answers with message id `m-42`.
    async fn smsc() -> (u16, Arc<Mutex<Vec<Vec<u8>>>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(vec![])); let s2 = seen.clone();
        tokio::spawn(async move { loop { let Ok((mut s, _)) = l.accept().await else { return };
            let seen = s2.clone();
            tokio::spawn(async move { while let Ok((cmd, seq, body)) = read_pdu(&mut s).await {
                let (status, resp): (u32, Vec<u8>) = match cmd {
                    BIND_TRANSMITTER => { let ok = body.starts_with(b"esme\0pw\0"); (if ok { 0 } else { 0x0E }, b"smsc\0".to_vec()) }
                    SUBMIT_SM => { seen.lock().unwrap().push(body); (0, b"m-42\0".to_vec()) }
                    _ => return,
                };
                let mut p = pdu(cmd | RESP, seq, &resp); p[8..12].copy_from_slice(&status.to_be_bytes());
                if s.write_all(&p).await.is_err() { return; }
            } });
        } });
        (port, seen)
    }

    #[tokio::test]
    async fn sends_ascii_and_ucs2_messages_and_reports_bind_failure() {
        let (port, seen) = smsc().await;
        let run = |cfg: Value| { let mut c = json!({"host": "127.0.0.1", "port": port, "system_id": "esme", "password": "pw", "from": "ACME", "to": "+5511999990000"}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { Smpp.execute(&c, Envelope::new("e", json!(null))).await } };
        let a = run(json!({"text":"Hello"})).await.unwrap().body;
        assert_eq!((a["message_id"].as_str(), a["encoding"].as_str()), (Some("m-42"), Some("gsm")));
        let u = run(json!({"text":"Olá, você"})).await.unwrap().body;
        assert_eq!(u["encoding"], "ucs2");
        let long = run(json!({"text": "x".repeat(300)})).await.unwrap().body;
        assert_eq!(long["bytes"], 300);
        let bodies = seen.lock().unwrap().clone();
        assert!(bodies[0].windows(5).any(|w| w == b"Hello") && bodies[0].windows(13).any(|w| w == b"5511999990000"), "{:?}", bodies[0]);
        assert!(bodies[2].windows(2).any(|w| w == [0x04, 0x24])); // long text uses the message_payload TLV
        assert_eq!(run(json!({"text":"x","password":"bad"})).await.unwrap_err().code, "SMPP_AUTH");
        assert!(run(json!({"text":"x","to":"abc"})).await.unwrap_err().message.contains("`to`"));
    }

    #[tokio::test]
    async fn unreachable_smsc_is_retryable() {
        let e = Smpp.execute(&ctx(json!({"host":"127.0.0.1","port":1,"system_id":"a","password":"b","to":"1","text":"x"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
    }
}

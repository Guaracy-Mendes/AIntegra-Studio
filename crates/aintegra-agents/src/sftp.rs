//! `ftp` (SFTP): list, read, write, delete, rename and stat files on an SSH server. Password or private-key auth.
//! Set `host_key` (the SHA-256 fingerprint, `SHA256:…`) to pin the server; without it the key is accepted on first use.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use base64::Engine as _;
use russh::keys::{decode_secret_key, ssh_key::HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::client;
use russh_sftp::{client::SftpSession, protocol::OpenFlags};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::AsyncWriteExt;

pub fn register(r: &mut Registry) { r.register(Sftp); }

struct Handler { pin: Option<String> }
impl client::Handler for Handler {
    type Error = russh::Error;
    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let Some(pin) = &self.pin else { return Ok(true) };
        let fp = match key { PublicKeyOrCertificate::PublicKey { key, .. } => key.fingerprint(HashAlg::Sha256).to_string(), _ => return Ok(false) };
        Ok(&fp == pin)
    }
}

fn io(msg: impl std::fmt::Display) -> AgentError { AgentError::new("SFTP_ERROR", msg.to_string()) }
fn net(msg: impl std::fmt::Display) -> AgentError { AgentError::new("SFTP_UNAVAILABLE", msg.to_string()).retryable() }

pub struct Sftp;
#[async_trait]
impl Agent for Sftp {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("ftp", "SFTP", "Connectors", "List, read, write, delete and rename files over SFTP").schema(json!({
            "type":"object","required":["host","username","operation"],"properties":{"protocol":{"enum":["sftp","ftp","ftps"],"description":"default sftp; ftp is plain, unencrypted FTP; ftps is FTP with explicit TLS"},"host":{"type":"string"},"port":{"type":"integer"},"username":{"type":"string"},
            "password":{"type":"string"},"private_key":{"type":"string","description":"PEM / OpenSSH private key"},"host_key":{"type":"string","description":"SHA256:… fingerprint to pin"},
            "operation":{"enum":["list","read","write","delete","rename","stat"]},"path":{"type":"string"},"to":{"type":"string"},
            "content":{},"encoding":{"enum":["utf8","base64"]}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        for k in ["host", "username", "path"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")); } }
        if c.get("password").is_none() && c.get("private_key").is_none() { e.push("`password` or `private_key` is required".into()); }
        match c.get("operation").and_then(|v| v.as_str()) { Some("list" | "read" | "write" | "delete" | "stat") => {} Some("rename") => if c.get("to").is_none() { e.push("`to` is required".into()) }, _ => e.push("`operation` is not valid".into()) }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        if matches!(ctx.cfg_str("protocol"), Some("ftp" | "ftps")) { return ftp(ctx, input).await; }
        let (host, user) = (ctx.require_str("host")?, ctx.require_str("username")?);
        let port = ctx.config.get("port").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(22) as u16;
        let cfg = Arc::new(client::Config { nodelay: true, inactivity_timeout: Some(std::time::Duration::from_secs(60)), ..Default::default() });
        let mut session = tokio::time::timeout(std::time::Duration::from_secs(10), client::connect(cfg, (host, port), Handler { pin: ctx.cfg_str("host_key").map(String::from) })).await
            .map_err(|_| AgentError::new("TIMEOUT", "SFTP connect timed out").retryable())?.map_err(|e| net(format!("cannot connect to {host}:{port}: {e}")))?;
        let auth = if let Some(pem) = ctx.cfg_str("private_key") {
            let key = decode_secret_key(pem, ctx.cfg_str("passphrase")).map_err(|e| AgentError::config(format!("bad private_key: {e}")))?;
            session.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), None)).await
        } else { session.authenticate_password(user, ctx.require_str("password")?).await }.map_err(net)?;
        if !auth.success() { return Err(AgentError::new("SFTP_AUTH", "authentication failed")); }
        let ch = session.channel_open_session().await.map_err(net)?;
        ch.request_subsystem(true, "sftp").await.map_err(net)?;
        let sftp = SftpSession::new(ch.into_stream()).await.map_err(net)?;
        let path = ctx.require_str("path")?.to_string();
        let body = match ctx.require_str("operation")? {
            "list" => Value::Array(sftp.read_dir(path.clone()).await.map_err(io)?.map(|e| { let m = e.metadata(); json!({"name": e.file_name(), "size": m.size, "is_dir": e.file_type().is_dir(), "modified": m.mtime}) }).collect()),
            "read" => {
                let bytes = sftp.read(path.clone()).await.map_err(io)?;
                match String::from_utf8(bytes.clone()) { Ok(t) if ctx.cfg_str("encoding") != Some("base64") => json!({"path": path, "size": bytes.len(), "content": t, "encoding": "utf8"}),
                    _ => json!({"path": path, "size": bytes.len(), "content": base64::engine::general_purpose::STANDARD.encode(&bytes), "encoding": "base64"}) }
            }
            "write" => {
                let content = ctx.config.get("content").unwrap_or(&input.body);
                let bytes = match (content, ctx.cfg_str("encoding")) {
                    (Value::String(s), Some("base64")) => base64::engine::general_purpose::STANDARD.decode(s).map_err(|e| AgentError::config(format!("content is not valid base64: {e}")))?,
                    (Value::String(s), _) => s.clone().into_bytes(), (o, _) => serde_json::to_vec(o).unwrap_or_default() };
                let mut f = sftp.open_with_flags(path.clone(), OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE).await.map_err(io)?;
                f.write_all(&bytes).await.map_err(io)?; f.shutdown().await.map_err(io)?;
                json!({"path": path, "written": bytes.len()})
            }
            "delete" => { sftp.remove_file(path.clone()).await.map_err(io)?; json!({"deleted": path}) }
            "rename" => { sftp.rename(path.clone(), ctx.require_str("to")?.to_string()).await.map_err(io)?; json!({"renamed": path, "to": ctx.require_str("to")?}) }
            _ => { let m = sftp.metadata(path.clone()).await.map_err(io)?; json!({"path": path, "size": m.size, "is_dir": m.is_dir(), "modified": m.mtime}) }
        };
        let _ = sftp.close().await;
        Ok(input.with_body(body))
    }
}

/// The file operations, shared by the plain and TLS stream types (which are different Rust types).
macro_rules! ftp_ops {
    ($f:ident, $ctx:ident, $input:ident) => {{
        let path = $ctx.require_str("path")?.to_string();
        match $ctx.require_str("operation")? {
            "list" => Value::Array($f.nlst(Some(&path)).await.map_err(ftp_err)?.into_iter().map(|n| json!({"name": n.rsplit('/').next().unwrap_or(&n)})).collect()),
            "read" => {
                let bytes: Vec<u8> = $f.retr(&path, |mut st| Box::pin(async move {
                    let mut b = Vec::new();
                    tokio::io::AsyncReadExt::read_to_end(&mut st, &mut b).await.map_err(suppaftp::FtpError::ConnectionError)?;
                    Ok((b, st))
                })).await.map_err(ftp_err)?;
                match String::from_utf8(bytes.clone()) { Ok(t) if $ctx.cfg_str("encoding") != Some("base64") => json!({"path": path, "size": bytes.len(), "content": t, "encoding": "utf8"}),
                    _ => json!({"path": path, "size": bytes.len(), "content": base64::engine::general_purpose::STANDARD.encode(&bytes), "encoding": "base64"}) }
            }
            "write" => {
                let content = $ctx.config.get("content").unwrap_or(&$input.body);
                let bytes = match (content, $ctx.cfg_str("encoding")) {
                    (Value::String(s), Some("base64")) => base64::engine::general_purpose::STANDARD.decode(s).map_err(|e| AgentError::config(format!("content is not valid base64: {e}")))?,
                    (Value::String(s), _) => s.clone().into_bytes(), (o, _) => serde_json::to_vec(o).unwrap_or_default() };
                let n = bytes.len();
                $f.put_file(&path, &mut std::io::Cursor::new(bytes)).await.map_err(ftp_err)?;
                json!({"path": path, "written": n})
            }
            "delete" => { $f.rm(&path).await.map_err(ftp_err)?; json!({"deleted": path}) }
            "rename" => { $f.rename(&path, &$ctx.require_str("to")?.to_string()).await.map_err(ftp_err)?; json!({"renamed": path, "to": $ctx.require_str("to")?}) }
            _ => json!({"path": path, "size": $f.size(&path).await.map_err(ftp_err)?}),
        }
    }};
}

/// FTP (passive mode). `protocol: "ftp"` is unencrypted; `"ftps"` upgrades the control and data channels with explicit TLS
/// (`AUTH TLS`), verified against the built-in roots plus an optional `ca_cert` PEM.
async fn ftp(ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
    use suppaftp::tokio::{AsyncFtpStream, AsyncRustlsConnector, AsyncRustlsFtpStream};
    let (host, user) = (ctx.require_str("host")?, ctx.require_str("username")?);
    let port = ctx.config.get("port").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).unwrap_or(21);
    let secure = ctx.cfg_str("protocol") == Some("ftps");
    let t = std::time::Duration::from_secs(10);
    let to = || AgentError::new("TIMEOUT", "FTP connect timed out").retryable();
    if !secure {
        let mut f = tokio::time::timeout(t, AsyncFtpStream::connect(format!("{host}:{port}"))).await.map_err(|_| to())?.map_err(ftp_err)?;
        f.login(user, ctx.cfg_str_or("password", "")).await.map_err(ftp_err)?;
        let body = ftp_ops!(f, ctx, input);
        let _ = f.quit().await;
        return Ok(input.with_body(body));
    }
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(pem) = ctx.cfg_str("ca_cert") {
        use rustls::pki_types::{pem::PemObject, CertificateDer};
        for c in CertificateDer::pem_slice_iter(pem.as_bytes()) { roots.add(c.map_err(|e| AgentError::config(format!("bad ca_cert: {e}")))?).map_err(|e| AgentError::config(format!("bad ca_cert: {e}")))?; }
    }
    let cc = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider())).with_safe_default_protocol_versions()
        .map_err(|e| AgentError::config(e.to_string()))?.with_root_certificates(roots).with_no_client_auth();
    let conn = AsyncRustlsConnector::from(tokio_rustls::TlsConnector::from(std::sync::Arc::new(cc)));
    let f = tokio::time::timeout(t, AsyncRustlsFtpStream::connect(format!("{host}:{port}"))).await.map_err(|_| to())?.map_err(ftp_err)?;
    let mut f = f.into_secure(conn, host).await.map_err(ftp_err)?;
    f.login(user, ctx.cfg_str_or("password", "")).await.map_err(ftp_err)?;
    let body = ftp_ops!(f, ctx, input);
    let _ = f.quit().await;
    Ok(input.with_body(body))
}

fn ftp_err(e: suppaftp::FtpError) -> AgentError {
    match e {
        suppaftp::FtpError::ConnectionError(_) => net(e), // I/O failures are transient
        suppaftp::FtpError::UnexpectedResponse(ref r) if r.status == suppaftp::Status::NotLoggedIn => AgentError::new("SFTP_AUTH", "authentication failed"),
        other => io(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[tokio::test]
    async fn file_operations_against_real_sftp_server() {
        let Ok(hp) = std::env::var("AINTEGRA_TEST_SFTP") else { eprintln!("skipped: no AINTEGRA_TEST_SFTP"); return };
        let (host, port) = hp.split_once(':').unwrap();
        let run = |cfg: Value| { let mut c = json!({"host": host, "port": port, "username": "demo", "password": "demopass"}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { Sftp.execute(&c, Envelope::new("e", json!(null))).await } };
        let _ = run(json!({"operation":"delete","path":"upload/a.txt"})).await;
        let _ = run(json!({"operation":"delete","path":"upload/b.txt"})).await;
        assert_eq!(run(json!({"operation":"write","path":"upload/a.txt","content":"hello sftp"})).await.unwrap().body["written"], 10);
        assert_eq!(run(json!({"operation":"read","path":"upload/a.txt"})).await.unwrap().body["content"], "hello sftp");
        run(json!({"operation":"rename","path":"upload/a.txt","to":"upload/b.txt"})).await.unwrap();
        let l = run(json!({"operation":"list","path":"upload"})).await.unwrap().body;
        assert!(l.as_array().unwrap().iter().any(|f| f["name"] == "b.txt" && f["size"] == 10), "{l}");
        assert_eq!(run(json!({"operation":"stat","path":"upload/b.txt"})).await.unwrap().body["size"], 10);
        run(json!({"operation":"write","path":"upload/b.txt","content":"AAEC","encoding":"base64"})).await.unwrap();
        assert_eq!(run(json!({"operation":"read","path":"upload/b.txt","encoding":"base64"})).await.unwrap().body["content"], "AAEC");
        run(json!({"operation":"delete","path":"upload/b.txt"})).await.unwrap();
        assert_eq!(run(json!({"operation":"read","path":"upload/b.txt"})).await.unwrap_err().code, "SFTP_ERROR");
        assert_eq!(run(json!({"operation":"list","path":"upload","password":"wrong"})).await.unwrap_err().code, "SFTP_AUTH");
        assert_eq!(run(json!({"operation":"list","path":"upload","host_key":"SHA256:nope"})).await.unwrap_err().retryable, true); // a pinned key that does not match refuses the connection
    }

    #[tokio::test]
    async fn plain_ftp_against_real_server() {
        let Ok(hp) = std::env::var("AINTEGRA_TEST_FTP") else { eprintln!("skipped: no AINTEGRA_TEST_FTP"); return };
        let (host, port) = hp.split_once(':').unwrap();
        let run = |cfg: Value| { let mut c = json!({"protocol": "ftp", "host": host, "port": port, "username": "demo", "password": "demopass", "path": "a.txt"}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { Sftp.execute(&c, Envelope::new("e", json!(null))).await } };
        let _ = run(json!({"operation":"delete"})).await;
        let _ = run(json!({"operation":"delete","path":"b.txt"})).await;
        assert_eq!(run(json!({"operation":"write","content":"hello ftp"})).await.unwrap().body["written"], 9);
        assert_eq!(run(json!({"operation":"read"})).await.unwrap().body["content"], "hello ftp");
        assert_eq!(run(json!({"operation":"stat"})).await.unwrap().body["size"], 9);
        run(json!({"operation":"rename","to":"b.txt"})).await.unwrap();
        let l = run(json!({"operation":"list","path":"."})).await.unwrap().body;
        assert!(l.as_array().unwrap().iter().any(|f| f["name"] == "b.txt"), "{l}");
        run(json!({"operation":"delete","path":"b.txt"})).await.unwrap();
        assert_eq!(run(json!({"operation":"read"})).await.unwrap_err().code, "SFTP_ERROR");
        assert_eq!(run(json!({"operation":"list","path":".","password":"wrong"})).await.unwrap_err().code, "SFTP_AUTH");
    }

    #[tokio::test]
    async fn unreachable_server_is_retryable() {
        let e = Sftp.execute(&ctx(json!({"host":"127.0.0.1","port":1,"username":"u","password":"p","operation":"list","path":"."})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
    }

    #[tokio::test]
    async fn ftps_uses_explicit_tls_and_checks_the_certificate() {
        let (Ok(hp), Ok(ca)) = (std::env::var("AINTEGRA_TEST_FTPS"), std::env::var("AINTEGRA_TEST_FTPS_CA")) else { eprintln!("skipped: no AINTEGRA_TEST_FTPS"); return };
        let (host, port) = hp.split_once(':').unwrap();
        let pem = std::fs::read_to_string(ca).unwrap();
        let run = |cfg: Value| { let mut c = json!({"protocol": "ftps", "host": host, "port": port, "username": "demo", "password": "demopass", "path": "s.txt"}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { Sftp.execute(&c, Envelope::new("e", json!(null))).await } };
        let _ = run(json!({"operation":"delete","ca_cert":pem})).await;
        assert_eq!(run(json!({"operation":"write","content":"secret","ca_cert":pem})).await.unwrap().body["written"], 6);
        assert_eq!(run(json!({"operation":"read","ca_cert":pem})).await.unwrap().body["content"], "secret");
        run(json!({"operation":"delete","ca_cert":pem})).await.unwrap();
        // an unknown certificate authority is refused
        assert!(run(json!({"operation":"read"})).await.is_err());
    }
}

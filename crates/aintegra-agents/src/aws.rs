//! `aws`: S3, SQS and SNS over plain HTTPS with Signature Version 4 signing (no SDK, so it also works
//! against MinIO / LocalStack through `endpoint`). Credentials come from `access_key` / `secret_key`
//! (use `${secret.x}`), with an optional `session_token`.
use crate::http::{call, client};
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub fn register(r: &mut Registry) { r.register(Aws); }

fn hmac(key: &[u8], data: &str) -> Vec<u8> { let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(key).unwrap(); m.update(data.as_bytes()); m.finalize().into_bytes().to_vec() }
pub fn sha_hex(b: &[u8]) -> String { hex::encode(Sha256::digest(b)) }

fn enc(s: &str, keep_slash: bool) -> String {
    s.bytes().map(|b| match b { b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(), b'/' if keep_slash => "/".into(), _ => format!("%{b:02X}") }).collect()
}

pub struct Signed { pub authorization: String, pub amz_date: String, pub payload_hash: String }

/// Computes the SigV4 `Authorization` header. `headers` must hold every header to sign (lowercase names, incl. `host`).
#[allow(clippy::too_many_arguments)]
pub fn sign(method: &str, path: &str, query: &[(String, String)], headers: &Map<String, Value>, payload: &[u8], region: &str, service: &str, ak: &str, sk: &str, amz_date: &str) -> Signed {
    let day = &amz_date[..8];
    let payload_hash = sha_hex(payload);
    let mut hs: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_lowercase(), v.as_str().unwrap_or_default().trim().to_string())).collect();
    hs.sort();
    let canon_headers: String = hs.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let signed = hs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
    let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (enc(k, false), enc(v, false))).collect();
    q.sort();
    let cq = q.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&");
    let canonical = format!("{method}\n{}\n{cq}\n{canon_headers}\n{signed}\n{payload_hash}", enc(path, true));
    let scope = format!("{day}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}", sha_hex(canonical.as_bytes()));
    let k = hmac(&hmac(&hmac(&hmac(format!("AWS4{sk}").as_bytes(), day), region), service), "aws4_request");
    let sig = hex::encode(hmac(&k, &to_sign));
    Signed { authorization: format!("AWS4-HMAC-SHA256 Credential={ak}/{scope}, SignedHeaders={signed}, Signature={sig}"), amz_date: amz_date.into(), payload_hash }
}

pub struct Aws;

fn now_amz() -> String { chrono_like_now() }
fn chrono_like_now() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468; let era = z.div_euclid(146_097); let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365; let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 }; let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[async_trait]
impl Agent for Aws {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("aws", "AWS", "Connectors", "S3, SQS and SNS with SigV4 signing (also MinIO / LocalStack)").schema(json!({
            "type":"object","required":["operation","access_key","secret_key"],"properties":{
            "operation":{"enum":["s3_get","s3_put","s3_delete","s3_list","sqs_send","sns_publish"]},"region":{"type":"string"},"endpoint":{"type":"string"},
            "access_key":{"type":"string"},"secret_key":{"type":"string"},"session_token":{"type":"string"},
            "bucket":{"type":"string"},"key":{"type":"string"},"prefix":{"type":"string"},"body":{},"content_type":{"type":"string"},
            "queue_url":{"type":"string"},"topic_arn":{"type":"string"},"message":{"type":"string"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        match c.get("operation").and_then(|v| v.as_str()) { Some("s3_get" | "s3_put" | "s3_delete" | "s3_list" | "sqs_send" | "sns_publish") => Ok(()), _ => Err(vec!["`operation` must be one of s3_get, s3_put, s3_delete, s3_list, sqs_send, sns_publish".into()]) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let (op, region) = (ctx.require_str("operation")?, ctx.cfg_str_or("region", "us-east-1"));
        let (ak, sk) = (ctx.require_str("access_key")?, ctx.require_str("secret_key")?);
        let service = if op.starts_with("s3") { "s3" } else if op.starts_with("sqs") { "sqs" } else { "sns" };
        let endpoint = ctx.cfg_str("endpoint").map(|e| e.trim_end_matches('/').to_string()).unwrap_or_else(|| match service { "s3" => format!("https://s3.{region}.amazonaws.com"), s => format!("https://{s}.{region}.amazonaws.com") });
        let form = |pairs: &[(&str, &str)]| serde_urlencoded::to_string(pairs).unwrap_or_default();
        let (method, base, path, query, body, ctype): (&str, String, String, Vec<(String, String)>, String, Option<&str>) = match op {
            "s3_get" | "s3_put" | "s3_delete" => {
                let p = format!("/{}/{}", ctx.require_str("bucket")?, ctx.require_str("key")?);
                let m = match op { "s3_get" => "GET", "s3_put" => "PUT", _ => "DELETE" };
                let body = if op == "s3_put" { match ctx.config.get("body").unwrap_or(&input.body) { Value::String(s) => s.clone(), o => o.to_string() } } else { String::new() };
                let ct = if op == "s3_put" { Some(ctx.cfg_str("content_type").unwrap_or(if ctx.config.get("body").unwrap_or(&input.body).is_string() { "text/plain" } else { "application/json" })) } else { None };
                (m, endpoint.clone(), p, vec![], body, ct)
            }
            "s3_list" => ("GET", endpoint.clone(), format!("/{}", ctx.require_str("bucket")?), vec![("list-type".into(), "2".into()), ("prefix".into(), ctx.cfg_str_or("prefix", "").into())], String::new(), None),
            "sqs_send" => {
                let q = ctx.require_str("queue_url")?; let u = q.split_once("://").map(|(_, r)| r).unwrap_or(q);
                let (host, p) = u.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((u, "/".into()));
                let scheme = if q.starts_with("http://") { "http" } else { "https" };
                ("POST", format!("{scheme}://{host}"), p, vec![], form(&[("Action", "SendMessage"), ("MessageBody", &msg(ctx, &input)), ("Version", "2012-11-05")]), Some("application/x-www-form-urlencoded"))
            }
            _ => ("POST", endpoint.clone(), "/".into(), vec![], form(&[("Action", "Publish"), ("TopicArn", ctx.require_str("topic_arn")?), ("Message", &msg(ctx, &input)), ("Version", "2010-03-31")]), Some("application/x-www-form-urlencoded")),
        };
        let host = base.split_once("://").map(|(_, h)| h).unwrap_or(&base).to_string();
        let amz = now_amz();
        let mut h = Map::new();
        h.insert("host".into(), json!(host));
        h.insert("x-amz-date".into(), json!(amz));
        h.insert("x-amz-content-sha256".into(), json!(sha_hex(body.as_bytes())));
        if let Some(t) = ctx.cfg_str("session_token") { h.insert("x-amz-security-token".into(), json!(t)); }
        if let Some(c) = ctype { h.insert("content-type".into(), json!(c)); }
        let signed = sign(method, &path, &query, &h, body.as_bytes(), region, service, ak, sk, &amz);
        h.insert("authorization".into(), json!(signed.authorization));
        h.remove("host");
        let qs = if query.is_empty() { String::new() } else { format!("?{}", query.iter().map(|(k, v)| format!("{}={}", enc(k, false), enc(v, false))).collect::<Vec<_>>().join("&")) };
        let url = format!("{base}{}{qs}", enc(&path, true));
        ctx.info(format!("{method} {service}:{op}"));
        let bv = Value::String(body);
        let out = call(&client(), method, &url, Some(&h), None, if bv.as_str() == Some("") { None } else { Some(&bv) }, 30_000).await?;
        Ok(input.with_body(json!({"status": out["status"], "body": out["body"], "headers": out["headers"]})))
    }
}

fn msg(ctx: &AgentCtx, input: &Envelope) -> String {
    match ctx.config.get("message").or(ctx.config.get("body")).unwrap_or(&input.body) { Value::String(s) => s.clone(), o => o.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// The worked example from the AWS S3 documentation ("GET Object" with a Range header).
    #[test]
    fn sigv4_matches_the_aws_documentation_vector() {
        let mut h = Map::new();
        h.insert("host".into(), json!("examplebucket.s3.amazonaws.com"));
        h.insert("range".into(), json!("bytes=0-9"));
        h.insert("x-amz-content-sha256".into(), json!("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"));
        h.insert("x-amz-date".into(), json!("20130524T000000Z"));
        let s = sign("GET", "/test.txt", &[], &h, b"", "us-east-1", "s3", "AKIAIOSFODNN7EXAMPLE", "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY", "20130524T000000Z");
        assert!(s.authorization.ends_with("Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41"), "{}", s.authorization);
        assert!(s.authorization.contains("SignedHeaders=host;range;x-amz-content-sha256;x-amz-date"));
    }

    #[test]
    fn amz_date_is_well_formed() { let d = now_amz(); assert_eq!(d.len(), 16); assert!(d.starts_with("20") && d.ends_with('Z') && &d[8..9] == "T", "{d}"); }

    async fn stub() -> (String, Arc<Mutex<Vec<String>>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(vec![])); let s2 = seen.clone();
        tokio::spawn(async move { loop { if let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 65536]; let mut n = 0;
            loop {
                let k = s.read(&mut buf[n..]).await.unwrap_or(0); n += k;
                let t = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some(h) = t.find("\r\n\r\n") {
                    let len: usize = t[..h].to_lowercase().split("content-length:").nth(1).and_then(|x| x.lines().next()).and_then(|x| x.trim().parse().ok()).unwrap_or(0);
                    if n >= h + 4 + len { break; }
                }
                if k == 0 { break; }
            }
            s2.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_string());
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok").await;
        } } });
        (format!("http://{addr}"), seen)
    }

    #[tokio::test]
    async fn s3_put_sqs_and_sns_send_signed_requests() {
        let (u, seen) = stub().await;
        let e = || Envelope::new("e", json!(null));
        let base = json!({"endpoint": u, "access_key": "AK", "secret_key": "SK", "region": "eu-west-1"});
        let mk = |extra: Value| { let mut c = base.clone(); for (k, v) in extra.as_object().unwrap() { c[k] = v.clone(); } c };
        Aws.execute(&ctx(mk(json!({"operation":"s3_put","bucket":"b","key":"dir/a b.json","body":{"x":1}}))), e()).await.unwrap();
        Aws.execute(&ctx(mk(json!({"operation":"s3_list","bucket":"b","prefix":"dir/"}))), e()).await.unwrap();
        Aws.execute(&ctx(mk(json!({"operation":"sqs_send","queue_url":format!("{u}/123/q1"),"message":"hello"}))), e()).await.unwrap();
        Aws.execute(&ctx(mk(json!({"operation":"sns_publish","topic_arn":"arn:aws:sns:eu-west-1:1:t","message":"hi"}))), e()).await.unwrap();
        let r = seen.lock().unwrap().clone();
        assert!(r[0].starts_with("PUT /b/dir/a%20b.json HTTP/1.1") && r[0].ends_with(r#"{"x":1}"#), "{}", r[0]);
        for q in &r { let l = q.to_lowercase(); assert!(l.contains("authorization: aws4-hmac-sha256 credential=ak/") && l.contains("/eu-west-1/") && l.contains("x-amz-content-sha256:"), "{q}"); }
        assert!(r[1].starts_with("GET /b?list-type=2&prefix=dir%2F "), "{}", r[1]);
        assert!(r[2].starts_with("POST /123/q1 ") && r[2].contains("Action=SendMessage&MessageBody=hello"), "{}", r[2]);
        assert!(r[3].contains("Action=Publish") && r[3].contains("TopicArn=arn%3Aaws%3Asns"), "{}", r[3]);
    }
}

//! `grpc`: call a unary gRPC method with JSON in and JSON out. The message schema comes from server reflection
//! (the server must expose `grpc.reflection.v1`) or from a base64 `descriptor_set` (`protoc --descriptor_set_out`).
//! `https://` endpoints use the built-in public roots; add `ca_cert` (PEM) to trust a private CA.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use base64::Engine as _;
use prost::Message;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor};
use serde_json::{json, Value};
use std::time::Duration;
use tonic::{client::Grpc, codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder}, metadata::MetadataValue, transport::{Certificate, ClientTlsConfig, Endpoint}, Code, Request, Status};
use tonic_reflection::pb::v1::{server_reflection_client::ServerReflectionClient, server_reflection_request::MessageRequest, server_reflection_response::MessageResponse, ServerReflectionRequest};

pub fn register(r: &mut Registry) { r.register(GrpcCall); }

/// Passes already-encoded protobuf bytes through tonic unchanged.
#[derive(Default, Clone)]
struct RawCodec;
struct RawEnc; struct RawDec;
impl Encoder for RawEnc { type Item = Vec<u8>; type Error = Status; fn encode(&mut self, item: Vec<u8>, dst: &mut EncodeBuf<'_>) -> Result<(), Status> { use bytes::BufMut; dst.put_slice(&item); Ok(()) } }
impl Decoder for RawDec { type Item = Vec<u8>; type Error = Status; fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<Vec<u8>>, Status> { use bytes::Buf; Ok(Some(src.copy_to_bytes(src.remaining()).to_vec())) } }
impl Codec for RawCodec { type Encode = Vec<u8>; type Decode = Vec<u8>; type Encoder = RawEnc; type Decoder = RawDec; fn encoder(&mut self) -> RawEnc { RawEnc } fn decoder(&mut self) -> RawDec { RawDec } }

fn status_err(s: Status, url: &str) -> AgentError {
    let retry = matches!(s.code(), Code::Unavailable | Code::DeadlineExceeded | Code::ResourceExhausted | Code::Aborted);
    let e = AgentError::new(format!("GRPC_{:?}", s.code()).to_uppercase(), s.message().replace(url, "<url>"));
    if retry { e.retryable() } else { e }
}

/// Fetches the service's file descriptors (and their imports) over server reflection.
async fn reflect(channel: tonic::transport::Channel, service: &str, url: &str) -> Result<DescriptorPool, AgentError> {
    let mut client = ServerReflectionClient::new(channel);
    let mut files: Vec<prost_types::FileDescriptorProto> = vec![];
    let mut pending: Vec<MessageRequest> = vec![MessageRequest::FileContainingSymbol(service.to_string())];
    let mut seen = std::collections::HashSet::new();
    while let Some(req) = pending.pop() {
        let rq = ServerReflectionRequest { host: String::new(), message_request: Some(req) };
        let mut stream = client.server_reflection_info(tokio_stream::once(rq)).await.map_err(|s| status_err(s, url))?.into_inner();
        while let Some(resp) = stream.message().await.map_err(|s| status_err(s, url))? {
            match resp.message_response {
                Some(MessageResponse::FileDescriptorResponse(r)) => for raw in r.file_descriptor_proto {
                    let f = prost_types::FileDescriptorProto::decode(raw.as_slice()).map_err(|e| AgentError::new("GRPC_REFLECTION", e.to_string()))?;
                    if seen.insert(f.name().to_string()) { for d in &f.dependency { if !seen.contains(d) { pending.push(MessageRequest::FileByFilename(d.clone())); } } files.push(f); }
                },
                Some(MessageResponse::ErrorResponse(e)) => return Err(AgentError::new("GRPC_REFLECTION", format!("server reflection: {}", e.error_message))),
                _ => {}
            }
        }
    }
    let mut pool = DescriptorPool::new();
    pool.add_file_descriptor_protos(files).map_err(|e| AgentError::new("GRPC_REFLECTION", e.to_string()))?;
    Ok(pool)
}

pub struct GrpcCall;
#[async_trait]
impl Agent for GrpcCall {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("grpc", "gRPC", "Connectors", "Call a unary gRPC method with JSON request and response").schema(json!({
            "type":"object","required":["url","method"],"properties":{"url":{"type":"string","description":"http://host:port"},"method":{"type":"string","description":"package.Service/Method"},
            "request":{},"metadata":{"type":"object"},"descriptor_set":{"type":"string","description":"base64 FileDescriptorSet; omit to use server reflection"},"ca_cert":{"type":"string","description":"PEM CA to trust for https"},"timeout_ms":{"type":"integer"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        match c.get("url").and_then(|v| v.as_str()) { Some(u) if u.starts_with("http://") || u.starts_with("https://") => {} Some(_) => e.push("`url` must start with http:// or https://".into()), None => e.push("`url` is required".into()) }
        match c.get("method").and_then(|v| v.as_str()) { Some(m) if m.contains('/') => {} _ => e.push("`method` must look like package.Service/Method".into()) }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let (url, method) = (ctx.require_str("url")?, ctx.require_str("method")?);
        let (service, name) = method.trim_start_matches('/').split_once('/').unwrap();
        let timeout = Duration::from_millis(ctx.config.get("timeout_ms").and_then(|v| v.as_u64()).unwrap_or(15_000));
        let mut ep = Endpoint::from_shared(url.to_string()).map_err(|e| AgentError::config(e.to_string()))?.connect_timeout(Duration::from_secs(5)).timeout(timeout);
        if url.starts_with("https://") {
            let mut tls = ClientTlsConfig::new().with_webpki_roots();
            if let Some(ca) = ctx.cfg_str("ca_cert") { tls = tls.ca_certificate(Certificate::from_pem(ca)); }
            ep = ep.tls_config(tls).map_err(|e| AgentError::config(format!("bad TLS settings: {e}")))?;
        }
        let channel = ep
            .connect().await.map_err(|e| AgentError::new("GRPC_UNAVAILABLE", format!("cannot connect to {url}: {e}")).retryable())?;
        let pool = match ctx.cfg_str("descriptor_set") {
            Some(b) => DescriptorPool::decode(base64::engine::general_purpose::STANDARD.decode(b).map_err(|e| AgentError::config(format!("descriptor_set is not base64: {e}")))?.as_slice()).map_err(|e| AgentError::config(format!("bad descriptor_set: {e}")))?,
            None => reflect(channel.clone(), service, url).await?,
        };
        let svc = pool.get_service_by_name(service).ok_or_else(|| AgentError::config(format!("service `{service}` not found")))?;
        let m = svc.methods().find(|m| m.name() == name).ok_or_else(|| AgentError::config(format!("method `{name}` not found in `{service}`")))?;
        if m.is_client_streaming() || m.is_server_streaming() { return Err(AgentError::config("streaming methods are not supported; use a unary method")); }
        let req_json = ctx.config.get("request").cloned().unwrap_or_else(|| input.body.clone());
        let msg: DynamicMessage = DynamicMessage::deserialize(m.input(), req_json).map_err(|e| AgentError::config(format!("request does not match {}: {e}", m.input().full_name())))?;
        let mut req = Request::new(msg.encode_to_vec());
        if let Some(md) = ctx.config.get("metadata").and_then(|v| v.as_object()) {
            for (k, v) in md { if let (Ok(k), Ok(v)) = (k.parse::<tonic::metadata::MetadataKey<tonic::metadata::Ascii>>(), v.as_str().unwrap_or("").parse::<MetadataValue<_>>()) { req.metadata_mut().insert(k, v); } }
        }
        let path: http::uri::PathAndQuery = format!("/{service}/{name}").parse().map_err(|_| AgentError::config("bad method"))?;
        let mut grpc = Grpc::new(channel);
        grpc.ready().await.map_err(|e| AgentError::new("GRPC_UNAVAILABLE", e.to_string()).retryable())?;
        ctx.info(format!("gRPC {service}/{name}"));
        let resp = grpc.unary(req, path, RawCodec).await.map_err(|s| status_err(s, url))?;
        let out = DynamicMessage::decode(m.output(), resp.into_inner().as_slice()).map_err(|e| AgentError::new("GRPC_DECODE", e.to_string()))?;
        Ok(input.with_body(serde_json::to_value(&out).map_err(|e| AgentError::new("GRPC_DECODE", e.to_string()))?))
    }
}

#[allow(dead_code)]
fn _assert_types(_: &MessageDescriptor) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    async fn health_server() -> String {
        let (mut reporter, svc) = tonic_health::server::health_reporter();
        reporter.set_service_status("demo.Echo", tonic_health::ServingStatus::Serving).await;
        let refl = tonic_reflection::server::Builder::configure().register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET).build_v1().unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { tonic::transport::Server::builder().add_service(svc).add_service(refl).serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(l)).await.unwrap(); });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn unary_call_with_reflection_and_with_descriptor_set() {
        let url = health_server().await;
        let e = || Envelope::new("e", json!(null));
        let r = GrpcCall.execute(&ctx(json!({"url": url, "method": "grpc.health.v1.Health/Check", "request": {"service": "demo.Echo"}})), e()).await.unwrap();
        assert_eq!(r.body, json!({"status": "SERVING"}));
        let missing = GrpcCall.execute(&ctx(json!({"url": url, "method": "grpc.health.v1.Health/Check", "request": {"service": "nope"}})), e()).await.unwrap_err();
        assert_eq!(missing.code, "GRPC_NOTFOUND", "{missing:?}");
        let b64 = base64::engine::general_purpose::STANDARD.encode(tonic_health::pb::FILE_DESCRIPTOR_SET);
        let r2 = GrpcCall.execute(&ctx(json!({"url": url, "method": "grpc.health.v1.Health/Check", "request": {"service": ""}, "descriptor_set": b64})), e()).await.unwrap();
        assert_eq!(r2.body["status"], "SERVING");
        let bad = GrpcCall.execute(&ctx(json!({"url": url, "method": "grpc.health.v1.Health/Watch", "request": {}})), e()).await.unwrap_err();
        assert!(bad.message.contains("streaming"), "{bad:?}");
    }

    #[tokio::test]
    async fn https_with_a_private_ca() {
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
        let (cert_pem, key_pem) = (cert.cert.pem(), cert.signing_key.serialize_pem());
        let (mut reporter, svc) = tonic_health::server::health_reporter();
        reporter.set_service_status("", tonic_health::ServingStatus::Serving).await;
        let refl = tonic_reflection::server::Builder::configure().register_encoded_file_descriptor_set(tonic_health::pb::FILE_DESCRIPTOR_SET).build_v1().unwrap();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let tls = tonic::transport::ServerTlsConfig::new().identity(tonic::transport::Identity::from_pem(&cert_pem, &key_pem));
        tokio::spawn(async move { tonic::transport::Server::builder().tls_config(tls).unwrap().add_service(svc).add_service(refl).serve_with_incoming(tokio_stream::wrappers::TcpListenerStream::new(l)).await.unwrap(); });
        let cfg = |extra: Value| { let mut c = json!({"url": format!("https://localhost:{port}"), "method": "grpc.health.v1.Health/Check", "request": {"service": ""}}); for (k, v) in extra.as_object().unwrap() { c[k] = v.clone(); } ctx(c) };
        let ok = GrpcCall.execute(&cfg(json!({"ca_cert": cert_pem})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(ok.body["status"], "SERVING");
        assert!(GrpcCall.execute(&cfg(json!({})), Envelope::new("e", json!(null))).await.is_err()); // an unknown CA is refused
    }

    #[tokio::test]
    async fn unreachable_server_is_retryable() {
        let e = GrpcCall.execute(&ctx(json!({"url": "http://127.0.0.1:1", "method": "a.B/C"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
    }
}

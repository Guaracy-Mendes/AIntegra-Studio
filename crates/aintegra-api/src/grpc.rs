//! gRPC form of the Camel bridge (`AINTEGRA_GRPC_ADDR`). One unary method, `aintegra.Bridge/Execute`:
//!
//! ```proto
//! service Bridge { rpc Execute(ExecuteRequest) returns (ExecuteResponse); }
//! message ExecuteRequest  { string agent_type = 1; string request_json = 2; }
//! message ExecuteResponse { string body_json = 1; string error_code = 2; string error_message = 3; }
//! ```
//! `request_json` is the same document as the HTTP bridge's body. Agent failures are returned in `error_code` /
//! `error_message` (not as a gRPC status) so callers can read the retry classification. Auth: `authorization: Bearer <token>`
//! metadata, with the same tokens as the HTTP API (editor role needed).
use crate::{identify, run_agent, AppState, Role};
use std::{convert::Infallible, future::Future, pin::Pin, sync::Arc, task::{Context, Poll}};
use tonic::{body::Body, codegen::http, server::{Grpc, NamedService, UnaryService}, Request, Response, Status};
use tonic_prost::ProstCodec;

#[derive(Clone, PartialEq, prost::Message)]
pub struct ExecuteRequest {
    #[prost(string, tag = "1")] pub agent_type: String,
    #[prost(string, tag = "2")] pub request_json: String,
}
#[derive(Clone, PartialEq, prost::Message)]
pub struct ExecuteResponse {
    #[prost(string, tag = "1")] pub body_json: String,
    #[prost(string, tag = "2")] pub error_code: String,
    #[prost(string, tag = "3")] pub error_message: String,
}

#[derive(Clone)]
pub struct BridgeService(AppState);
impl NamedService for BridgeService { const NAME: &'static str = "aintegra.Bridge"; }

struct ExecuteSvc(AppState);
impl UnaryService<ExecuteRequest> for ExecuteSvc {
    type Response = ExecuteResponse;
    type Future = Pin<Box<dyn Future<Output = Result<Response<ExecuteResponse>, Status>> + Send>>;
    fn call(&mut self, req: Request<ExecuteRequest>) -> Self::Future {
        let s = self.0.clone();
        Box::pin(async move {
            if s.api_token.is_some() || !s.tokens.is_empty() || s.jwt.is_some() {
                let given = req.metadata().get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
                match identify(&s, given).await.0 {
                    None => return Err(Status::unauthenticated("missing or invalid API token")),
                    Some(r) if r < Role::Editor => return Err(Status::permission_denied("this action needs the editor role")),
                    _ => {}
                }
            }
            let m = req.into_inner();
            let doc: serde_json::Value = serde_json::from_str(if m.request_json.is_empty() { "{}" } else { &m.request_json }).map_err(|e| Status::invalid_argument(format!("request_json: {e}")))?;
            Ok(Response::new(match run_agent(&s, &m.agent_type, &doc).await {
                Ok(v) => ExecuteResponse { body_json: v.to_string(), ..Default::default() },
                Err(e) => ExecuteResponse { error_code: e.1, error_message: e.2, ..Default::default() },
            }))
        })
    }
}

impl tower::Service<http::Request<Body>> for BridgeService {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Infallible>> + Send>>;
    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> { Poll::Ready(Ok(())) }
    fn call(&mut self, req: http::Request<Body>) -> Self::Future {
        let state = self.0.clone();
        Box::pin(async move {
            Ok(match req.uri().path() {
                "/aintegra.Bridge/Execute" => Grpc::new(ProstCodec::<ExecuteResponse, ExecuteRequest>::default()).unary(ExecuteSvc(state), req).await,
                _ => Status::unimplemented("unknown method").into_http(),
            })
        })
    }
}

/// Serves the bridge on `addr` until the task is dropped.
pub fn spawn(state: AppState, addr: std::net::SocketAddr) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let svc = Arc::new(BridgeService(state));
        let r = tonic::transport::Server::builder().add_service((*svc).clone()).serve(addr).await;
        if let Err(e) = r { tracing::error!("gRPC bridge stopped: {e}"); }
    })
}

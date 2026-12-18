//! HTTP API: workflows & versions, variables, deployments, executions (+ SSE), webhook ingress.
pub mod alerts;
pub mod connections;
pub mod grpc;
pub mod db;
pub mod jwt;
pub mod otel;
pub mod pg;
pub mod scheduler;

use aintegra_core::{Envelope, EventKind, ExecEvent};
use aintegra_engine::{Engine, ExecStatus, RunRequest, Workflow};
use axum::{
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, Method, StatusCode},
    response::{sse::{Event, KeepAlive, Sse}, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use chrono::Utc;
use db::*;
use sha2::Sha256;
use futures::Stream;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{collections::HashMap, convert::Infallible, sync::Arc};
use tokio::sync::broadcast::error::RecvError;

#[derive(Clone)]
pub struct AppState { pub engine: Engine, pub db: Arc<Db>, /// When set, `/v1/*` requires `Authorization: Bearer <token>` (or `?token=` for EventSource).
    pub api_token: Option<Arc<String>>,
    /// Extra tokens with roles: `AINTEGRA_TOKENS="name:role:token,…"`, role = admin | editor | viewer.
    pub tokens: Arc<Vec<(String, Role, String)>>,
    /// OIDC/JWT bearer validation (`AINTEGRA_JWT_SECRET` or `AINTEGRA_JWT_JWKS_URL`, optional issuer/audience).
    pub jwt: Option<Arc<jwt::Jwt>>,
    /// `AINTEGRA_MAX_RUNNING`: webhook calls get `429` while this many executions are in flight.
    pub max_running: Option<usize>,
    /// Tenant this state serves (`default` unless built with `for_tenant`). Non-default tenants never accept unauthenticated management calls.
    pub tenant: String,
    /// `Idempotency-Key` → answer of the first call (status, body; status 0 while it runs), kept for 24 hours.
    pub idem: Arc<std::sync::Mutex<HashMap<String, (std::time::Instant, u16, Value)>>> }

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role { Viewer, Editor, Admin }

fn parse_tokens(spec: &str) -> Vec<(String, Role, String)> {
    spec.split(',').filter_map(|e| {
        let mut p = e.trim().splitn(3, ':');
        let (n, r, t) = (p.next()?, p.next()?, p.next()?);
        let role = match r { "admin" => Role::Admin, "editor" => Role::Editor, "viewer" => Role::Viewer, _ => return None };
        (!t.is_empty()).then(|| (n.to_string(), role, t.to_string()))
    }).collect()
}

impl AppState {
    pub fn new() -> Self {
        let db = Arc::new(Db::default());
        let mut reg = aintegra_agents::default_registry();
        if let Ok(dir) = std::env::var("AINTEGRA_PLUGIN_DIR") {
            let (ok, bad) = aintegra_agents::preset::load_plugins(&mut reg, std::path::Path::new(&dir));
            if !ok.is_empty() { tracing::info!("loaded {} plugin agent(s): {}", ok.len(), ok.join(", ")); }
            for b in bad { tracing::warn!("plugin rejected: {b}"); }
        }
        reg.register(aintegra_catalog::ApiCatalogAgent(db.clone()));
        let engine = Engine::new(Arc::new(reg), Arc::new(aintegra_script::QuickJs::default()));
        engine.set_loader(Arc::new(DbLoader(db.clone())));
        Self { engine, db, api_token: std::env::var("AINTEGRA_API_TOKEN").ok().filter(|t| !t.is_empty()).map(Arc::new),
               tokens: Arc::new(std::env::var("AINTEGRA_TOKENS").map(|v| parse_tokens(&v)).unwrap_or_default()), jwt: jwt::Jwt::from_env(), max_running: std::env::var("AINTEGRA_MAX_RUNNING").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0), tenant: "default".into(), idem: Default::default() }
    }
    /// State for an additional tenant of a multi-tenant instance: its own engine, data and credentials
    /// (`AINTEGRA_API_TOKEN_<TENANT>` and `AINTEGRA_TOKENS_<TENANT>`, upper-cased, `-` as `_`).
    pub fn for_tenant(name: &str) -> Self {
        let key = name.to_ascii_uppercase().replace('-', "_");
        let mut s = Self::new();
        s.tenant = name.to_string();
        s.api_token = std::env::var(format!("AINTEGRA_API_TOKEN_{key}")).ok().filter(|t| !t.is_empty()).map(Arc::new);
        s.tokens = Arc::new(std::env::var(format!("AINTEGRA_TOKENS_{key}")).map(|v| parse_tokens(&v)).unwrap_or_default());
        s
    }
}
/// Resolves `flow.subflow` targets: by id or name; latest published version unless one is given, the draft when none is published.
struct DbLoader(Arc<Db>);
impl aintegra_engine::SubflowLoader for DbLoader {
    fn request(&self, workflow: &str, version: Option<u32>, env: &str, body: Value, headers: Map<String, Value>) -> Result<RunRequest, String> {
        let (id, doc, ver) = {
            let g = self.0.inner.read().unwrap();
            let r = g.workflows.get(workflow).or_else(|| g.workflows.values().find(|w| w.name == workflow)).ok_or_else(|| format!("workflow `{workflow}` not found"))?;
            match version {
                Some(n) => (r.id.clone(), r.versions.iter().find(|v| v.version == n).ok_or_else(|| format!("workflow `{workflow}` has no version {n}"))?.doc.clone(), n),
                None => match r.versions.last() { Some(v) => (r.id.clone(), v.doc.clone(), v.version), None => (r.id.clone(), r.draft.clone(), 0) },
            }
        };
        let mut wf: Workflow = serde_json::from_value(doc).map_err(|e| format!("workflow `{workflow}` is invalid: {e}"))?;
        if wf.id.is_empty() { wf.id = id.clone(); }
        if wf.name.is_empty() { wf.name = id.clone(); }
        let (vars, globals, mut secrets) = variables_in(&self.0, &id, env);
        connections::apply_workflow(&self.0, &mut wf, &mut secrets)?;
        let mut r = RunRequest::new(wf, body);
        r.version = ver; r.env = env.into(); r.headers = headers; r.vars = vars; r.globals = globals; r.secrets = secrets;
        Ok(r)
    }
}

impl Default for AppState { fn default() -> Self { Self::new() } }

pub struct ApiError(StatusCode, String, String);
impl ApiError {
    fn new(s: StatusCode, code: &str, m: impl Into<String>) -> Self { Self(s, code.into(), m.into()) }
    fn not_found(what: &str) -> Self { Self::new(StatusCode::NOT_FOUND, "NOT_FOUND", format!("{what} not found")) }
    fn bad(m: impl Into<String>) -> Self { Self::new(StatusCode::BAD_REQUEST, "BAD_REQUEST", m) }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response { (self.0, Json(json!({"error": {"code": self.1, "message": self.2}}))).into_response() }
}
type R<T = Json<Value>> = Result<T, ApiError>;

/// Routes requests to per-tenant routers: `/t/<tenant>/…` or the `X-Aintegra-Tenant` header select a tenant, anything else goes to `default`.
/// Credentials are per tenant, so choosing a tenant grants nothing by itself.
pub fn app_multi(default: Router, others: Vec<(String, Router)>) -> Router {
    use tower::ServiceExt;
    let others: Arc<HashMap<String, Router>> = Arc::new(others.into_iter().collect());
    Router::new().fallback_service(tower::service_fn(move |mut req: axum::extract::Request| {
        let (default, others) = (default.clone(), others.clone());
        async move {
            let path = req.uri().path().to_string();
            let (name, rest) = match path.strip_prefix("/t/") {
                Some(r) => { let (n, rest) = r.split_once('/').unwrap_or((r, "")); (Some(n.to_string()), Some(format!("/{rest}"))) }
                None => (req.headers().get("x-aintegra-tenant").and_then(|v| v.to_str().ok()).map(String::from), None),
            };
            if let Some(rest) = rest {
                let uri = match req.uri().query() { Some(q) => format!("{rest}?{q}"), None => rest };
                if let Ok(u) = uri.parse() { *req.uri_mut() = u; }
            }
            let router = match name.as_deref() { None | Some("") | Some("default") => default, Some(n) => match others.get(n) { Some(r) => r.clone(), None => return Ok::<_, Infallible>(ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "unknown tenant").into_response()) } };
            Ok(router.oneshot(req).await.unwrap_or_else(|e| match e {}))
        }
    }))
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { Json(json!({"status": "ok", "version": env!("CARGO_PKG_VERSION")})) }))
        .route("/metrics", get(metrics))
        .route("/v1/agents", get(agents))
        .route("/v1/agents/{type_id}/execute", post(execute_agent))
        .route("/v1/schemas/mock", post(|Json(sc): Json<Value>| async move { Json(json!({"mock": aintegra_catalog::mock_from_schema(&sc)})) }))
        .route("/v1/schemas/envelope", get(|| async { Json(serde_json::to_value(schemars::schema_for!(Envelope)).unwrap()) }))
        .route("/v1/workflows", get(list_workflows).post(create_workflow))
        .route("/v1/workflows/{id}", get(get_workflow).put(update_workflow).delete(delete_workflow))
        .route("/v1/workflows/{id}/validate", post(validate_workflow))
        .route("/v1/workflows/{id}/publish", post(publish_workflow))
        .route("/v1/workflows/{id}/versions", get(list_versions))
        .route("/v1/workflows/{id}/diff", get(diff_versions))
        .route("/v1/workflows/{id}/run", post(run_workflow))
        .route("/v1/workflows/{id}/deploy", post(deploy))
        .route("/v1/deployments", get(list_deployments))
        .route("/v1/deployments/{id}/bundle", get(deployment_bundle))
        .route("/v1/deployments/{id}/undeploy", post(undeploy))
        .route("/v1/workflows/{id}/versions/{version}/restore", post(restore_version))
        .route("/v1/scripts/test", post(test_script))
        .route("/v1/workflows/{id}/samples", get(task_samples))
        .route("/v1/expressions/preview", post(preview_expressions))
        .route("/v1/catalogs", get(list_catalogs).post(upload_catalog))
        .route("/v1/catalogs/{id}", get(get_catalog))
        .route("/v1/catalogs/{id}/diff", get(diff_catalog))
        .route("/v1/catalogs/{id}/operations/{op}/mock", get(mock_operation))
        .route("/v1/connections", get(connections::list).post(connections::create))
        .route("/v1/connections/{id}", get(connections::get_one).put(connections::update).delete(connections::delete))
        .route("/v1/connections/{id}/test", post(connections::test))
        .route("/v1/variables", get(list_vars).post(create_var))
        .route("/v1/variables/{id}", axum::routing::put(update_var).delete(delete_var))
        .route("/v1/variables/{id}/reveal", post(reveal_var))
        .route("/v1/gitops/export", get(gitops_export))
        .route("/v1/gitops/import", post(gitops_import))
        .route("/v1/variables-export", get(export_vars))
        .route("/v1/variables-import", post(import_vars))
        .route("/v1/audit", get(|State(s): State<AppState>| async move { Json(json!({"items": s.db.inner.read().unwrap().audit.iter().rev().take(200).collect::<Vec<_>>()})) }))
        .route("/v1/executions", get(list_execs))
        .route("/v1/executions/stream", get(exec_stream))
        .route("/v1/executions/ws", get(exec_list_ws))
        .route("/v1/executions/{id}/ws", get(exec_ws))
        .route("/v1/executions/{id}", get(get_exec))
        .route("/v1/executions/{id}/tasks", get(exec_tasks))
        .route("/v1/executions/{id}/events", get(exec_events))
        .route("/v1/executions/{id}/stream", get(exec_events_stream))
        .route("/v1/executions/{id}/cancel", post(cancel_exec))
        .route("/v1/executions/{id}/rerun", post(rerun_exec))
        .route("/v1/executions/{id}/resume", post(resume_exec))
        .route("/v1/executions/{id}", axum::routing::delete(erase_exec))
        .route("/hooks/{*path}", axum::routing::any(ingress))
        .layer(axum::middleware::from_fn_with_state(state.clone(), auth))
        .with_state(state)
}

// ---------- catalog of agents ----------
/// Runs one agent outside a workflow. This is the bridge the Camel runtime calls for every `aintegra:<type>` step:
/// the config is resolved against the supplied envelope and the workflow's variables (so `${secret.x}` works),
/// and secrets are masked in the returned envelope.
async fn execute_agent(State(s): State<AppState>, Path(type_id): Path<String>, Json(req): Json<Value>) -> R {
    run_agent(&s, &type_id, &req).await.map(Json)
}

/// Shared by the HTTP and gRPC bridges.
pub(crate) async fn run_agent(s: &AppState, type_id: &str, req: &Value) -> Result<Value, ApiError> {
    let type_id = type_id.to_string();
    use aintegra_core::expr::{ExprCtx, Interp, Report};
    let control = matches!(type_id.as_str(), "flow.decision" | "flow.loop" | "flow.split");
    if type_id.starts_with("trigger.") || matches!(type_id.as_str(), "flow.try" | "flow.parallel") { return Err(ApiError::bad(format!("`{type_id}` is control flow and cannot be executed on its own"))); }
    if type_id == "flow.subflow" { return bridge_subflow(s, req).await; }
    let agent = if control { None } else { Some(s.engine.registry.get(&type_id).ok_or_else(|| ApiError::not_found("agent type"))?) };
    let env_name = req["env"].as_str().unwrap_or("");
    let (vars, globals, mut secrets) = variables_for_env(s, req["workflow_id"].as_str().unwrap_or(""), env_name);
    let mut raw_cfg = req["config"].clone();
    { let g = s.db.inner.read().unwrap(); connections::apply(&g.connections, &mut raw_cfg, &mut secrets).map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "CONFIG_ERROR", e))?; }
    let mut env = aintegra_core::Envelope::new(req["execution_id"].as_str().unwrap_or("bridge"), req["body"].clone());
    if let Some(h) = req["headers"].as_object() { env.headers = h.clone(); }
    if let Some(p) = req["properties"].as_object() { env.properties = p.clone(); }
    // inside a loop the runtime sends the current item and index, so `${item}` and `${index}` work as in the engine
    let scope = if req["scope"].is_object() { req["scope"].clone() } else { json!({}) };
    let ctx = ExprCtx { vars: vars.clone(), globals, secrets: serde_json::to_value(&secrets).unwrap_or_default(), body: env.body.clone(), headers: Value::Object(env.headers.clone()), props: Value::Object(env.properties.clone()), scope: scope.clone(), ..Default::default() };
    // loop conditions are JavaScript evaluated per iteration, so they are never resolved up front
    let raw = match &agent { Some(a) => a.descriptor().raw_config_keys, None => vec!["while".to_string(), "until".to_string()] };
    // `{{ … }}` inline scripts, with the same scope as in the engine
    let (script, js_scope) = (s.engine.script.clone(), json!({"body": ctx.body, "headers": ctx.headers, "props": ctx.props, "vars": ctx.vars, "secrets": {}, "item": scope.get("item").cloned().unwrap_or(Value::Null), "env": {}}));
    let cb = move |code: &str| -> Result<Value, String> {
        let (script, js_scope, code) = (script.clone(), js_scope.clone(), code.to_string());
        tokio::task::block_in_place(move || tokio::runtime::Handle::current().block_on(async move { script.eval(&code, js_scope).await.map(|o| o.value).map_err(|e| e.0) }))
    };
    let (interp, mut rep) = (Interp::new(&ctx).with_script(&cb), Report::default());
    let resolve_only = type_id == "db.jdbc" && req["resolve_only"].as_bool().unwrap_or(false);
    let cfg = match &raw_cfg {
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| Ok((k.clone(), if raw.contains(k) { v.clone() } else { interp.resolve_value(v, &mut rep)? }))).collect::<Result<_, aintegra_core::expr::ExprError>>().map_err(|e| ApiError::bad(e.to_string()))?),
        _ => json!({}),
    };
    // The Camel runtime runs JDBC engines the server has no driver for (Oracle, SQL Server, …) itself; it only needs the resolved settings.
    if resolve_only { return Ok(json!({"config": cfg})); }
    if control { return bridge_control(s, &type_id, req, &cfg, &env, &vars).await; }
    let agent = agent.unwrap();
    let actx = aintegra_agent_sdk::AgentCtx { task_id: format!("bridge:{type_id}"), attempt: 1, config: cfg, vars, props: Value::Object(env.properties.clone()), scope,
        log: std::sync::Arc::new(aintegra_agent_sdk::NullSink), script: s.engine.script.clone(), tools: None };
    let mut masker = aintegra_core::mask::Masker::new();
    masker.extend(secrets.values().cloned());
    match agent.execute(&actx, env).await {
        Ok(out) => Ok(masker.mask_value(&out.as_value())),
        Err(e) => Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, &e.code, masker.mask_str(&e.message))),
    }
}

/// Control-flow decisions for the Camel runtime, with the same rules as the engine:
/// `flow.decision` → `{decision}`; loops with `op: "items"` → `{items}` (for-each), `op: "check"` → `{continue}` (while / until).
async fn bridge_control(s: &AppState, type_id: &str, req: &Value, cfg: &Value, env: &aintegra_core::Envelope, vars: &Value) -> Result<Value, ApiError> {
    let unprocessable = |code: &str, m: String| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, code, m);
    if type_id == "flow.decision" {
        let c = cfg.get("condition").or_else(|| cfg.get("expression")).cloned().unwrap_or(Value::Bool(false));
        return Ok(json!({"decision": aintegra_engine::truthy(&c)}));
    }
    let num = |v: Option<&Value>| v.and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let max = num(cfg.get("max_iterations")).unwrap_or(1000);
    match req["op"].as_str().unwrap_or("items") {
        "items" => {
            let items = match cfg.get("items").or_else(|| cfg.get("collection")) {
                Some(Value::Array(a)) => a.clone(),
                Some(Value::Null) | None => match &env.body { Value::Array(a) => a.clone(), _ => return Err(unprocessable("CONFIG_ERROR", "loop `items` must resolve to an array".into())) },
                Some(_) => return Err(unprocessable("CONFIG_ERROR", "loop `items` must resolve to an array".into())),
            };
            if items.len() as u64 > max { return Err(unprocessable("LOOP_LIMIT", format!("{} items exceed max_iterations {max}", items.len()))); }
            Ok(json!({"items": items}))
        }
        "check" => {
            let (cond, until) = match (cfg.get("while"), cfg.get("until")) {
                (Some(c), _) => (c.clone(), false), (None, Some(c)) => (c.clone(), true),
                _ => return Err(unprocessable("CONFIG_ERROR", "the loop has no `while` or `until` condition".into())),
            };
            let index = num(req.get("index")).unwrap_or(0);
            let hit = match &cond {
                Value::Bool(b) => *b,
                Value::String(code) => {
                    let code = code.trim().trim_start_matches("{{").trim_end_matches("}}").to_string();
                    let scope = json!({"body": env.body, "index": index, "item": env.body, "headers": env.headers, "props": env.properties, "vars": vars, "secrets": {}, "env": {}});
                    let out = s.engine.script.eval(&code, scope).await.map_err(|e| unprocessable("SCRIPT_ERROR", format!("loop condition: {}", e.0)))?;
                    aintegra_engine::truthy(&out.value)
                }
                _ => return Err(unprocessable("CONFIG_ERROR", "loop condition must be a JavaScript expression".into())),
            };
            let go_on = if until { !hit } else { hit };
            if go_on && index >= max { return Err(unprocessable("LOOP_LIMIT", format!("condition still true after max_iterations {max}"))); }
            Ok(json!({"continue": go_on}))
        }
        other => Err(ApiError::bad(format!("unknown loop operation `{other}`"))),
    }
}

/// `flow.subflow` reached through the Camel bridge: runs as a one-step execution on this server, so the child shows up like any other.
async fn bridge_subflow(s: &AppState, req: &Value) -> Result<Value, ApiError> {
    let wf_id = req["workflow_id"].as_str().unwrap_or("bridge");
    let doc = json!({"id": wf_id, "name": format!("{wf_id} (bridge call)"), "mode": "sync",
        "nodes": [{"id": "t", "type": "trigger.manual"}, {"id": "call", "type": "flow.subflow", "config": req["config"]}], "edges": [["t", "call"]]});
    let r = request(s, wf_id, &doc, 0, req["env"].as_str().unwrap_or("dev"), "bridge", req["body"].clone(), req["headers"].as_object().cloned().unwrap_or_default(), false)?;
    let o = s.engine.run(r).await;
    match o.error { None => Ok(json!({"body": o.output})), Some(e) => Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, &e.code, e.message)) }
}

async fn agents(State(s): State<AppState>) -> Json<Value> {
    let mut items = serde_json::to_value(s.engine.registry.descriptors()).unwrap();
    // control-flow nodes are executed by the engine itself
    let ctl = [("flow.decision", "Decision", "Branch on a condition (edge labels true/false)"), ("flow.loop", "Loop", "For-each over `items` (or the body array), or `while` / `until` a JavaScript condition on `body`; max_iterations guard"),
               ("flow.try", "Try / Catch", "Lanes: try, catch, finally"), ("flow.parallel", "Parallel", "Run branches concurrently"),
               ("flow.split", "Split / aggregate", "Children run per item, 8 at a time by default (concurrency); results combined by `aggregate`: collect, merge, concat, count, first, last"),
               ("flow.subflow", "Call workflow", "Run another workflow (workflow: id or name, version, wait: true|false, body) and use its result")];
    for (id, label, d) in ctl {
        items.as_array_mut().unwrap().push(json!({"type_id": id, "label": label, "category": "Flow control", "backend": "rust", "description": d, "config_schema": {"type":"object"}, "raw_config_keys": [], "implemented": true}));
    }
    Json(json!({"items": items}))
}

// ---------- workflows ----------
fn rec_summary(r: &WorkflowRec) -> Value {
    json!({"id": r.id, "name": r.name, "description": r.description, "updated_at": r.updated_at, "latest_version": r.versions.last().map(|v| v.version),
           "mode": r.draft.get("mode").cloned().unwrap_or(json!("sync")), "nodes": r.draft.get("nodes").and_then(|n| n.as_array()).map(|a| a.len()).unwrap_or(0)})
}

async fn list_workflows(State(s): State<AppState>) -> Json<Value> {
    let g = s.db.inner.read().unwrap();
    Json(json!({"items": g.order.iter().filter_map(|i| g.workflows.get(i)).map(rec_summary).collect::<Vec<_>>()}))
}

fn parse_wf(doc: &Value) -> Result<Workflow, ApiError> { serde_json::from_value(doc.clone()).map_err(|e| ApiError::bad(format!("invalid workflow document: {e}"))) }

async fn create_workflow(State(s): State<AppState>, Json(mut doc): Json<Value>) -> R<(StatusCode, Json<Value>)> {
    let name = doc.get("name").and_then(|v| v.as_str()).filter(|n| !n.trim().is_empty()).ok_or_else(|| ApiError::bad("`name` is required"))?.to_string();
    let id = doc.get("id").and_then(|v| v.as_str()).map(String::from).unwrap_or_else(|| aintegra_core::new_id("wf"));
    doc["id"] = json!(id);
    if doc.get("nodes").is_none() { doc["nodes"] = json!([]); }
    parse_wf(&doc)?;
    let mut g = s.db.inner.write().unwrap();
    if g.workflows.contains_key(&id) { return Err(ApiError::new(StatusCode::CONFLICT, "CONFLICT", "workflow id already exists")); }
    let desc = doc.get("description").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let rec = WorkflowRec { id: id.clone(), name, description: desc, draft: doc, updated_at: Utc::now(), versions: vec![] };
    let out = json!({"summary": rec_summary(&rec), "draft": rec.draft});
    if let Some(m) = &g.meta { m.workflow(&rec); }
    g.order.push(id.clone());
    g.workflows.insert(id, rec);
    Ok((StatusCode::CREATED, Json(out)))
}

/// Strong validator of a workflow draft (BE-93): changes whenever the name or the draft changes.
fn etag(r: &WorkflowRec) -> String { format!("\"{}\"", content_hash(&json!({"name": r.name, "description": r.description, "draft": r.draft}))) }

fn with_etag(mut resp: Response, tag: &str) -> Response {
    if let Ok(v) = tag.parse() { resp.headers_mut().insert(axum::http::header::ETAG, v); }
    resp
}

/// `If-None-Match` with the current ETag answers 304 without a body.
async fn get_workflow(State(s): State<AppState>, Path(id): Path<String>, headers: HeaderMap) -> R<Response> {
    let g = s.db.inner.read().unwrap();
    let r = g.workflows.get(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    let tag = etag(r);
    if headers.get(axum::http::header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).map(|v| v.split(',').any(|t| t.trim() == tag)).unwrap_or(false) {
        return Ok(with_etag(StatusCode::NOT_MODIFIED.into_response(), &tag));
    }
    let body = json!({"summary": rec_summary(r), "draft": r.draft, "etag": tag, "versions": r.versions.iter().map(|v| json!({"version": v.version, "hash": v.hash, "published_at": v.published_at, "note": v.note})).collect::<Vec<_>>()});
    Ok(with_etag(Json(body).into_response(), &tag))
}

/// `If-Match` makes the save conditional: when someone else saved in between, the answer is 412 and nothing changes.
async fn update_workflow(State(s): State<AppState>, Path(id): Path<String>, headers: HeaderMap, Json(mut doc): Json<Value>) -> R<Response> {
    doc["id"] = json!(id);
    parse_wf(&doc)?;
    let mut g = s.db.inner.write().unwrap();
    let r = g.workflows.get_mut(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    if let Some(want) = headers.get(axum::http::header::IF_MATCH).and_then(|v| v.to_str().ok()) {
        let cur = etag(r);
        if want.trim() != "*" && !want.split(',').any(|t| t.trim() == cur) {
            return Err(ApiError::new(StatusCode::PRECONDITION_FAILED, "STALE_WRITE", "the workflow was changed by someone else since you opened it; reload it to see their changes"));
        }
    }
    if let Some(n) = doc.get("name").and_then(|v| v.as_str()) { r.name = n.to_string(); }
    r.draft = doc;
    r.updated_at = Utc::now();
    let (mut out, rec, tag) = (rec_summary(r), r.clone(), etag(r));
    out["etag"] = json!(tag);
    if let Some(m) = &g.meta { m.workflow(&rec); }
    Ok(with_etag(Json(out).into_response(), &tag))
}

async fn delete_workflow(State(s): State<AppState>, Path(id): Path<String>) -> R<StatusCode> {
    let mut g = s.db.inner.write().unwrap();
    g.workflows.remove(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    if let Some(m) = &g.meta { m.workflow_deleted(&id); }
    g.order.retain(|x| x != &id);
    g.deployments.retain(|d| d.workflow_id != id);
    Ok(StatusCode::NO_CONTENT)
}

/// Workflow validation with each task's connection applied first, so settings a connection provides
/// (a database `url`, a broker list…) count as set. Unknown connections are reported by `connections::issues`.
fn validate_wf(reg: &aintegra_agent_sdk::Registry, conns: &[db::Connection], wf: &Workflow) -> Vec<aintegra_engine::Issue> {
    let mut w = wf.clone();
    let mut sink = std::collections::HashMap::new();
    for n in w.nodes.iter_mut() { let _ = connections::apply(conns, &mut n.config, &mut sink); }
    w.validate(reg)
}

/// Validates the saved draft, or the document in the body (live validation in the designer, nothing is saved).
async fn validate_workflow(State(s): State<AppState>, Path(id): Path<String>, body: Option<Json<Value>>) -> R {
    let saved = s.db.inner.read().unwrap().workflows.get(&id).ok_or_else(|| ApiError::not_found("workflow"))?.draft.clone();
    let doc = match body { Some(Json(d)) if d.get("nodes").is_some() => d, _ => saved };
    let wf = parse_wf(&doc)?;
    let conns = s.db.inner.read().unwrap().connections.clone();
    let mut issues: Vec<Value> = validate_wf(&s.engine.registry, &conns, &wf).iter().map(|i| serde_json::to_value(i).unwrap_or_default()).collect();
    issues.extend(unresolved_refs(&s, &id, &wf));
    issues.extend(connections::issues(&s.db, &doc));
    Ok(Json(json!({"valid": !issues.iter().any(|i| i["level"] == "error"), "issues": issues})))
}

/// Warnings for `${var.x}`, `${global.x}`, `${secret.x}` naming no variable and `${task.x…}` naming no task.
fn unresolved_refs(s: &AppState, id: &str, wf: &Workflow) -> Vec<Value> {
    let (vars, globals, secrets) = variables_for(s, id);
    let env_names: std::collections::HashSet<String> = s.db.inner.read().unwrap().variables.iter().filter(|v| v.scope.starts_with("env:")).map(|v| v.name.clone()).collect();
    let mut out = vec![];
    fn strings<'a>(v: &'a Value, acc: &mut Vec<&'a str>) {
        match v { Value::String(x) => acc.push(x), Value::Array(a) => a.iter().for_each(|x| strings(x, acc)), Value::Object(o) => o.values().for_each(|x| strings(x, acc)), _ => {} }
    }
    for n in &wf.nodes {
        let mut texts = vec![];
        strings(&n.config, &mut texts);
        for t in texts {
            let mut rest = t;
            while let Some(i) = rest.find("${") {
                let after = &rest[i + 2..];
                let Some(j) = after.find('}') else { break };
                let inner = &after[..j];
                rest = &after[j + 1..];
                // a coalescing chain (`a | b | 'x'`) is fine when any part resolves or a literal default ends it
                let parts: Vec<&str> = inner.split('|').map(str::trim).collect();
                if parts.iter().any(|p| p.starts_with('\'') || p.starts_with('"') || p.parse::<f64>().is_ok()) { continue; }
                let missing: Vec<&str> = parts.iter().copied().filter(|p| {
                    let (ns, path) = p.split_once('.').unwrap_or((p, ""));
                    let name = path.split(['.', '[']).next().unwrap_or("");
                    match ns {
                        "var" | "vars" | "local" => vars.get(name).is_none() && globals.get(name).is_none() && !env_names.contains(name),
                        "global" => globals.get(name).is_none() && !env_names.contains(name),
                        "secret" | "secrets" => !secrets.contains_key(name) && !env_names.contains(name),
                        "task" | "tasks" => wf.node(name).is_none(),
                        _ => false,
                    }
                }).collect();
                if !missing.is_empty() && missing.len() == parts.len() {
                    out.push(json!({"level": "warning", "node": n.id, "message": format!("`${{{inner}}}` does not match any variable or task")}));
                }
            }
        }
    }
    out
}

#[derive(Deserialize, Default)]
struct PublishReq { #[serde(default)] note: String }

async fn publish_workflow(State(s): State<AppState>, Path(id): Path<String>, body: Option<Json<PublishReq>>) -> R<(StatusCode, Json<Value>)> {
    let note = body.map(|b| b.0.note).unwrap_or_default();
    let mut g = s.db.inner.write().unwrap();
    let r = g.workflows.get_mut(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    let draft = r.draft.clone();
    let issues = validate_wf(&s.engine.registry, &g.connections, &parse_wf(&draft)?);
    let r = g.workflows.get_mut(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    if issues.iter().any(|i| i.level == "error") {
        return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_FAILED", format!("{}", serde_json::to_string(&issues).unwrap_or_default())));
    }
    let hash = content_hash(&r.draft);
    if let Some(last) = r.versions.last() {
        if last.hash == hash { return Ok((StatusCode::OK, Json(json!({"version": last.version, "hash": last.hash, "unchanged": true})))); }
    }
    let version = r.versions.last().map(|v| v.version + 1).unwrap_or(1);
    r.versions.push(Version { version, hash: hash.clone(), published_at: Utc::now(), note, doc: r.draft.clone() });
    let rec = r.clone();
    if let Some(m) = &g.meta { m.workflow(&rec); }
    g.audit("workflow.publish", &format!("{id}@v{version}"));
    Ok((StatusCode::CREATED, Json(json!({"version": version, "hash": hash, "unchanged": false}))))
}

async fn list_versions(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let g = s.db.inner.read().unwrap();
    let r = g.workflows.get(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    Ok(Json(json!({"items": r.versions.iter().map(|v| json!({"version": v.version, "hash": v.hash, "published_at": v.published_at, "note": v.note, "doc": v.doc})).collect::<Vec<_>>()})))
}

#[derive(Deserialize)]
struct DiffQ { from: u32, to: u32 }
async fn diff_versions(State(s): State<AppState>, Path(id): Path<String>, Query(q): Query<DiffQ>) -> R {
    let g = s.db.inner.read().unwrap();
    let r = g.workflows.get(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    // version 0 is the current draft
    let doc = |n: u32| if n == 0 { Ok(r.draft.clone()) } else { r.versions.iter().find(|v| v.version == n).map(|v| v.doc.clone()).ok_or_else(|| ApiError::not_found(&format!("version {n}"))) };
    Ok(Json(diff(&doc(q.from)?, &doc(q.to)?)))
}

// ---------- variables ----------
fn mask_var(v: &Variable) -> Value {
    let mut o = serde_json::to_value(v).unwrap();
    if v.secure { o["value"] = json!(aintegra_core::mask::MASK); }
    o
}
async fn list_vars(State(s): State<AppState>) -> Json<Value> { Json(json!({"items": s.db.inner.read().unwrap().variables.iter().map(mask_var).collect::<Vec<_>>()})) }
async fn create_var(State(s): State<AppState>, Json(mut v): Json<Variable>) -> R<(StatusCode, Json<Value>)> {
    if v.name.trim().is_empty() { return Err(ApiError::bad("`name` is required")); }
    let mut g = s.db.inner.write().unwrap();
    if g.variables.iter().any(|x| x.name == v.name && x.scope == v.scope) { return Err(ApiError::new(StatusCode::CONFLICT, "CONFLICT", "a variable with this name already exists in this scope")); }
    v.id = aintegra_core::new_id("var"); v.updated_at = Some(Utc::now());
    let out = mask_var(&v);
    if let Some(m) = &g.meta { m.variable(&v); }
    g.audit("variable.create", &v.name);
    g.variables.push(v);
    Ok((StatusCode::CREATED, Json(out)))
}
async fn update_var(State(s): State<AppState>, Path(id): Path<String>, Json(p): Json<Value>) -> R {
    let mut g = s.db.inner.write().unwrap();
    let v = g.variables.iter_mut().find(|v| v.id == id).ok_or_else(|| ApiError::not_found("variable"))?;
    if let Some(x) = p.get("value") { if x != &json!(aintegra_core::mask::MASK) { v.value = x.clone(); } }
    if let Some(x) = p.get("description").and_then(|x| x.as_str()) { v.description = x.into(); }
    if let Some(x) = p.get("secure").and_then(|x| x.as_bool()) { v.secure = x; }
    v.updated_at = Some(Utc::now());
    let out = mask_var(v); let name = v.name.clone(); let vv = v.clone();
    if let Some(m) = &g.meta { m.variable(&vv); }
    g.audit("variable.update", &name);
    Ok(Json(out))
}
async fn delete_var(State(s): State<AppState>, Path(id): Path<String>) -> R<StatusCode> {
    let mut g = s.db.inner.write().unwrap();
    let n = g.variables.len(); g.variables.retain(|v| v.id != id);
    if g.variables.len() == n { return Err(ApiError::not_found("variable")); }
    if let Some(m) = &g.meta { m.variable_deleted(&id); }
    g.audit("variable.delete", &id);
    Ok(StatusCode::NO_CONTENT)
}
/// Secure values never leave through export: they are listed without a value and must be re-entered after import.
/// Source-control friendly snapshot: every workflow draft plus non-secure variables (secure values never leave the server).
async fn gitops_export(State(s): State<AppState>) -> Json<Value> {
    let wfs: Vec<Value> = { let g = s.db.inner.read().unwrap(); g.order.iter().filter_map(|id| g.workflows.get(id)).map(|r| r.draft.clone()).collect() };
    let conns = connections::export(&s.db);
    let vars = export_vars(State(s)).await.0;
    Json(json!({"format": 1, "workflows": wfs, "variables": vars["variables"], "connections": conns}))
}
/// Applies a snapshot: workflows are created, or their draft replaced when the id exists (published versions are untouched).
async fn gitops_import(State(s): State<AppState>, Json(doc): Json<Value>) -> R {
    let list = doc["workflows"].as_array().cloned().unwrap_or_default();
    for w in &list { parse_wf(w)?; if w["id"].as_str().unwrap_or("").is_empty() || w["name"].as_str().unwrap_or("").is_empty() { return Err(ApiError::bad("every workflow needs `id` and `name`")); } }
    let (mut created, mut updated) = (0, 0);
    {
        let mut g = s.db.inner.write().unwrap();
        for w in list {
            let id = w["id"].as_str().unwrap().to_string();
            if let Some(r) = g.workflows.get_mut(&id) {
                r.name = w["name"].as_str().unwrap().into(); r.description = w["description"].as_str().unwrap_or("").into(); r.draft = w; r.updated_at = Utc::now();
                let rr = r.clone(); if let Some(m) = &g.meta { m.workflow(&rr); } updated += 1;
            } else {
                let rec = WorkflowRec { id: id.clone(), name: w["name"].as_str().unwrap().into(), description: w["description"].as_str().unwrap_or("").into(), draft: w, updated_at: Utc::now(), versions: vec![] };
                if let Some(m) = &g.meta { m.workflow(&rec); }
                g.order.push(id.clone()); g.workflows.insert(id, rec); created += 1;
            }
        }
        g.audit("gitops.import", &format!("{created} created, {updated} updated"));
    }
    let conns = doc["connections"].as_array().map(|l| connections::import(&s.db, l)).unwrap_or(Value::Null);
    let vars = if doc["variables"].is_array() { import_vars(State(s), Json(json!({"variables": doc["variables"]}))).await?.0 } else { json!(null) };
    Ok(Json(json!({"workflows": {"created": created, "updated": updated}, "variables": vars, "connections": conns})))
}
async fn export_vars(State(s): State<AppState>) -> Json<Value> {
    let g = s.db.inner.read().unwrap();
    Json(json!({"variables": g.variables.iter().map(|v| json!({"name": v.name, "scope": v.scope, "secure": v.secure, "description": v.description, "value": if v.secure { Value::Null } else { v.value.clone() }})).collect::<Vec<_>>()}))
}
/// Upserts by name and scope. Secure entries without a value are skipped (reported), never created empty.
async fn import_vars(State(s): State<AppState>, Json(doc): Json<Value>) -> R {
    let list = doc["variables"].as_array().ok_or_else(|| ApiError::bad("expected {\"variables\": [...]}"))?;
    let (mut created, mut updated, mut skipped) = (0, 0, vec![]);
    let mut g = s.db.inner.write().unwrap();
    for e in list {
        let (Some(name), scope) = (e["name"].as_str().filter(|n| !n.trim().is_empty()), e["scope"].as_str().unwrap_or("global")) else { skipped.push(json!({"entry": e, "reason": "missing name"})); continue };
        let secure = e["secure"].as_bool().unwrap_or(false);
        if secure && e["value"].is_null() { if !g.variables.iter().any(|v| v.name == name && v.scope == scope) { skipped.push(json!({"name": name, "reason": "secure value must be entered by hand"})); } continue; }
        let now = Utc::now();
        if let Some(v) = g.variables.iter_mut().find(|v| v.name == name && v.scope == scope) {
            v.value = e["value"].clone(); v.secure = secure; if let Some(d) = e["description"].as_str() { v.description = d.into(); } v.updated_at = Some(now);
            let vv = v.clone(); if let Some(m) = &g.meta { m.variable(&vv); } updated += 1;
        } else {
            let v = Variable { id: aintegra_core::new_id("var"), name: name.into(), scope: scope.into(), secure, description: e["description"].as_str().unwrap_or("").into(), value: e["value"].clone(), updated_at: Some(now) };
            if let Some(m) = &g.meta { m.variable(&v); }
            g.variables.push(v); created += 1;
        }
    }
    g.audit("variable.import", &format!("{created} created, {updated} updated"));
    Ok(Json(json!({"created": created, "updated": updated, "skipped": skipped})))
}
async fn reveal_var(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let mut g = s.db.inner.write().unwrap();
    let v = g.variables.iter().find(|v| v.id == id).cloned().ok_or_else(|| ApiError::not_found("variable"))?;
    g.audit("variable.reveal", &v.name);
    Ok(Json(json!({"id": v.id, "name": v.name, "value": v.value})))
}

/// (vars, globals, secrets) visible to a workflow.
pub(crate) fn variables_for(s: &AppState, wf_id: &str) -> (Value, Value, HashMap<String, String>) { variables_for_env(s, wf_id, "") }

/// Same, plus the variables scoped to the environment (`env:prod`). Precedence, lowest first: global, environment, workflow-local.
pub(crate) fn variables_for_env(s: &AppState, wf_id: &str, env: &str) -> (Value, Value, HashMap<String, String>) { variables_in(&s.db, wf_id, env) }

pub(crate) fn variables_in(db: &Db, wf_id: &str, env: &str) -> (Value, Value, HashMap<String, String>) {
    let g = db.inner.read().unwrap();
    let (mut vars, mut globals, mut secrets) = (Map::new(), Map::new(), HashMap::new());
    let env_scope = format!("env:{env}");
    let layers: [&dyn Fn(&Variable) -> bool; 3] = [&|v| v.scope == "global", &|v| !env.is_empty() && v.scope == env_scope, &|v| !wf_id.is_empty() && v.scope == wf_id];
    for (layer, keep) in layers.iter().enumerate() {
        for v in g.variables.iter().filter(|v| keep(v)) {
            // a later layer replaces the name wherever an earlier one put it
            globals.remove(&v.name); vars.remove(&v.name); secrets.remove(&v.name);
            if v.secure { secrets.insert(v.name.clone(), v.value.as_str().map(String::from).unwrap_or_else(|| v.value.to_string())); }
            else if layer == 2 { vars.insert(v.name.clone(), v.value.clone()); }
            else { globals.insert(v.name.clone(), v.value.clone()); }
        }
    }
    (Value::Object(vars), Value::Object(globals), secrets)
}

// ---------- run / deploy ----------
#[derive(Deserialize, Default)]
struct RunReq {
    #[serde(default)] body: Value,
    #[serde(default)] mocks: bool,
    /// `draft` (default) or a published version number.
    #[serde(default)] version: Option<u32>,
    #[serde(default)] headers: Map<String, Value>,
    #[serde(default)] wait: Option<bool>,
    /// Environment whose variables apply (`dev` by default).
    #[serde(default)] env: Option<String>,
}

fn load_doc(s: &AppState, id: &str, version: Option<u32>) -> Result<(Value, u32), ApiError> {
    let g = s.db.inner.read().unwrap();
    let r = g.workflows.get(id).ok_or_else(|| ApiError::not_found("workflow"))?;
    match version {
        None => Ok((r.draft.clone(), 0)),
        Some(n) => r.versions.iter().find(|v| v.version == n).map(|v| (v.doc.clone(), n)).ok_or_else(|| ApiError::not_found(&format!("version {n}"))),
    }
}

pub(crate) fn request(s: &AppState, id: &str, doc: &Value, version: u32, env: &str, trigger: &str, body: Value, headers: Map<String, Value>, mocks: bool) -> Result<RunRequest, ApiError> {
    let mut wf = parse_wf(doc)?;
    if wf.name.is_empty() { wf.name = id.into(); }
    let (vars, globals, mut secrets) = variables_for_env(s, id, env);
    connections::apply_workflow(&s.db, &mut wf, &mut secrets).map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "CONNECTION_NOT_FOUND", e))?;
    let mut r = RunRequest::new(wf, body);
    r.version = version; r.env = env.into(); r.trigger = trigger.into(); r.headers = headers; r.use_mocks = mocks;
    r.vars = vars; r.globals = globals; r.secrets = secrets;
    Ok(r)
}

async fn run_workflow(State(s): State<AppState>, Path(id): Path<String>, headers: HeaderMap, body: Option<Json<RunReq>>) -> R<(StatusCode, Json<Value>)> {
    let key = idem_key(&headers, &format!("run:{id}"));
    if let Some(k) = &key { if let Some((st, v)) = idem_begin(&s, k) { return Ok((st, Json(v))); } }
    let r = run_workflow_inner(&s, &id, body.map(|b| b.0).unwrap_or_default()).await;
    if let Some(k) = &key { match &r { Ok((st, Json(v))) => idem_finish(&s, k, *st, v.clone()), Err(_) => { s.idem.lock().unwrap().remove(k); } } }
    r
}

/// `Idempotency-Key` header, scoped to the endpoint.
fn idem_key(headers: &HeaderMap, scope: &str) -> Option<String> {
    headers.get("idempotency-key").and_then(|v| v.to_str().ok()).map(str::trim).filter(|k| !k.is_empty() && k.len() <= 200).map(|k| format!("{scope}:{k}"))
}

/// First call with a key: reserves it and returns None. Repeats: the stored answer, or 409 while the first call still runs.
fn idem_begin(s: &AppState, key: &str) -> Option<(StatusCode, Value)> {
    let mut m = s.idem.lock().unwrap();
    let day = std::time::Duration::from_secs(86_400);
    m.retain(|_, (t, _, _)| t.elapsed() < day);
    match m.get(key) {
        Some((_, 0, _)) => Some((StatusCode::CONFLICT, json!({"error": {"code": "IN_PROGRESS", "message": "a request with this Idempotency-Key is still being processed"}}))),
        Some((_, st, v)) => Some((StatusCode::from_u16(*st).unwrap_or(StatusCode::OK), v.clone())),
        None => { m.insert(key.to_string(), (std::time::Instant::now(), 0, Value::Null)); None }
    }
}
fn idem_finish(s: &AppState, key: &str, st: StatusCode, v: Value) { s.idem.lock().unwrap().insert(key.to_string(), (std::time::Instant::now(), st.as_u16(), v)); }

async fn run_workflow_inner(s: &AppState, id: &str, q: RunReq) -> R<(StatusCode, Json<Value>)> {
    let (s, id) = (s.clone(), id.to_string());
    let (doc, ver) = load_doc(&s, &id, q.version)?;
    let wf = parse_wf(&doc)?;
    let conns = s.db.inner.read().unwrap().connections.clone();
    let issues = validate_wf(&s.engine.registry, &conns, &wf);
    if issues.iter().any(|i| i.level == "error") { return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_FAILED", serde_json::to_string(&issues).unwrap_or_default())); }
    if q.mocks && is_prod(q.env.as_deref().unwrap_or("")) { return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "MOCKS_IN_PROD", "mock data cannot be used in a production environment")); }
    let wait = q.wait.unwrap_or(wf.mode == aintegra_engine::Mode::Sync);
    let req = request(&s, &id, &doc, ver, q.env.as_deref().filter(|e| !e.is_empty()).unwrap_or("dev"), "manual", q.body, q.headers, q.mocks)?;
    let started = s.engine.start(req);
    if !wait { return Ok((StatusCode::ACCEPTED, Json(json!({"execution_id": started.execution_id, "status": "running"})))); }
    let o = started.handle.await.map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "ENGINE", e.to_string()))?;
    Ok((StatusCode::OK, Json(json!({"execution_id": o.execution_id, "status": o.status, "output": o.output, "error": o.error}))))
}

#[derive(Deserialize)]
struct DeployReq { version: u32, #[serde(default = "dev")] env: String }
fn dev() -> String { "dev".into() }

async fn deploy(State(s): State<AppState>, Path(id): Path<String>, Json(q): Json<DeployReq>) -> R<(StatusCode, Json<Value>)> {
    let (doc, _) = load_doc(&s, &id, Some(q.version))?;
    let wf = parse_wf(&doc)?;
    let conns = s.db.inner.read().unwrap().connections.clone();
    let issues = validate_wf(&s.engine.registry, &conns, &wf);
    if issues.iter().any(|i| i.level == "error") { return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_FAILED", serde_json::to_string(&issues).unwrap_or_default())); }
    let missing = connections::issues(&s.db, &doc);
    if !missing.is_empty() { return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_FAILED", serde_json::to_string(&missing).unwrap_or_default())); }
    if is_prod(&q.env) {
        let mocked: Vec<&str> = wf.nodes.iter().filter(|n| n.mock.as_ref().map(|m| m.enabled).unwrap_or(false)).map(|n| n.id.as_str()).collect();
        if !mocked.is_empty() { return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "MOCKS_IN_PROD", format!("turn off mock data before deploying to {}: {}", q.env, mocked.join(", ")))); }
    }
    let hash = aintegra_camel::export_bundle(&wf, q.version, &q.env).hash;
    let mut g = s.db.inner.write().unwrap();
    // one active deployment per workflow and environment
    for d in g.deployments.iter_mut().filter(|d| d.workflow_id == id && d.env == q.env) { d.status = "superseded".into(); }
    let d = Deployment { id: aintegra_core::new_id("dep"), workflow_id: id.clone(), version: q.version, env: q.env.clone(), status: "active".into(), deployed_at: Utc::now(), route_bundle_hash: hash };
    let out = serde_json::to_value(&d).unwrap();
    g.audit("workflow.deploy", &format!("{id}@v{} → {}", q.version, q.env));
    g.deployments.push(d);
    let mut rows: Vec<Deployment> = g.deployments.iter().filter(|x| x.workflow_id == id && x.env == q.env && x.status != "active").cloned().collect();
    rows.extend(g.deployments.iter().filter(|x| x.workflow_id == id && x.env == q.env && x.status == "active").cloned());
    if let Some(m) = &g.meta { m.deployments(&rows); }
    Ok((StatusCode::CREATED, Json(out)))
}
fn is_prod(env: &str) -> bool { matches!(env.to_ascii_lowercase().as_str(), "prod" | "production" | "prd") }

/// Stops a deployment: its webhook route and triggers go away. Deploying an older version is the rollback.
async fn undeploy(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let mut g = s.db.inner.write().unwrap();
    let d = g.deployments.iter_mut().find(|d| d.id == id).ok_or_else(|| ApiError::not_found("deployment"))?;
    if d.status != "active" { return Err(ApiError::new(StatusCode::CONFLICT, "CONFLICT", format!("deployment is {}, not active", d.status))); }
    d.status = "undeployed".into();
    let (out, row, wf, ver, env) = (serde_json::to_value(&*d).unwrap(), d.clone(), d.workflow_id.clone(), d.version, d.env.clone());
    g.audit("workflow.undeploy", &format!("{wf}@v{ver} ← {env}"));
    if let Some(m) = &g.meta { m.deployments(&[row]); }
    Ok(Json(out))
}

/// Replaces the draft with a published version (the versions themselves stay immutable).
async fn restore_version(State(s): State<AppState>, Path((id, version)): Path<(String, u32)>) -> R {
    let mut g = s.db.inner.write().unwrap();
    let r = g.workflows.get_mut(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    let mut doc = r.versions.iter().find(|v| v.version == version).ok_or_else(|| ApiError::not_found(&format!("version {version}")))?.doc.clone();
    doc["id"] = json!(id);
    if let Some(n) = doc.get("name").and_then(|v| v.as_str()) { r.name = n.to_string(); }
    r.draft = doc;
    r.updated_at = Utc::now();
    let (out, rec) = (json!({"summary": rec_summary(r), "draft": r.draft}), r.clone());
    if let Some(m) = &g.meta { m.workflow(&rec); }
    g.audit("workflow.restore", &format!("{id}@v{version}"));
    Ok(Json(out))
}

/// The latest input and output each task of a workflow had (masked, as recorded), for the visual mapper.
async fn task_samples(State(s): State<AppState>, Path(id): Path<String>) -> R {
    s.db.inner.read().unwrap().workflows.get(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    let mut out = Map::new();
    for e in s.engine.store.list_execs(|e| e.workflow_id == id && e.status != ExecStatus::Running, 50) {
        for t in s.engine.store.tasks(&e.id) {
            if out.contains_key(&t.node_id) || t.status != aintegra_engine::TaskStatus::Succeeded { continue; }
            out.insert(t.node_id.clone(), json!({"input": t.input.as_ref().map(|i| i["body"].clone()).unwrap_or(Value::Null), "output": t.output, "execution_id": e.id, "at": t.ended_at}));
        }
    }
    Ok(Json(json!({"nodes": out})))
}

#[derive(Deserialize)]
struct PreviewReq { #[serde(default)] workflow_id: String, #[serde(default)] env: Option<String>, #[serde(default)] body: Value, #[serde(default)] props: Map<String, Value>, #[serde(default)] item: Value, #[serde(default)] tasks: Map<String, Value>, values: Map<String, Value> }

/// Resolves `${…}` and `{{ … }}` values against sample data and the workflow's variables (secrets come back masked):
/// the live preview of the mapper and of expression fields.
async fn preview_expressions(State(s): State<AppState>, Json(q): Json<PreviewReq>) -> Json<Value> {
    use aintegra_core::expr::{ExprCtx, Interp, Report};
    let (vars, globals, secrets) = variables_for_env(&s, &q.workflow_id, q.env.as_deref().unwrap_or("dev"));
    // sample task outputs, as `{"<task id>": <output body>}`, for `${task.<id>.output…}`
    let tasks = Value::Object(q.tasks.iter().map(|(k, v)| (k.clone(), json!({"output": v}))).collect());
    let ctx = ExprCtx { vars: vars.clone(), globals, secrets: serde_json::to_value(&secrets).unwrap_or_default(), body: q.body.clone(), props: Value::Object(q.props.clone()),
                        scope: json!({"item": q.item}), tasks, ..Default::default() };
    let (script, js_scope) = (s.engine.script.clone(), json!({"body": q.body, "headers": {}, "props": q.props, "vars": vars, "secrets": {}, "item": q.item, "env": {}}));
    let cb = move |code: &str| -> Result<Value, String> {
        let (script, js_scope, code) = (script.clone(), js_scope.clone(), code.to_string());
        tokio::task::block_in_place(move || tokio::runtime::Handle::current().block_on(async move { script.eval(&code, js_scope).await.map(|o| o.value).map_err(|e| e.0) }))
    };
    let interp = Interp::new(&ctx).with_script(&cb);
    let mut masker = aintegra_core::mask::Masker::new();
    masker.extend(secrets.values().cloned());
    let out: Map<String, Value> = q.values.iter().map(|(k, v)| {
        let mut rep = Report::default();
        (k.clone(), match interp.resolve_value(v, &mut rep) { Ok(x) => json!({"value": masker.mask_value(&x)}), Err(e) => json!({"error": e.to_string()}) })
    }).collect();
    Json(json!({"values": out}))
}

#[derive(Deserialize)]
struct ScriptTest { #[serde(default = "js")] language: String, code: String, #[serde(default)] body: Value, #[serde(default)] props: Value, #[serde(default)] vars: Value, #[serde(default)] item: Value }
fn js() -> String { "javascript".into() }

/// Script test pane: run a JavaScript or JSONata snippet against sample data and return the value, logs and timing.
async fn test_script(State(s): State<AppState>, Json(q): Json<ScriptTest>) -> Json<Value> {
    let t0 = std::time::Instant::now();
    let r: Result<(Value, Vec<Value>), String> = match q.language.as_str() {
        "jsonata" => match s.engine.registry.get("data.transform") {
            Some(a) => {
                let ctx = aintegra_agent_sdk::AgentCtx { task_id: "script-test".into(), attempt: 1, config: json!({"expression": q.code}), vars: q.vars.clone(), props: q.props.clone(), scope: json!({}),
                    log: Arc::new(aintegra_agent_sdk::NullSink), script: s.engine.script.clone(), tools: None };
                a.execute(&ctx, aintegra_core::Envelope::new("script-test", q.body.clone())).await.map(|o| (o.body, vec![])).map_err(|e| e.message)
            }
            None => Err("JSONata is not available".into()),
        },
        _ => {
            let scope = json!({"body": q.body, "headers": {}, "props": if q.props.is_null() { json!({}) } else { q.props.clone() }, "vars": if q.vars.is_null() { json!({}) } else { q.vars.clone() }, "secrets": {}, "item": q.item, "env": {}});
            s.engine.script.eval(&q.code, scope).await.map(|o| (o.value, o.logs.into_iter().map(|(l, m)| json!({"level": l, "message": m})).collect())).map_err(|e| e.0)
        }
    };
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    Json(match r { Ok((v, logs)) => json!({"ok": true, "value": v, "logs": logs, "ms": ms}), Err(e) => json!({"ok": false, "error": e, "ms": ms}) })
}

async fn list_deployments(State(s): State<AppState>) -> Json<Value> { Json(json!({"items": s.db.inner.read().unwrap().deployments.iter().rev().collect::<Vec<_>>()})) }

// ---------- webhook ingress ----------
async fn ingress(State(s): State<AppState>, method: Method, Path(path): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    let want = format!("/{}", path.trim_matches('/'));
    let found = {
        let g = s.db.inner.read().unwrap();
        g.deployments.iter().rev().filter(|d| d.status == "active").find_map(|d| {
            let doc = g.workflows.get(&d.workflow_id)?.versions.iter().find(|v| v.version == d.version)?.doc.clone();
            let wf: Workflow = serde_json::from_value(doc.clone()).ok()?;
            let t = wf.trigger()?;
            if t.type_id != "trigger.webhook" { return None; }
            let p = t.config.get("path")?.as_str()?;
            let m = t.config.get("method").and_then(|m| m.as_str()).unwrap_or("POST");
            (format!("/{}", p.trim_matches('/')) == want && m.eq_ignore_ascii_case(method.as_str())).then(|| (d.clone(), doc))
        })
    };
    let Some((dep, doc)) = found else { return ApiError::not_found("webhook route").into_response(); };
    if let Some(max) = s.max_running { if s.engine.running() >= max {
        let mut r = ApiError::new(StatusCode::TOO_MANY_REQUESTS, "OVERLOADED", format!("{max} executions are already running; retry shortly")).into_response();
        r.headers_mut().insert("retry-after", "1".parse().unwrap());
        return r;
    } }
    // optional trigger authentication: `secret` (literal or `${secret.name}`) via header or HMAC signature
    let cfg_secret = serde_json::from_value::<Workflow>(doc.clone()).ok().and_then(|w| w.trigger().and_then(|t| t.config.get("secret").and_then(|v| v.as_str()).map(String::from))).filter(|x| !x.is_empty());
    if let Some(raw) = cfg_secret {
        let (vars, globals, secrets) = variables_for_env(&s, &dep.workflow_id, &dep.env);
        let ctx = aintegra_core::expr::ExprCtx { vars, globals, secrets: serde_json::to_value(&secrets).unwrap_or_default(), ..Default::default() };
        let resolved = aintegra_core::expr::Interp::new(&ctx).resolve_str(&raw, &mut Default::default()).ok().and_then(|v| v.as_str().map(String::from));
        match resolved {
            Some(sec) if verify_webhook(&sec, &headers, &body) => {}
            Some(_) => return ApiError::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "invalid webhook secret or signature").into_response(),
            None => return ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "CONFIG_ERROR", "webhook secret cannot be resolved").into_response(),
        }
    }
    // `auth: "jwt"`: the caller must present a bearer token that the configured OIDC provider vouches for
    let mut jwt_user: Option<String> = None;
    if serde_json::from_value::<Workflow>(doc.clone()).ok().and_then(|w| w.trigger().and_then(|t| t.config.get("auth").and_then(|v| v.as_str()).map(|a| a == "jwt"))).unwrap_or(false) {
        let Some(j) = &s.jwt else { return ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "CONFIG_ERROR", "this webhook requires JWT auth but no AINTEGRA_JWT_* settings are configured").into_response() };
        let tok = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
        match j.verify(tok).await { Some(id) => jwt_user = Some(id.name), None => return ApiError::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "missing or invalid bearer token").into_response() }
    }
    let ct = headers.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let trig_cfg = serde_json::from_value::<Workflow>(doc.clone()).ok().and_then(|w| w.trigger().map(|t| t.config.clone())).unwrap_or(Value::Null);
    let text = || Value::String(String::from_utf8_lossy(&body).into());
    // Non-JSON payloads are converted at the boundary (the trigger's built-in format adapter) unless `parse: false`.
    let fmt = if ct.contains("json") { "json" } else if ct.contains("xml") { "xml" } else if ct.contains("csv") { "csv" } else if ct.contains("yaml") { "yaml" } else if ct.contains("x-www-form-urlencoded") { "form" } else { "text" };
    let payload = if body.is_empty() { Value::Null }
        else if fmt == "json" { serde_json::from_slice(&body).unwrap_or_else(|_| text()) }
        else if fmt == "text" || trig_cfg.get("parse") == Some(&Value::Bool(false)) { text() }
        else { match aintegra_agents::format::to_json(fmt, &text(), &trig_cfg) { Ok(v) => v, Err(e) => return ApiError::new(StatusCode::BAD_REQUEST, "BAD_PAYLOAD", format!("cannot read the {fmt} body: {}", e.message)).into_response() } };
    let mut hdrs: Map<String, Value> = headers.iter().filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), json!(v)))).collect();
    hdrs.remove("x-aintegra-user"); // never trust a caller-supplied identity
    hdrs.remove("x-aintegra-depth"); hdrs.remove("x-aintegra-parent");
    if fmt != "json" && fmt != "text" { hdrs.insert("content-type-original".into(), json!(fmt)); }
    if let Some(u) = jwt_user { hdrs.insert("x-aintegra-user".into(), json!(u)); }
    // a repeated delivery with the same Idempotency-Key gets the first answer instead of a second execution
    let key = idem_key(&headers, &format!("hook:{}", dep.id));
    if let Some(k) = &key { if let Some((st, v)) = idem_begin(&s, k) { let mut r = (st, Json(v)).into_response(); r.headers_mut().insert("idempotent-replay", "true".parse().unwrap()); return r; } }
    let req = match request(&s, &dep.workflow_id, &doc, dep.version, &dep.env, "webhook", payload, hdrs, false) { Ok(r) => r, Err(e) => { if let Some(k) = &key { s.idem.lock().unwrap().remove(k); } return e.into_response() } };
    let sync = req.workflow.mode == aintegra_engine::Mode::Sync;
    let started = s.engine.start(req);
    let (st, body, exec) = if !sync { (StatusCode::ACCEPTED, json!({"execution_id": started.execution_id}), None) } else {
        match started.handle.await {
            Ok(o) if o.status == ExecStatus::Succeeded => {
                let code = o.http.as_ref().and_then(|h| h["status"].as_u64()).unwrap_or(200) as u16;
                (StatusCode::from_u16(code).unwrap_or(StatusCode::OK), o.output, Some(o.execution_id))
            }
            Ok(o) => (StatusCode::INTERNAL_SERVER_ERROR, json!({"error": o.error, "execution_id": o.execution_id}), None),
            Err(e) => { if let Some(k) = &key { s.idem.lock().unwrap().remove(k); } return ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "ENGINE", e.to_string()).into_response() }
        }
    };
    if let Some(k) = &key { idem_finish(&s, k, st, body.clone()); }
    let mut resp = (st, Json(body)).into_response();
    if let Some(x) = exec { resp.headers_mut().insert("x-execution-id", x.parse().unwrap()); }
    resp
}

// ---------- executions ----------
#[derive(Deserialize, Default)]
struct ListQ { status: Option<String>, workflow_id: Option<String>, limit: Option<usize>, offset: Option<usize>, q: Option<String> }
/// Newest first. `q` matches the workflow name, execution id, correlation id or trigger; `offset` pages through older ones.
async fn list_execs(State(s): State<AppState>, Query(q): Query<ListQ>) -> Json<Value> {
    let needle = q.q.as_deref().map(str::to_lowercase).filter(|n| !n.is_empty());
    let all = s.engine.store.list_execs(|e| {
        q.status.as_ref().map(|st| serde_json::to_value(e.status).ok().and_then(|v| v.as_str().map(|x| x == st)).unwrap_or(false)).unwrap_or(true)
            && q.workflow_id.as_ref().map(|w| &e.workflow_id == w).unwrap_or(true)
            && needle.as_ref().map(|n| e.workflow_name.to_lowercase().contains(n) || e.id.contains(n.as_str()) || e.correlation_id.contains(n.as_str()) || e.trigger.to_lowercase().contains(n)).unwrap_or(true)
    }, usize::MAX);
    let (offset, limit) = (q.offset.unwrap_or(0), q.limit.unwrap_or(100).min(500));
    let items: Vec<_> = all.iter().skip(offset).take(limit).collect();
    Json(json!({"items": items, "total": all.len(), "offset": offset}))
}
async fn get_exec(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let e = s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    let mut v = serde_json::to_value(&e).unwrap();
    // a failed or cancelled execution can be run again from the task that stopped it
    v["resumable"] = json!(e.status != ExecStatus::Running && e.status != ExecStatus::Succeeded && s.engine.store.checkpoint(&id).is_some());
    v["resumed_at"] = s.engine.store.checkpoint(&id).map(|c| c["next"].clone()).unwrap_or(Value::Null);
    Ok(Json(v))
}
async fn exec_tasks(State(s): State<AppState>, Path(id): Path<String>) -> R {
    s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    Ok(Json(json!({"items": s.engine.store.tasks(&id)})))
}
#[derive(Deserialize, Default)]
struct EvQ { after: Option<u64>, task: Option<String>, level: Option<String> }
async fn exec_events(State(s): State<AppState>, Path(id): Path<String>, Query(q): Query<EvQ>) -> R {
    s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    let after = q.after.unwrap_or(0);
    Ok(Json(json!({"items": s.engine.hub.events(&id).into_iter().filter(|e| e.seq > after && ev_matches(e, &q)).collect::<Vec<_>>()})))
}
/// Starts a new execution of the same workflow version with the same input (and mock setting).
async fn rerun_exec(State(s): State<AppState>, Path(id): Path<String>) -> R<(StatusCode, Json<Value>)> {
    let e = s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    let (doc, ver) = load_doc(&s, &e.workflow_id, if e.version > 0 { Some(e.version) } else { None })?;
    let req = request(&s, &e.workflow_id, &doc, ver, &e.env, &format!("rerun:{}", e.trigger), e.input.clone(), Default::default(), e.uses_mocks)?;
    let started = s.engine.start(req);
    Ok((StatusCode::ACCEPTED, Json(json!({"execution_id": started.execution_id, "rerun_of": id, "status": "running"}))))
}

/// Runs a failed or cancelled execution again from the task that stopped it, as a new execution: tasks that
/// completed are not repeated; their outputs and the properties they set are restored from the checkpoint.
async fn resume_exec(State(s): State<AppState>, Path(id): Path<String>) -> R<(StatusCode, Json<Value>)> {
    let e = s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    if matches!(e.status, ExecStatus::Running | ExecStatus::Succeeded) { return Err(ApiError::new(StatusCode::CONFLICT, "CONFLICT", format!("the execution {}; only failed or cancelled ones continue", if e.status == ExecStatus::Running { "is still running" } else { "succeeded" }))); }
    let cp = s.engine.store.checkpoint(&id).ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "NO_CHECKPOINT", "this execution has no checkpoint to continue from"))?;
    let (doc, ver) = load_doc(&s, &e.workflow_id, if e.version > 0 { Some(e.version) } else { None })?;
    let mut req = request(&s, &e.workflow_id, &doc, ver, &e.env, &format!("resume:{id}"), Value::Null, Default::default(), e.uses_mocks)?;
    req.correlation_id = Some(e.correlation_id.clone());
    let from = cp["next"].clone();
    req.resume_from = Some(cp);
    let started = s.engine.start(req);
    s.db.inner.write().unwrap().audit("execution.resume", &id);
    Ok((StatusCode::ACCEPTED, Json(json!({"execution_id": started.execution_id, "resumed_from": id, "from_task": from, "status": "running"}))))
}

/// Crash recovery: continues executions that were running when the server stopped, under their own ids, from their
/// last checkpoint (`AINTEGRA_RESUME=off` marks them failed instead). Called once after persistence is attached.
pub fn resume_interrupted(s: &AppState, ids: Vec<String>) {
    for id in ids {
        let Some(e) = s.engine.store.get_exec(&id) else { continue };
        let Some(cp) = s.engine.store.checkpoint(&id) else { continue };
        let fail = |why: String| {
            tracing::warn!("execution {id} cannot continue after the restart: {why}");
            s.engine.store.update_exec(&id, |x| { x.status = ExecStatus::Failed; x.ended_at = Some(Utc::now());
                x.error = Some(aintegra_core::ErrorShape { code: "INTERRUPTED".into(), message: format!("server restarted while the execution was running; {why}"), details: Value::Null, retryable: false, task_id: None, cause: vec![] }); });
        };
        let doc = match load_doc(s, &e.workflow_id, if e.version > 0 { Some(e.version) } else { None }) { Ok((d, _)) => d, Err(_) => { fail("its workflow no longer exists".into()); continue } };
        match request(s, &e.workflow_id, &doc, e.version, &e.env, &e.trigger, Value::Null, Default::default(), e.uses_mocks) {
            Ok(mut req) => {
                req.resume_from = Some(cp);
                tracing::info!("continuing execution {id} after the restart");
                s.engine.resume(&id, req);
            }
            Err(err) => fail(err.2),
        }
    }
}

/// Right to erasure: removes the execution's payloads, task runs and events. Admin only; recorded in the audit log.
async fn erase_exec(State(s): State<AppState>, Path(id): Path<String>) -> R<StatusCode> {
    match s.engine.erase(&id) {
        Ok(true) => { s.db.inner.write().unwrap().audit("execution.erase", &id); Ok(StatusCode::NO_CONTENT) }
        Ok(false) => Err(ApiError::not_found("execution")),
        Err(()) => Err(ApiError::new(StatusCode::CONFLICT, "CONFLICT", "the execution is still running; cancel it first")),
    }
}

async fn cancel_exec(State(s): State<AppState>, Path(id): Path<String>) -> R {
    s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    Ok(Json(json!({"cancelled": s.engine.cancel(&id)})))
}

fn sse_event(e: &ExecEvent) -> Event { Event::default().id(e.seq.to_string()).event("exec").json_data(e).unwrap_or_default() }

/// Replay from the cursor (query `after` or `Last-Event-ID`), then follow live until the execution finishes.
async fn exec_events_stream(State(s): State<AppState>, Path(id): Path<String>, Query(q): Query<EvQ>, headers: HeaderMap) -> R<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    let mut cursor = q.after.or_else(|| headers.get("last-event-id").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok())).unwrap_or(0);
    let hub = s.engine.hub.clone();
    let stream = async_stream::stream! {
        'outer: loop {
            let (replay, mut rx) = hub.subscribe(&id, cursor);
            for e in replay { cursor = e.seq; let done = e.kind == EventKind::ExecutionFinished; yield Ok(sse_event(&e)); if done { break 'outer; } }
            loop {
                match rx.recv().await {
                    Ok(e) => { if e.seq <= cursor { continue; } cursor = e.seq; let done = e.kind == EventKind::ExecutionFinished; yield Ok(sse_event(&e)); if done { break 'outer; } }
                    Err(RecvError::Lagged(_)) => continue 'outer, // resubscribe from the cursor
                    Err(RecvError::Closed) => break 'outer,
                }
            }
        }
    };
    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
}

/// WebSocket variant of the execution event stream (BE-42): one JSON event per text message, replay from `?after=`,
/// optional `task` and `level` filters, closed after `execution.finished`.
async fn exec_ws(State(s): State<AppState>, Path(id): Path<String>, Query(q): Query<EvQ>, ws: axum::extract::ws::WebSocketUpgrade) -> R<Response> {
    s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    Ok(ws.on_upgrade(move |socket| ws_events(s, id, q, socket)))
}

async fn ws_events(s: AppState, id: String, q: EvQ, mut socket: axum::extract::ws::WebSocket) {
    use axum::extract::ws::Message;
    let mut cursor = q.after.unwrap_or(0);
    let hub = s.engine.hub.clone();
    'outer: loop {
        let (replay, mut rx) = hub.subscribe(&id, cursor);
        for e in replay {
            cursor = e.seq;
            if ev_matches(&e, &q) && socket.send(Message::Text(serde_json::to_string(&e).unwrap_or_default().into())).await.is_err() { return; }
            if e.kind == EventKind::ExecutionFinished { break 'outer; }
        }
        loop {
            tokio::select! {
                m = socket.recv() => match m { None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return, _ => {} },
                r = rx.recv() => match r {
                    Ok(e) => {
                        if e.seq <= cursor { continue; }
                        cursor = e.seq;
                        if ev_matches(&e, &q) && socket.send(Message::Text(serde_json::to_string(&e).unwrap_or_default().into())).await.is_err() { return; }
                        if e.kind == EventKind::ExecutionFinished { break 'outer; }
                    }
                    Err(RecvError::Lagged(_)) => continue 'outer,
                    Err(RecvError::Closed) => break 'outer,
                },
            }
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

/// `task` (task id or task run id) and `level` (minimum: debug, info, warn, error) filters.
fn ev_matches(e: &ExecEvent, q: &EvQ) -> bool {
    let rank = |l: &str| match l { "debug" => 0, "info" => 1, "warn" | "warning" => 2, "error" => 3, _ => 0 };
    q.task.as_ref().map(|t| e.task_run_id.as_ref() == Some(t) || e.task_id.as_ref() == Some(t)).unwrap_or(true)
        && q.level.as_deref().map(|l| rank(serde_json::to_value(e.level).ok().and_then(|v| v.as_str().map(String::from)).as_deref().unwrap_or("info")) >= rank(l)).unwrap_or(true)
}

/// WebSocket variant of the live execution list: one message per status change.
async fn exec_list_ws(State(s): State<AppState>, ws: axum::extract::ws::WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |mut socket| async move {
        use axum::extract::ws::Message;
        let mut rx = s.engine.hub.exec_tx.subscribe();
        loop {
            tokio::select! {
                m = socket.recv() => match m { None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return, _ => {} },
                r = rx.recv() => match r {
                    Ok(v) => if socket.send(Message::Text(v.to_string().into())).await.is_err() { return },
                    Err(RecvError::Lagged(_)) => continue,
                    Err(_) => return,
                },
            }
        }
    })
}

async fn exec_stream(State(s): State<AppState>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let mut rx = s.engine.hub.exec_tx.subscribe();
    let stream = async_stream::stream! {
        loop { match rx.recv().await { Ok(v) => yield Ok(Event::default().event("execution").json_data(v).unwrap_or_default()), Err(RecvError::Lagged(_)) => continue, Err(_) => break } }
    };
    Sse::new(stream).keep_alive(KeepAlive::default())
}

// ---------- API catalog ----------
#[derive(Deserialize)]
struct UploadReq { spec: String, #[serde(default)] id: Option<String> }

async fn upload_catalog(State(s): State<AppState>, Json(q): Json<UploadReq>) -> R<(StatusCode, Json<Value>)> {
    let cat = aintegra_catalog::import_openapi(&q.spec).map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "INVALID_SPEC", e))?;
    let id = q.id.filter(|i| !i.is_empty()).unwrap_or_else(|| slug(&cat.title));
    let hash = content_hash(&serde_json::to_value(&cat).unwrap());
    let mut g = s.db.inner.write().unwrap();
    let pos = g.catalogs.iter().position(|(i, _)| *i == id);
    let idx = match pos { Some(i) => i, None => { g.catalogs.push((id.clone(), vec![])); g.catalogs.len() - 1 } };
    let vs = &mut g.catalogs[idx].1;
    if let Some(last) = vs.last() { if last.hash == hash { return Ok((StatusCode::OK, Json(json!({"id": id, "version": last.version, "unchanged": true})))); } }
    let diff = vs.last().map(|p| aintegra_catalog::diff_catalogs(&p.catalog, &cat));
    let version = vs.last().map(|v| v.version + 1).unwrap_or(1);
    vs.push(CatVersion { version, uploaded_at: Utc::now(), hash, catalog: cat });
    let cv = vs.last().cloned().unwrap();
    if let Some(m) = &g.meta { m.catalog(&id, &cv); }
    g.audit("catalog.upload", &format!("{id}@v{version}"));
    Ok((StatusCode::CREATED, Json(json!({"id": id, "version": version, "unchanged": false, "diff": diff}))))
}

async fn list_catalogs(State(s): State<AppState>) -> Json<Value> {
    let g = s.db.inner.read().unwrap();
    Json(json!({"items": g.catalogs.iter().filter_map(|(id, vs)| vs.last().map(|l| json!({"id": id, "title": l.catalog.title, "latest_version": l.version, "api_version": l.catalog.version, "operations": l.catalog.operations.len(), "servers": l.catalog.servers}))).collect::<Vec<_>>()}))
}

#[derive(Deserialize, Default)]
struct VerQ { version: Option<u32>, from: Option<u32>, to: Option<u32> }

fn cat_version(s: &AppState, id: &str, v: Option<u32>) -> Result<CatVersion, ApiError> {
    let g = s.db.inner.read().unwrap();
    let (_, vs) = g.catalogs.iter().find(|(i, _)| i == id).ok_or_else(|| ApiError::not_found("catalog"))?;
    match v { None => vs.last(), Some(n) => vs.iter().find(|x| x.version == n) }.cloned().ok_or_else(|| ApiError::not_found("catalog version"))
}

async fn get_catalog(State(s): State<AppState>, Path(id): Path<String>, Query(q): Query<VerQ>) -> R {
    let v = cat_version(&s, &id, q.version)?;
    let n = s.db.inner.read().unwrap().catalogs.iter().find(|(i, _)| *i == id).map(|(_, v)| v.len()).unwrap_or(0);
    Ok(Json(json!({"id": id, "version": v.version, "versions": n, "uploaded_at": v.uploaded_at, "catalog": v.catalog})))
}

async fn diff_catalog(State(s): State<AppState>, Path(id): Path<String>, Query(q): Query<VerQ>) -> R {
    let (a, b) = (cat_version(&s, &id, q.from)?, cat_version(&s, &id, q.to)?);
    Ok(Json(serde_json::to_value(aintegra_catalog::diff_catalogs(&a.catalog, &b.catalog)).unwrap()))
}

async fn mock_operation(State(s): State<AppState>, Path((id, op)): Path<(String, String)>, Query(q): Query<VerQ>) -> R {
    let v = cat_version(&s, &id, q.version)?;
    let o = v.catalog.operation(&op).ok_or_else(|| ApiError::not_found("operation"))?;
    let resp = o.responses.iter().find(|(c, _)| c.starts_with('2')).map(|(_, sc)| aintegra_catalog::mock_from_schema(sc)).unwrap_or(Value::Null);
    Ok(Json(json!({"request": o.request_body.as_ref().map(aintegra_catalog::mock_from_schema), "response": resp})))
}

/// The Camel YAML-DSL route and manifest for a deployment (what the Camel runtime loads).
async fn deployment_bundle(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let dep = s.db.inner.read().unwrap().deployments.iter().find(|d| d.id == id).cloned().ok_or_else(|| ApiError::not_found("deployment"))?;
    let (doc, _) = load_doc(&s, &dep.workflow_id, Some(dep.version))?;
    let b = aintegra_camel::export_bundle(&parse_wf(&doc)?, dep.version, &dep.env);
    Ok(Json(json!({"hash": b.hash, "files": b.files.iter().map(|(n, c)| json!({"path": n, "content": c})).collect::<Vec<_>>()})))
}

/// Role and actor name for a bearer token (static tokens first, then JWT).
pub(crate) async fn identify(s: &AppState, given: &str) -> (Option<Role>, String) {
    let eq = |a: &str, b: &str| a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0; // constant time
    let mut role = s.api_token.as_ref().filter(|t| eq(given, t)).map(|_| Role::Admin);
    let mut actor = "api-token".to_string();
    for (name, r, t) in s.tokens.iter() { if eq(given, t) && role.map_or(true, |x| *r > x) { role = Some(*r); actor = name.clone(); } }
    if role.is_none() { if let Some(j) = &s.jwt { if let Some(id) = j.verify(given).await {
        // a JWT is bound to one tenant by its `aintegra_tenant` claim (default tenant when absent)
        if id.tenant.as_deref().unwrap_or("default") == s.tenant { role = Some(id.role); actor = id.name; }
    } } }
    (role, actor)
}

/// Bearer-token gate for the management API. Webhook ingress, health and the static UI stay open
/// (webhooks carry their own trigger authentication). Roles: viewer = read-only, editor = may change
/// workflows/catalogs/variables and run, admin = also reveal secrets, deploy and read the audit log.
async fn auth(State(s): State<AppState>, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    if !req.uri().path().starts_with("/v1/") { return next.run(req).await; }
    if s.api_token.is_none() && s.tokens.is_empty() && s.jwt.is_none() && s.tenant == "default" { return next.run(req).await; }
    let bearer = req.headers().get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(str::to_owned);
    let query = req.uri().query().and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("token=")).map(str::to_owned));
    let given = bearer.or(query).unwrap_or_default();
    let (role, actor) = identify(&s, &given).await;
    let Some(role) = role else { return ApiError::new(StatusCode::UNAUTHORIZED, "UNAUTHORIZED", "missing or invalid API token").into_response() };
    let path = req.uri().path();
    let read = req.method() == Method::GET || (req.method() == Method::POST && path.ends_with("/validate"));
    let admin_only = path.ends_with("/reveal") || path.ends_with("/deploy") || path.ends_with("/undeploy") || path == "/v1/audit" || (req.method() == Method::DELETE && path.starts_with("/v1/executions/"));
    let need = if admin_only { Role::Admin } else if read { Role::Viewer } else { Role::Editor };
    if role < need { return ApiError::new(StatusCode::FORBIDDEN, "FORBIDDEN", format!("this action needs the {} role", if need == Role::Admin { "admin" } else { "editor" })).into_response(); }
    ACTOR.scope(actor, next.run(req)).await
}

/// Prometheus text exposition, computed from the run store on scrape.
async fn metrics(State(s): State<AppState>) -> impl IntoResponse {
    let execs = s.engine.store.list_execs(|_| true, usize::MAX);
    let mut by: std::collections::BTreeMap<(String, String), (u64, u64)> = Default::default();
    for e in &execs {
        let st = serde_json::to_value(e.status).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default();
        let c = by.entry((e.workflow_name.clone(), st)).or_default();
        c.0 += 1; c.1 += e.duration_ms.unwrap_or(0);
    }
    let esc = |v: &str| v.replace('\\', "\\\\").replace('"', "\\\"");
    let mut out = String::from("# HELP aintegra_executions_total Executions by workflow and status.\n# TYPE aintegra_executions_total counter\n");
    for ((w, st), (n, _)) in &by { out += &format!("aintegra_executions_total{{workflow=\"{}\",status=\"{st}\"}} {n}\n", esc(w)); }
    out += "# HELP aintegra_execution_duration_ms_sum Total execution time in milliseconds.\n# TYPE aintegra_execution_duration_ms_sum counter\n";
    for ((w, st), (_, ms)) in &by { out += &format!("aintegra_execution_duration_ms_sum{{workflow=\"{}\",status=\"{st}\"}} {ms}\n", esc(w)); }
    out += &format!("# TYPE aintegra_running_executions gauge\naintegra_running_executions {}\n", s.engine.running());
    let g = s.db.inner.read().unwrap();
    out += &format!("# TYPE aintegra_workflows gauge\naintegra_workflows {}\n# TYPE aintegra_active_deployments gauge\naintegra_active_deployments {}\n", g.workflows.len(), g.deployments.iter().filter(|d| d.status == "active").count());
    ([("content-type", "text/plain; version=0.0.4")], out)
}

/// `X-Webhook-Secret: <secret>` or an HMAC-SHA256 of the raw body in `X-Hub-Signature-256` / `X-Signature` (`sha256=<hex>`).
fn verify_webhook(secret: &str, headers: &HeaderMap, body: &[u8]) -> bool {
    use hmac::{Hmac, KeyInit, Mac};
    let eq = |a: &[u8], b: &[u8]| a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0;
    if let Some(v) = headers.get("x-webhook-secret").and_then(|v| v.to_str().ok()) { if eq(v.as_bytes(), secret.as_bytes()) { return true; } }
    for h in ["x-hub-signature-256", "x-signature"] {
        let Some(sig) = headers.get(h).and_then(|v| v.to_str().ok()) else { continue };
        let Ok(raw) = hex::decode(sig.trim().trim_start_matches("sha256=")) else { continue };
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else { continue };
        mac.update(body);
        if mac.verify_slice(&raw).is_ok() { return true; }
    }
    false
}

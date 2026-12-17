//! HTTP API: workflows & versions, variables, deployments, executions (+ SSE), webhook ingress.
pub mod alerts;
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
    pub tenant: String }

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
        Self { engine: Engine::new(Arc::new(reg), Arc::new(aintegra_script::QuickJs::default())), db, api_token: std::env::var("AINTEGRA_API_TOKEN").ok().filter(|t| !t.is_empty()).map(Arc::new),
               tokens: Arc::new(std::env::var("AINTEGRA_TOKENS").map(|v| parse_tokens(&v)).unwrap_or_default()), jwt: jwt::Jwt::from_env(), max_running: std::env::var("AINTEGRA_MAX_RUNNING").ok().and_then(|v| v.parse().ok()).filter(|n| *n > 0), tenant: "default".into() }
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
        .route("/v1/catalogs", get(list_catalogs).post(upload_catalog))
        .route("/v1/catalogs/{id}", get(get_catalog))
        .route("/v1/catalogs/{id}/diff", get(diff_catalog))
        .route("/v1/catalogs/{id}/operations/{op}/mock", get(mock_operation))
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
        .route("/v1/executions/{id}", get(get_exec))
        .route("/v1/executions/{id}/tasks", get(exec_tasks))
        .route("/v1/executions/{id}/events", get(exec_events))
        .route("/v1/executions/{id}/stream", get(exec_events_stream))
        .route("/v1/executions/{id}/cancel", post(cancel_exec))
        .route("/v1/executions/{id}/rerun", post(rerun_exec))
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
    if type_id.starts_with("trigger.") || matches!(type_id.as_str(), "flow.decision" | "flow.loop" | "flow.try" | "flow.parallel") { return Err(ApiError::bad(format!("`{type_id}` is control flow and cannot be executed on its own"))); }
    let agent = s.engine.registry.get(&type_id).ok_or_else(|| ApiError::not_found("agent type"))?;
    let (vars, globals, secrets) = variables_for(s, req["workflow_id"].as_str().unwrap_or(""));
    let mut env = aintegra_core::Envelope::new(req["execution_id"].as_str().unwrap_or("bridge"), req["body"].clone());
    if let Some(h) = req["headers"].as_object() { env.headers = h.clone(); }
    if let Some(p) = req["properties"].as_object() { env.properties = p.clone(); }
    let ctx = ExprCtx { vars: vars.clone(), globals, secrets: serde_json::to_value(&secrets).unwrap_or_default(), body: env.body.clone(), headers: Value::Object(env.headers.clone()), props: Value::Object(env.properties.clone()), ..Default::default() };
    let raw = agent.descriptor().raw_config_keys;
    let (interp, mut rep) = (Interp::new(&ctx), Report::default());
    let resolve_only = type_id == "db.jdbc" && req["resolve_only"].as_bool().unwrap_or(false);
    let cfg = match &req["config"] {
        Value::Object(m) => Value::Object(m.iter().map(|(k, v)| Ok((k.clone(), if raw.contains(k) { v.clone() } else { interp.resolve_value(v, &mut rep)? }))).collect::<Result<_, aintegra_core::expr::ExprError>>().map_err(|e| ApiError::bad(e.to_string()))?),
        _ => json!({}),
    };
    // The Camel runtime runs JDBC engines the server has no driver for (Oracle, SQL Server, …) itself; it only needs the resolved settings.
    if resolve_only { return Ok(json!({"config": cfg})); }
    let actx = aintegra_agent_sdk::AgentCtx { task_id: format!("bridge:{type_id}"), attempt: 1, config: cfg, vars, props: Value::Object(env.properties.clone()), scope: json!({}),
        log: std::sync::Arc::new(aintegra_agent_sdk::NullSink), script: s.engine.script.clone(), tools: None };
    let mut masker = aintegra_core::mask::Masker::new();
    masker.extend(secrets.values().cloned());
    match agent.execute(&actx, env).await {
        Ok(out) => Ok(masker.mask_value(&out.as_value())),
        Err(e) => Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, &e.code, masker.mask_str(&e.message))),
    }
}

async fn agents(State(s): State<AppState>) -> Json<Value> {
    let mut items = serde_json::to_value(s.engine.registry.descriptors()).unwrap();
    // control-flow nodes are executed by the engine itself
    let ctl = [("flow.decision", "Decision", "Branch on a condition (edge labels true/false)"), ("flow.loop", "Loop", "For-each over an array; children run per item"),
               ("flow.try", "Try / Catch", "Lanes: try, catch, finally"), ("flow.parallel", "Parallel", "Run branches concurrently")];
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

async fn get_workflow(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let g = s.db.inner.read().unwrap();
    let r = g.workflows.get(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    Ok(Json(json!({"summary": rec_summary(r), "draft": r.draft, "versions": r.versions.iter().map(|v| json!({"version": v.version, "hash": v.hash, "published_at": v.published_at, "note": v.note})).collect::<Vec<_>>()})))
}

async fn update_workflow(State(s): State<AppState>, Path(id): Path<String>, Json(mut doc): Json<Value>) -> R {
    doc["id"] = json!(id);
    parse_wf(&doc)?;
    let mut g = s.db.inner.write().unwrap();
    let r = g.workflows.get_mut(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    if let Some(n) = doc.get("name").and_then(|v| v.as_str()) { r.name = n.to_string(); }
    r.draft = doc;
    r.updated_at = Utc::now();
    let (out, rec) = (rec_summary(r), r.clone());
    if let Some(m) = &g.meta { m.workflow(&rec); }
    Ok(Json(out))
}

async fn delete_workflow(State(s): State<AppState>, Path(id): Path<String>) -> R<StatusCode> {
    let mut g = s.db.inner.write().unwrap();
    g.workflows.remove(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    if let Some(m) = &g.meta { m.workflow_deleted(&id); }
    g.order.retain(|x| x != &id);
    g.deployments.retain(|d| d.workflow_id != id);
    Ok(StatusCode::NO_CONTENT)
}

async fn validate_workflow(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let doc = s.db.inner.read().unwrap().workflows.get(&id).ok_or_else(|| ApiError::not_found("workflow"))?.draft.clone();
    let issues = parse_wf(&doc)?.validate(&s.engine.registry);
    Ok(Json(json!({"valid": !issues.iter().any(|i| i.level == "error"), "issues": issues})))
}

#[derive(Deserialize, Default)]
struct PublishReq { #[serde(default)] note: String }

async fn publish_workflow(State(s): State<AppState>, Path(id): Path<String>, body: Option<Json<PublishReq>>) -> R<(StatusCode, Json<Value>)> {
    let note = body.map(|b| b.0.note).unwrap_or_default();
    let mut g = s.db.inner.write().unwrap();
    let r = g.workflows.get_mut(&id).ok_or_else(|| ApiError::not_found("workflow"))?;
    let issues = parse_wf(&r.draft)?.validate(&s.engine.registry);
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
    let doc = |n: u32| r.versions.iter().find(|v| v.version == n).map(|v| v.doc.clone()).ok_or_else(|| ApiError::not_found(&format!("version {n}")));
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
    let vars = export_vars(State(s)).await.0;
    Json(json!({"format": 1, "workflows": wfs, "variables": vars["variables"]}))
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
    let vars = if doc["variables"].is_array() { import_vars(State(s), Json(json!({"variables": doc["variables"]}))).await?.0 } else { json!(null) };
    Ok(Json(json!({"workflows": {"created": created, "updated": updated}, "variables": vars})))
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

/// Same, plus the variables scoped to the environment (`env:prod`), which override globals of the same name.
pub(crate) fn variables_for_env(s: &AppState, wf_id: &str, env: &str) -> (Value, Value, HashMap<String, String>) {
    let g = s.db.inner.read().unwrap();
    let (mut vars, mut globals, mut secrets) = (Map::new(), Map::new(), HashMap::new());
    let env_scope = format!("env:{env}");
    // globals and workflow-local first, then the environment layer on top
    for v in g.variables.iter().filter(|v| v.scope != env_scope).chain(g.variables.iter().filter(|v| !env.is_empty() && v.scope == env_scope)) {
        let local = v.scope == wf_id;
        if !(local || v.scope == "global" || (!env.is_empty() && v.scope == env_scope)) { continue; }
        if v.scope == env_scope { globals.remove(&v.name); secrets.remove(&v.name); }
        if v.secure { secrets.insert(v.name.clone(), v.value.as_str().map(String::from).unwrap_or_else(|| v.value.to_string())); }
        else if local { vars.insert(v.name.clone(), v.value.clone()); }
        else { globals.insert(v.name.clone(), v.value.clone()); }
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
    let (vars, globals, secrets) = variables_for_env(s, id, env);
    let mut r = RunRequest::new(wf, body);
    r.version = version; r.env = env.into(); r.trigger = trigger.into(); r.headers = headers; r.use_mocks = mocks;
    r.vars = vars; r.globals = globals; r.secrets = secrets;
    Ok(r)
}

async fn run_workflow(State(s): State<AppState>, Path(id): Path<String>, body: Option<Json<RunReq>>) -> R<(StatusCode, Json<Value>)> {
    let q = body.map(|b| b.0).unwrap_or_default();
    let (doc, ver) = load_doc(&s, &id, q.version)?;
    let wf = parse_wf(&doc)?;
    let issues = wf.validate(&s.engine.registry);
    if issues.iter().any(|i| i.level == "error") { return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "VALIDATION_FAILED", serde_json::to_string(&issues).unwrap_or_default())); }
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
    let hash = aintegra_camel::export_bundle(&parse_wf(&doc)?, q.version, &q.env).hash;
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
    let payload = if body.is_empty() { Value::Null } else if ct.contains("json") { serde_json::from_slice(&body).unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).into())) } else { Value::String(String::from_utf8_lossy(&body).into()) };
    let mut hdrs: Map<String, Value> = headers.iter().filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), json!(v)))).collect();
    hdrs.remove("x-aintegra-user"); // never trust a caller-supplied identity
    if let Some(u) = jwt_user { hdrs.insert("x-aintegra-user".into(), json!(u)); }
    let req = match request(&s, &dep.workflow_id, &doc, dep.version, &dep.env, "webhook", payload, hdrs, false) { Ok(r) => r, Err(e) => return e.into_response() };
    let sync = req.workflow.mode == aintegra_engine::Mode::Sync;
    let started = s.engine.start(req);
    if !sync { return (StatusCode::ACCEPTED, Json(json!({"execution_id": started.execution_id}))).into_response(); }
    match started.handle.await {
        Ok(o) if o.status == ExecStatus::Succeeded => {
            let code = o.http.as_ref().and_then(|h| h["status"].as_u64()).unwrap_or(200) as u16;
            let mut resp = (StatusCode::from_u16(code).unwrap_or(StatusCode::OK), Json(o.output)).into_response();
            resp.headers_mut().insert("x-execution-id", o.execution_id.parse().unwrap());
            resp
        }
        Ok(o) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": o.error, "execution_id": o.execution_id}))).into_response(),
        Err(e) => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "ENGINE", e.to_string()).into_response(),
    }
}

// ---------- executions ----------
#[derive(Deserialize, Default)]
struct ListQ { status: Option<String>, workflow_id: Option<String>, limit: Option<usize> }
async fn list_execs(State(s): State<AppState>, Query(q): Query<ListQ>) -> Json<Value> {
    let items = s.engine.store.list_execs(|e| {
        q.status.as_ref().map(|st| serde_json::to_value(e.status).ok().and_then(|v| v.as_str().map(|x| x == st)).unwrap_or(false)).unwrap_or(true)
            && q.workflow_id.as_ref().map(|w| &e.workflow_id == w).unwrap_or(true)
    }, q.limit.unwrap_or(100).min(500));
    Json(json!({"items": items}))
}
async fn get_exec(State(s): State<AppState>, Path(id): Path<String>) -> R { Ok(Json(serde_json::to_value(s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?).unwrap())) }
async fn exec_tasks(State(s): State<AppState>, Path(id): Path<String>) -> R {
    s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    Ok(Json(json!({"items": s.engine.store.tasks(&id)})))
}
#[derive(Deserialize, Default)]
struct EvQ { after: Option<u64>, task: Option<String> }
async fn exec_events(State(s): State<AppState>, Path(id): Path<String>, Query(q): Query<EvQ>) -> R {
    s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    let after = q.after.unwrap_or(0);
    Ok(Json(json!({"items": s.engine.hub.events(&id).into_iter().filter(|e| e.seq > after && q.task.as_ref().map(|t| e.task_run_id.as_ref() == Some(t) || e.task_id.as_ref() == Some(t)).unwrap_or(true)).collect::<Vec<_>>()})))
}
/// Starts a new execution of the same workflow version with the same input (and mock setting).
async fn rerun_exec(State(s): State<AppState>, Path(id): Path<String>) -> R<(StatusCode, Json<Value>)> {
    let e = s.engine.store.get_exec(&id).ok_or_else(|| ApiError::not_found("execution"))?;
    let (doc, ver) = load_doc(&s, &e.workflow_id, if e.version > 0 { Some(e.version) } else { None })?;
    let req = request(&s, &e.workflow_id, &doc, ver, &e.env, &format!("rerun:{}", e.trigger), e.input.clone(), Default::default(), e.uses_mocks)?;
    let started = s.engine.start(req);
    Ok((StatusCode::ACCEPTED, Json(json!({"execution_id": started.execution_id, "rerun_of": id, "status": "running"}))))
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
    let admin_only = path.ends_with("/reveal") || path.ends_with("/deploy") || path == "/v1/audit" || (req.method() == Method::DELETE && path.starts_with("/v1/executions/"));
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

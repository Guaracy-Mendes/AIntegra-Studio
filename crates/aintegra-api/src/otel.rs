//! OpenTelemetry export (OTLP/HTTP JSON). When `OTEL_EXPORTER_OTLP_ENDPOINT` is set, every finished execution
//! is sent to `<endpoint>/v1/traces` as one trace: a root span for the execution and a child span per task run,
//! so executions show up in Jaeger, Tempo, Grafana or any OTLP collector next to the services they call.
use crate::AppState;
use aintegra_engine::store::{ExecStatus, Execution, TaskRun, TaskStatus};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn hex_id(seed: &str, bytes: usize) -> String { hex::encode(&Sha256::digest(seed.as_bytes())[..bytes]) }
fn nanos(t: chrono::DateTime<chrono::Utc>) -> String { t.timestamp_nanos_opt().unwrap_or(0).to_string() }
fn attr(k: &str, v: impl Into<String>) -> Value { json!({"key": k, "value": {"stringValue": v.into()}}) }

/// Pure conversion, kept separate from the network so it can be tested directly.
pub fn to_otlp(e: &Execution, tasks: &[TaskRun]) -> Value {
    let trace = hex_id(&e.id, 16);
    let root = hex_id(&format!("{}/root", e.id), 8);
    let end = e.ended_at.unwrap_or(e.started_at);
    let mut spans = vec![json!({
        "traceId": trace, "spanId": root, "name": format!("execution {}", e.workflow_name), "kind": 2,
        "startTimeUnixNano": nanos(e.started_at), "endTimeUnixNano": nanos(end),
        "attributes": [attr("aintegra.execution_id", &e.id), attr("aintegra.workflow", &e.workflow_name), attr("aintegra.version", e.version.to_string()),
                       attr("aintegra.env", &e.env), attr("aintegra.trigger", &e.trigger), attr("aintegra.mocks", e.uses_mocks.to_string())],
        "status": if e.status == ExecStatus::Failed { json!({"code": 2, "message": e.error.as_ref().map(|x| x.message.clone()).unwrap_or_default()}) } else { json!({"code": 1}) }})];
    for t in tasks {
        let Some(start) = t.started_at else { continue };
        let parent = t.parent_id.as_ref().map(|p| hex_id(p, 8)).unwrap_or_else(|| root.clone());
        spans.push(json!({
            "traceId": trace, "spanId": hex_id(&t.id, 8), "parentSpanId": parent, "name": format!("{} {}", t.agent_type, t.label), "kind": 1,
            "startTimeUnixNano": nanos(start), "endTimeUnixNano": nanos(t.ended_at.unwrap_or(start)),
            "attributes": [attr("aintegra.task_id", &t.node_id), attr("aintegra.agent", &t.agent_type), attr("aintegra.attempt", t.attempt.to_string()), attr("aintegra.mock", t.is_mock.to_string())],
            "status": if t.status == TaskStatus::Failed { json!({"code": 2, "message": t.error.as_ref().map(|x| x.message.clone()).unwrap_or_default()}) } else { json!({"code": 1}) }}));
    }
    json!({"resourceSpans": [{"resource": {"attributes": [attr("service.name", "aintegra-studio")]}, "scopeSpans": [{"scope": {"name": "aintegra"}, "spans": spans}]}]})
}

/// Subscribes to execution completions and exports each one; failures are logged, never block execution.
pub fn spawn(state: AppState, endpoint: String) -> tokio::task::JoinHandle<()> {
    let url = format!("{}/v1/traces", endpoint.trim_end_matches('/'));
    let mut rx = state.engine.hub.exec_tx.subscribe();
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        loop {
            let Ok(ev) = rx.recv().await else { if rx.is_closed() { return } else { continue } };
            if ev["status"] == "running" { continue; }
            let Some(id) = ev["id"].as_str() else { continue };
            let Some(e) = state.engine.store.get_exec(id) else { continue };
            let body = to_otlp(&e, &state.engine.store.tasks(id));
            if let Err(err) = client.post(&url).json(&body).send().await.and_then(|r| r.error_for_status()) { tracing::warn!("otlp export failed: {err}"); }
        }
    })
}

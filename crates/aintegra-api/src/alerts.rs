//! Failure alerts (BE-94). When an execution fails, a JSON message is POSTed to `AINTEGRA_ALERT_WEBHOOK` and/or to the
//! workflow's own `properties.alert_webhook`. The body has a `text` field, so Slack and Teams incoming webhooks accept it as is.
use crate::AppState;
use serde_json::{json, Value};

fn message(e: &aintegra_engine::Execution) -> Value {
    let why = e.error.as_ref().map(|x| format!("{}: {}", x.code, x.message)).unwrap_or_default();
    json!({"text": format!("AIntegra: workflow \"{}\" (v{}, {}) failed. {why}", e.workflow_name, e.version, e.env),
           "execution_id": e.id, "workflow_id": e.workflow_id, "workflow": e.workflow_name, "version": e.version, "env": e.env, "error": e.error})
}

/// Watches execution completions; delivery failures are logged and never affect the execution.
pub fn spawn(state: AppState, global: Option<String>) -> tokio::task::JoinHandle<()> {
    let mut rx = state.engine.hub.exec_tx.subscribe();
    tokio::spawn(async move {
        let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build().unwrap_or_default();
        loop {
            let Ok(ev) = rx.recv().await else { if rx.is_closed() { return } else { continue } };
            if ev["status"] != "failed" { continue; }
            let Some(e) = ev["id"].as_str().and_then(|id| state.engine.store.get_exec(id)) else { continue };
            let mut targets: Vec<String> = global.iter().cloned().collect();
            let own = {
                let g = state.db.inner.read().unwrap();
                g.workflows.get(&e.workflow_id).and_then(|w| if e.version > 0 { w.versions.iter().find(|v| v.version == e.version).map(|v| v.doc.clone()) } else { Some(w.draft.clone()) })
                    .and_then(|d| d["properties"]["alert_webhook"].as_str().map(String::from))
            };
            targets.extend(own.filter(|u| u.starts_with("http")));
            targets.dedup();
            let body = message(&e);
            for url in targets {
                if let Err(err) = client.post(&url).json(&body).send().await.and_then(|r| r.error_for_status()) { tracing::warn!("alert delivery failed: {err}"); }
            }
        }
    })
}

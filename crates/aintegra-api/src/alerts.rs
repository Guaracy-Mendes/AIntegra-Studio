//! Failure alerts (BE-94). When an execution fails, a JSON message is POSTed to `AINTEGRA_ALERT_WEBHOOK` and/or to the
//! workflow's own `properties.alert_webhook`. The body has a `text` field, so Slack and Teams incoming webhooks accept it as is.
use crate::AppState;
use serde_json::{json, Value};

fn message(e: &aintegra_engine::Execution) -> Value {
    let why = e.error.as_ref().map(|x| format!("{}: {}", x.code, x.message)).unwrap_or_default();
    json!({"text": format!("AIntegra: workflow \"{}\" (v{}, {}) failed. {why}", e.workflow_name, e.version, e.env),
           "execution_id": e.id, "workflow_id": e.workflow_id, "workflow": e.workflow_name, "version": e.version, "env": e.env, "error": e.error})
}

/// Email channel: `AINTEGRA_ALERT_EMAIL_TO` (comma list) plus `AINTEGRA_ALERT_SMTP` (`host[:port]`), and optionally
/// `AINTEGRA_ALERT_EMAIL_FROM`, `AINTEGRA_ALERT_SMTP_USER`, `AINTEGRA_ALERT_SMTP_PASSWORD`. Sent through the `email.send` agent.
fn email_config(body: &Value) -> Option<Value> {
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let (to, smtp) = (env("AINTEGRA_ALERT_EMAIL_TO")?, env("AINTEGRA_ALERT_SMTP")?);
    let (host, port) = match smtp.rsplit_once(':') { Some((h, p)) if p.parse::<u16>().is_ok() => (h.to_string(), Some(p.parse::<u16>().unwrap())), _ => (smtp.clone(), None) };
    let mut c = json!({"host": host, "from": env("AINTEGRA_ALERT_EMAIL_FROM").unwrap_or_else(|| "AIntegra <aintegra@localhost>".into()), "to": to,
        "subject": format!("[AIntegra] {} failed", body["workflow"].as_str().unwrap_or("workflow")), "text": body["text"]});
    if let Some(p) = port { c["port"] = json!(p); }
    if let Some(u) = env("AINTEGRA_ALERT_SMTP_USER") { c["username"] = json!(u); c["password"] = json!(env("AINTEGRA_ALERT_SMTP_PASSWORD").unwrap_or_default()); }
    Some(c)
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
            if let (Some(cfg), Some(agent)) = (email_config(&body), state.engine.registry.get("email.send")) {
                let actx = aintegra_agent_sdk::AgentCtx { task_id: "alert:email".into(), attempt: 1, config: cfg, vars: json!({}), props: json!({}), scope: json!({}),
                    log: std::sync::Arc::new(aintegra_agent_sdk::NullSink), script: state.engine.script.clone(), tools: None };
                if let Err(err) = agent.execute(&actx, aintegra_core::Envelope::new("alert", json!(null))).await { tracing::warn!("alert email failed: {}", err.message); }
            }
            for url in targets {
                if let Err(err) = client.post(&url).json(&body).send().await.and_then(|r| r.error_for_status()) { tracing::warn!("alert delivery failed: {err}"); }
            }
        }
    })
}

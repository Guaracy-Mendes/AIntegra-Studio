//! Fires deployed workflows whose trigger is `trigger.schedule` (`cron` 5/6-field, or `interval_ms`).
//! A schedule never overlaps itself: if the previous run is still going, that tick is skipped.
use crate::AppState;
use aintegra_engine::Workflow;
use chrono::{DateTime, Utc};
use serde_json::json;
use std::{collections::HashMap, str::FromStr, time::Duration};

enum Plan { Every(Duration), Cron(cron::Schedule) }

fn plan(cfg: &serde_json::Value) -> Option<Plan> {
    if let Some(ms) = cfg.get("interval_ms").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))) {
        return Some(Plan::Every(Duration::from_millis(ms.max(50))));
    }
    let c = cfg.get("cron")?.as_str()?.trim();
    // accept the usual 5-field form by adding a seconds field
    let full = if c.split_whitespace().count() == 5 { format!("0 {c}") } else { c.to_string() };
    cron::Schedule::from_str(&full).ok().map(Plan::Cron)
}

fn next_after(p: &Plan, t: DateTime<Utc>) -> Option<DateTime<Utc>> {
    match p { Plan::Every(d) => Some(t + chrono::Duration::from_std(*d).ok()?), Plan::Cron(s) => s.after(&t).next() }
}

struct Slot { next: DateTime<Utc>, running: Option<tokio::task::JoinHandle<()>> }

pub fn spawn(state: AppState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut slots: HashMap<String, Slot> = HashMap::new();
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        loop {
            tick.tick().await;
            let now = Utc::now();
            let active: Vec<(String, String, u32, String, serde_json::Value)> = {
                let g = state.db.inner.read().unwrap();
                g.deployments.iter().filter(|d| d.status == "active").filter_map(|d| {
                    let doc = g.workflows.get(&d.workflow_id)?.versions.iter().find(|v| v.version == d.version)?.doc.clone();
                    Some((d.id.clone(), d.workflow_id.clone(), d.version, d.env.clone(), doc))
                }).collect()
            };
            slots.retain(|id, _| active.iter().any(|a| &a.0 == id));
            for (dep_id, wf_id, version, env, doc) in active {
                let Ok(wf) = serde_json::from_value::<Workflow>(doc.clone()) else { continue };
                let Some(t) = wf.trigger().filter(|t| matches!(t.type_id.as_str(), "trigger.schedule" | "trigger.rabbit" | "trigger.file" | "trigger.kafka" | "trigger.db")) else { continue };
                let (rabbit, file, kafka, dbp) = (t.type_id == "trigger.rabbit", t.type_id == "trigger.file", t.type_id == "trigger.kafka", t.type_id == "trigger.db");
                // queue consumers poll at `poll_ms` (default 1s); schedules use cron / interval_ms
                let Some(p) = (if rabbit || file || kafka || dbp { Some(Plan::Every(Duration::from_millis(t.config.get("poll_ms").and_then(|v| v.as_u64()).unwrap_or(1000).max(100)))) } else { plan(&t.config) }) else { continue };
                let slot = match slots.get_mut(&dep_id) {
                    Some(s) => s,
                    None => { let Some(n) = next_after(&p, now) else { continue }; slots.entry(dep_id.clone()).or_insert(Slot { next: n, running: None }) }
                };
                if now < slot.next { continue; }
                slot.next = next_after(&p, now).unwrap_or(now + chrono::Duration::days(1));
                if slot.running.as_ref().map(|h| !h.is_finished()).unwrap_or(false) { tracing::warn!("schedule for {wf_id} skipped: previous run still active"); continue; }
                let cfg = if rabbit || file || kafka || dbp {
                    match trigger_config(&state, &wf_id, &env, &t.config) { Ok(c) => c, Err(e) => { tracing::error!("{} for {wf_id}: {e}", t.type_id); continue } }
                } else { t.config.clone() };
                if dbp {
                    let st = state.clone();
                    let (wf_id2, doc2, env2, dep2) = (wf_id.clone(), doc.clone(), env.clone(), dep_id.clone());
                    slot.running = Some(tokio::spawn(async move { poll_db(st, cfg, wf_id2, doc2, version, env2, dep2).await }));
                    continue;
                }
                if kafka {
                    let st = state.clone();
                    let (wf_id2, doc2, env2, dep2) = (wf_id.clone(), doc.clone(), env.clone(), dep_id.clone());
                    slot.running = Some(tokio::spawn(async move { poll_kafka(st, cfg, wf_id2, doc2, version, env2, dep2).await }));
                    continue;
                }
                if file {
                    let st = state.clone();
                    let (wf_id2, doc2, env2) = (wf_id.clone(), doc.clone(), env.clone());
                    slot.running = Some(tokio::spawn(async move { poll_dir(st, cfg, wf_id2, doc2, version, env2).await }));
                    continue;
                }
                if rabbit {
                    let st = state.clone();
                    let (wf_id2, doc2, env2) = (wf_id.clone(), doc.clone(), env.clone());
                    slot.running = Some(tokio::spawn(async move { poll_queue(st, cfg, wf_id2, doc2, version, env2).await }));
                    continue;
                }
                match crate::request(&state, &wf_id, &doc, version, &env, "schedule", json!({"scheduled_at": now}), Default::default(), false) {
                    Ok(req) => { let s = state.engine.start(req); slot.running = Some(tokio::spawn(async move { let _ = s.handle.await; })); }
                    Err(_) => tracing::error!("schedule for {wf_id}: invalid workflow document"),
                }
            }
        }
    })
}

/// The settings a polling trigger runs with: the connection it names filled in, then `${…}` references
/// (variables, secrets and the connection's secret settings) resolved for the deployment's environment.
fn trigger_config(state: &AppState, wf_id: &str, env: &str, raw: &serde_json::Value) -> Result<serde_json::Value, String> {
    use aintegra_core::expr::{ExprCtx, Interp, Report};
    let (vars, globals, mut secrets) = crate::variables_for_env(state, wf_id, env);
    let mut cfg = raw.clone();
    { let g = state.db.inner.read().unwrap(); crate::connections::apply(&g.connections, &mut cfg, &mut secrets)?; }
    let ctx = ExprCtx { vars, globals, secrets: serde_json::to_value(&secrets).unwrap_or_default(), ..Default::default() };
    Interp::new(&ctx).resolve_value(&cfg, &mut Report::default()).map_err(|e| e.to_string())
}

/// Drain the queue: each message starts one execution (acked on receipt, so delivery is at-most-once).
async fn poll_queue(state: AppState, cfg: serde_json::Value, wf_id: String, doc: serde_json::Value, version: u32, env: String) {
    let (Some(url), Some(queue)) = (cfg["url"].as_str().map(String::from), cfg["queue"].as_str().map(String::from)) else { tracing::error!("trigger.rabbit for {wf_id}: `url` and `queue` are required"); return };
    for _ in 0..50 { // bounded per tick so one busy queue cannot starve the scheduler
        match aintegra_agents::rabbit::fetch_one(&url, &queue).await {
            Ok(Some(msg)) => match crate::request(&state, &wf_id, &doc, version, &env, "rabbitmq", msg, Default::default(), false) {
                Ok(req) => { let s = state.engine.start(req); let _ = s.handle.await; }
                Err(_) => return,
            },
            Ok(None) => return,
            Err(e) => { tracing::warn!("trigger.rabbit for {wf_id}: {}", e.message); return }
        }
    }
}

static DB_CURSORS: std::sync::OnceLock<std::sync::Mutex<HashMap<String, serde_json::Value>>> = std::sync::OnceLock::new();

/// `query` is a SELECT that uses `$1` for the last seen value of `cursor_column` (null on the first run) and orders by that
/// column. Each returned row starts one execution; the highest cursor value seen is remembered per deployment, in memory.
/// With `from: now` the first poll only records the current high-water mark and skips the existing rows.
async fn poll_db(state: AppState, cfg: serde_json::Value, wf_id: String, doc: serde_json::Value, version: u32, env: String, dep_id: String) {
    let (Some(url), Some(query), Some(col)) = (cfg["url"].as_str(), cfg["query"].as_str(), cfg["cursor_column"].as_str()) else { tracing::error!("trigger.db for {wf_id}: `url`, `query` and `cursor_column` are required"); return };
    let cursors = DB_CURSORS.get_or_init(Default::default);
    let known = cursors.lock().unwrap().get(&dep_id).cloned();
    let param = known.clone().unwrap_or(serde_json::Value::Null);
    match aintegra_agents::db::select_json(&url, query, &[param]).await {
        Ok(rows) => {
            if known.is_none() && cfg["from"].as_str() == Some("now") {
                if let Some(last) = rows.last().map(|r| r[col].clone()) { cursors.lock().unwrap().insert(dep_id, last); } else { cursors.lock().unwrap().insert(dep_id, serde_json::Value::Null); }
                return;
            }
            for r in rows {
                let cur = r[col].clone();
                if let Ok(req) = crate::request(&state, &wf_id, &doc, version, &env, "db", r, Default::default(), false) { let s = state.engine.start(req); let _ = s.handle.await; }
                if !cur.is_null() { cursors.lock().unwrap().insert(dep_id.clone(), cur); }
            }
        }
        Err(e) => tracing::warn!("trigger.db for {wf_id}: {}", e.message),
    }
}

static KAFKA_OFFSETS: std::sync::OnceLock<std::sync::Mutex<HashMap<String, i64>>> = std::sync::OnceLock::new();

/// One execution per record. Offsets are kept per deployment in memory: a new deployment starts at the end of the
/// log (or at the beginning with `from: earliest`), and a restart resumes the same way, so delivery is at-most-once.
async fn poll_kafka(state: AppState, cfg: serde_json::Value, wf_id: String, doc: serde_json::Value, version: u32, env: String, dep_id: String) {
    let (Some(brokers), Some(topic)) = (cfg["brokers"].as_str(), cfg["topic"].as_str()) else { tracing::error!("trigger.kafka for {wf_id}: `brokers` and `topic` are required"); return };
    let partition = cfg["partition"].as_i64().unwrap_or(0) as i32;
    let offsets = KAFKA_OFFSETS.get_or_init(Default::default);
    let known = offsets.lock().unwrap().get(&dep_id).copied();
    let start = known.or(if cfg["from"].as_str() == Some("earliest") { Some(0) } else { None });
    match aintegra_agents::kafka::poll(&cfg, brokers, topic, partition, start, 50).await {
        Ok((records, next)) => {
            offsets.lock().unwrap().insert(dep_id, next);
            for r in records {
                if let Ok(req) = crate::request(&state, &wf_id, &doc, version, &env, "kafka", r["value"].clone(), Default::default(), false) {
                    let s = state.engine.start(req); let _ = s.handle.await;
                }
            }
        }
        Err(e) => tracing::warn!("trigger.kafka for {wf_id}: {}", e.message),
    }
}

/// `*`-glob match on a file name (`*.csv`, `order-*.json`, `*`).
fn glob(pat: &str, name: &str) -> bool {
    let parts: Vec<&str> = pat.split('*').collect();
    if parts.len() == 1 { return pat == name; }
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || !name.ends_with(last) || name.len() < first.len() + last.len() { return false; }
    let mut at = first.len();
    let end = name.len() - last.len();
    for mid in &parts[1..parts.len() - 1] { match name[at..end].find(mid) { Some(i) => at += i + mid.len(), None => return false } }
    true
}

/// Each matching file is claimed by moving it into `processed_dir` (default `<dir>/.processed`) before the
/// execution starts, so a file is never run twice even if several nodes watch the same folder. `after: delete`
/// removes the claimed copy once the run ends. Body: `{name, path, size, content}` (text, or base64 when binary).
async fn poll_dir(state: AppState, cfg: serde_json::Value, wf_id: String, doc: serde_json::Value, version: u32, env: String) {
    use base64::Engine as _;
    let Some(dir) = cfg["dir"].as_str().map(std::path::PathBuf::from) else { tracing::error!("trigger.file for {wf_id}: `dir` is required"); return };
    let pat = cfg["pattern"].as_str().unwrap_or("*").to_string();
    let done = cfg["processed_dir"].as_str().map(std::path::PathBuf::from).unwrap_or_else(|| dir.join(".processed"));
    let delete = cfg["after"].as_str() == Some("delete");
    let Ok(rd) = std::fs::read_dir(&dir) else { tracing::warn!("trigger.file for {wf_id}: cannot read {}", dir.display()); return };
    let mut files: Vec<_> = rd.filter_map(|e| e.ok()).filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false) && e.file_name().to_str().map(|n| !n.starts_with('.') && glob(&pat, n)).unwrap_or(false)).collect();
    files.sort_by_key(|e| e.file_name());
    for f in files.into_iter().take(50) {
        let name = f.file_name().to_string_lossy().to_string();
        if f.metadata().map(|m| m.len() > 10 * 1024 * 1024).unwrap_or(true) { tracing::warn!("trigger.file: {name} skipped (over 10 MB)"); continue; }
        if std::fs::create_dir_all(&done).is_err() { return; }
        let claimed = done.join(format!("{}-{name}", chrono::Utc::now().timestamp_millis()));
        if std::fs::rename(f.path(), &claimed).is_err() { continue; } // someone else claimed it
        let Ok(bytes) = std::fs::read(&claimed) else { continue };
        let body = match String::from_utf8(bytes.clone()) { Ok(t) => json!({"name": name, "path": f.path().to_string_lossy(), "size": bytes.len(), "content": t, "encoding": "utf8"}),
            Err(_) => json!({"name": name, "path": f.path().to_string_lossy(), "size": bytes.len(), "content": base64::engine::general_purpose::STANDARD.encode(&bytes), "encoding": "base64"}) };
        match crate::request(&state, &wf_id, &doc, version, &env, "file", body, Default::default(), false) {
            Ok(req) => { let s = state.engine.start(req); let _ = s.handle.await; }
            Err(_) => return,
        }
        if delete { let _ = std::fs::remove_file(&claimed); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn globs() {
        assert!(glob("*.csv", "a.csv") && glob("*", "x") && glob("in-*.json", "in-7.json") && glob("a*b*c", "aXbYc"));
        assert!(!glob("*.csv", "a.txt") && !glob("in-*.json", "out-7.json") && !glob("a*b*c", "acb"));
    }
    #[test]
    fn plans_parse() {
        assert!(matches!(plan(&json!({"interval_ms": 500})), Some(Plan::Every(_))));
        assert!(matches!(plan(&json!({"cron": "*/5 * * * *"})), Some(Plan::Cron(_))));
        assert!(plan(&json!({"cron": "not a cron"})).is_none());
        let p = plan(&json!({"cron": "0 12 * * *"})).unwrap();
        let t = DateTime::parse_from_rfc3339("2026-01-01T10:00:00Z").unwrap().with_timezone(&Utc);
        assert_eq!(next_after(&p, t).unwrap().to_rfc3339(), "2026-01-01T12:00:00+00:00");
    }
}

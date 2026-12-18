//! Connections manager (BE-95): named endpoints and credentials that tasks reuse with `connection: "<name>"`.
//! Non-secret settings fill in what the task leaves out; secret settings reach the task as `${secret.…}` values,
//! so they are resolved at run time, masked in logs and never written into the workflow.
use crate::{db::*, ApiError, AppState, R};
use axum::{extract::{Path, State}, http::StatusCode, Json};
use chrono::Utc;
use serde_json::{json, Map, Value};
use std::{collections::HashMap, time::{Duration, Instant}};

const MASK: &str = aintegra_core::mask::MASK;

/// The API view: secret values are replaced by the mask; `used_by` lists the workflows whose draft refers to it.
fn view(c: &Connection, g: &Inner) -> Value {
    let mut o = serde_json::to_value(c).unwrap();
    o["secrets"] = Value::Object(c.secrets.iter().map(|(k, v)| (k.clone(), if v.is_null() || v == "" { Value::Null } else { json!(MASK) })).collect());
    o["used_by"] = json!(used_by(g, &c.name));
    o
}

fn used_by(g: &Inner, name: &str) -> Vec<Value> {
    g.order.iter().filter_map(|id| g.workflows.get(id)).filter(|w| {
        w.draft["nodes"].as_array().map(|ns| ns.iter().any(|n| n["config"]["connection"].as_str() == Some(name))).unwrap_or(false)
    }).map(|w| json!({"id": w.id, "name": w.name})).collect()
}

fn check_name(n: &str) -> Result<(), ApiError> {
    if n.trim().is_empty() { return Err(ApiError::bad("`name` is required")); }
    if n.contains("${") { return Err(ApiError::bad("`name` cannot contain an expression")); }
    Ok(())
}

pub async fn list(State(s): State<AppState>) -> Json<Value> {
    let g = s.db.inner.read().unwrap();
    Json(json!({"items": g.connections.iter().map(|c| view(c, &g)).collect::<Vec<_>>()}))
}

pub async fn get_one(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let g = s.db.inner.read().unwrap();
    let c = g.connections.iter().find(|c| c.id == id || c.name == id).ok_or_else(|| ApiError::not_found("connection"))?;
    Ok(Json(view(c, &g)))
}

pub async fn create(State(s): State<AppState>, Json(mut c): Json<Connection>) -> R<(StatusCode, Json<Value>)> {
    check_name(&c.name)?;
    let mut g = s.db.inner.write().unwrap();
    if g.connections.iter().any(|x| x.name == c.name) { return Err(ApiError::new(StatusCode::CONFLICT, "CONFLICT", "a connection with this name already exists")); }
    c.id = aintegra_core::new_id("conn");
    c.updated_at = Some(Utc::now());
    c.secrets.retain(|_, v| !(v.is_null() || v == MASK));
    if let Some(m) = &g.meta { m.connection(&c); }
    g.audit("connection.create", &c.name);
    let out = view(&c, &g);
    g.connections.push(c);
    Ok((StatusCode::CREATED, Json(out)))
}

/// Partial update. A secret sent as the mask (or left out) keeps its stored value; `null` removes it.
pub async fn update(State(s): State<AppState>, Path(id): Path<String>, Json(p): Json<Value>) -> R {
    let mut g = s.db.inner.write().unwrap();
    let idx = g.connections.iter().position(|c| c.id == id).ok_or_else(|| ApiError::not_found("connection"))?;
    if let Some(n) = p["name"].as_str() {
        check_name(n)?;
        if g.connections.iter().any(|x| x.name == n && x.id != id) { return Err(ApiError::new(StatusCode::CONFLICT, "CONFLICT", "a connection with this name already exists")); }
        // tasks refer to a connection by name: renaming one in use would break them
        let old = g.connections[idx].name.clone();
        let users = used_by(&g, &old);
        if n != old && !users.is_empty() {
            let names: Vec<&str> = users.iter().filter_map(|u| u["name"].as_str()).collect();
            return Err(ApiError::new(StatusCode::CONFLICT, "IN_USE", format!("connection `{old}` is used by {}: change those tasks before renaming it", names.join(", "))));
        }
    }
    let c = &mut g.connections[idx];
    if let Some(n) = p["name"].as_str() { c.name = n.into(); }
    if let Some(k) = p["kind"].as_str() { c.kind = k.into(); }
    if let Some(d) = p["description"].as_str() { c.description = d.into(); }
    if let Some(cfg) = p["config"].as_object() { c.config = cfg.clone(); }
    if let Some(sec) = p["secrets"].as_object() {
        for (k, v) in sec {
            match v {
                Value::Null => { c.secrets.remove(k); }
                v if v == MASK => {}
                v => { c.secrets.insert(k.clone(), v.clone()); }
            }
        }
    }
    c.updated_at = Some(Utc::now());
    let cc = c.clone();
    if let Some(m) = &g.meta { m.connection(&cc); }
    g.audit("connection.update", &cc.name);
    Ok(Json(view(&cc, &g)))
}

pub async fn delete(State(s): State<AppState>, Path(id): Path<String>) -> R<StatusCode> {
    let mut g = s.db.inner.write().unwrap();
    let c = g.connections.iter().find(|c| c.id == id).cloned().ok_or_else(|| ApiError::not_found("connection"))?;
    let users = used_by(&g, &c.name);
    if !users.is_empty() {
        let names: Vec<&str> = users.iter().filter_map(|u| u["name"].as_str()).collect();
        return Err(ApiError::new(StatusCode::CONFLICT, "IN_USE", format!("connection `{}` is used by {}", c.name, names.join(", "))));
    }
    g.connections.retain(|x| x.id != id);
    if let Some(m) = &g.meta { m.connection_deleted(&id); }
    g.audit("connection.delete", &c.name);
    Ok(StatusCode::NO_CONTENT)
}

/// Secret name a connection setting travels under, e.g. `conn_crm_api_headers_Authorization`.
fn secret_name(conn: &str, key: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect::<String>();
    format!("conn_{}_{}", clean(conn), clean(key))
}

/// Settings the task leaves out (or empty) come from the connection; nested objects such as `headers` merge.
fn fill(task: &mut Map<String, Value>, from: &Map<String, Value>) {
    for (k, v) in from {
        match (task.get_mut(k), v) {
            (Some(Value::Object(t)), Value::Object(f)) => fill(t, f),
            (Some(t), _) if !(t.is_null() || t == "") => {}
            _ => { task.insert(k.clone(), v.clone()); }
        }
    }
}

fn set_path(m: &mut Map<String, Value>, path: &str, v: Value) {
    let mut parts = path.split('.').peekable();
    let mut cur = m;
    while let Some(p) = parts.next() {
        if parts.peek().is_none() {
            if cur.get(p).map(|x| x.is_null() || x == "").unwrap_or(true) { cur.insert(p.to_string(), v); }
            return;
        }
        let next = cur.entry(p.to_string()).or_insert_with(|| json!({}));
        if !next.is_object() { return; }
        cur = next.as_object_mut().unwrap();
    }
}

/// Applies the connection a task names to its config. Secret values are added to `secrets` (so the run masks them)
/// and referenced from the config. A relative `url` (`/path`) is joined to the connection's `base_url`.
pub fn apply(conns: &[Connection], cfg: &mut Value, secrets: &mut HashMap<String, String>) -> Result<(), String> {
    let Some(name) = cfg.get("connection").and_then(|v| v.as_str()).filter(|n| !n.is_empty()).map(String::from) else { return Ok(()) };
    let c = conns.iter().find(|c| c.name == name || c.id == name).ok_or_else(|| format!("connection `{name}` not found"))?;
    let Some(m) = cfg.as_object_mut() else { return Ok(()) };
    if let (Some(base), Some(Value::String(u))) = (c.config.get("base_url").and_then(|v| v.as_str()), m.get("url")) {
        if u.starts_with('/') { let joined = format!("{}{}", base.trim_end_matches('/'), u); m.insert("url".into(), json!(joined)); }
    }
    fill(m, &c.config);
    for (k, v) in &c.secrets {
        if v.is_null() { continue; }
        let sn = secret_name(&c.name, k);
        secrets.insert(sn.clone(), v.as_str().map(String::from).unwrap_or_else(|| v.to_string()));
        set_path(m, k, json!(format!("${{secret.{sn}}}")));
    }
    Ok(())
}

/// Applies connections to every task of a workflow document.
pub fn apply_workflow(db: &Db, wf: &mut aintegra_engine::Workflow, secrets: &mut HashMap<String, String>) -> Result<(), String> {
    let g = db.inner.read().unwrap();
    for n in wf.nodes.iter_mut() {
        apply(&g.connections, &mut n.config, secrets).map_err(|e| format!("task `{}`: {e}", n.id))?;
    }
    Ok(())
}

/// Validation issues for tasks that name a connection that does not exist.
pub fn issues(db: &Db, doc: &Value) -> Vec<Value> {
    let g = db.inner.read().unwrap();
    doc["nodes"].as_array().map(|ns| ns.iter().filter_map(|n| {
        let name = n["config"]["connection"].as_str().filter(|x| !x.is_empty())?;
        (!g.connections.iter().any(|c| c.name == name || c.id == name))
            .then(|| json!({"level": "error", "node": n["id"], "message": format!("connection `{name}` does not exist")}))
    }).collect()).unwrap_or_default()
}

/// The connection's settings with secret values in place (for testing it, never returned to clients).
fn materialize(c: &Connection) -> Map<String, Value> {
    let mut m = c.config.clone();
    for (k, v) in &c.secrets { if !v.is_null() { set_path(&mut m, k, v.clone()); } }
    m
}

fn default_port(scheme: &str) -> u16 {
    match scheme {
        "postgres" | "postgresql" => 5432, "mysql" | "mariadb" => 3306, "mongodb" => 27017, "redis" => 6379, "rediss" => 6380,
        "amqp" => 5672, "amqps" => 5671, "ldap" => 389, "ldaps" => 636, "http" | "ws" => 80, "https" | "wss" | "grpc" | "grpcs" => 443,
        "sqlserver" => 1433, "oracle" => 1521, "ftp" | "ftps" => 21, "sftp" | "ssh" => 22, "smtp" => 25, "smtps" => 465,
        "kafka" => 9092, "stomp" => 61613, "smpp" => 2775, "db2" => 50000, _ => 0,
    }
}

/// host and port from a URL, including JDBC forms (`jdbc:sqlserver://h:1433;…`, `jdbc:oracle:thin:@//h:1521/svc`).
pub fn url_target(u: &str) -> Option<(String, u16)> {
    let u = u.trim().strip_prefix("jdbc:").unwrap_or(u.trim());
    let (scheme, rest) = if let Some(i) = u.find('@').filter(|_| u.starts_with("oracle:")) {
        ("oracle", u[i + 1..].trim_start_matches("//"))
    } else {
        let (s, r) = u.split_once("://")?;
        (s.split(['+', ':']).next().unwrap_or(s), r)
    };
    let authority = rest.split(['/', '?', ';', '#']).next()?;
    let hostport = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let hostport = hostport.split(',').next()?; // first host of a list
    let (host, port) = if let Some(r) = hostport.strip_prefix('[') {
        let (h, p) = r.split_once(']')?;
        (h.to_string(), p.trim_start_matches(':').parse().ok())
    } else {
        match hostport.rsplit_once(':') { Some((h, p)) => (h.to_string(), p.parse().ok()), None => (hostport.to_string(), None) }
    };
    if host.is_empty() { return None; }
    let port = port.unwrap_or_else(|| default_port(&scheme.to_ascii_lowercase()));
    (port != 0).then_some((host, port))
}

/// Where a connection points, for the reachability check.
pub fn target(kind: &str, m: &Map<String, Value>) -> Option<(String, u16)> {
    let s = |k: &str| m.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty());
    for k in ["url", "base_url", "endpoint"] { if let Some(t) = s(k).and_then(url_target) { return Some(t); } }
    let brokers = match m.get("brokers") { Some(Value::String(b)) => b.split(',').next().map(String::from), Some(Value::Array(a)) => a.first().and_then(|v| v.as_str()).map(String::from), _ => None };
    if let Some(b) = brokers {
        let b = b.trim();
        return Some(match b.rsplit_once(':') { Some((h, p)) => (h.to_string(), p.parse().unwrap_or(9092)), None => (b.to_string(), 9092) });
    }
    let host = s("host")?;
    let port = m.get("port").and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|x| x.parse().ok()))).map(|p| p as u16).unwrap_or_else(|| match kind {
        "smtp" => if m.get("tls").and_then(|v| v.as_str()) == Some("implicit") { 465 } else { 25 },
        "sftp" => 22, "ftp" => if s("protocol") == Some("sftp") { 22 } else { 21 },
        "jms" => 61613, "smpp" => 2775, "ldap" => 389, _ => 0,
    });
    (port != 0).then(|| (host.to_string(), port))
}

/// "Test connection": a real call where the connector has a cheap one (SELECT 1, PING, an HTTP request),
/// otherwise a TCP connection to the host and port the settings point at.
pub async fn test(State(s): State<AppState>, Path(id): Path<String>) -> R {
    let c = s.db.inner.read().unwrap().connections.iter().find(|c| c.id == id || c.name == id).cloned().ok_or_else(|| ApiError::not_found("connection"))?;
    let m = materialize(&c);
    let t0 = Instant::now();
    let probe: Option<(&str, Value)> = match c.kind.as_str() {
        "postgres" => Some(("db.postgres", json!({"query": "SELECT 1 AS ok"}))),
        "mysql" => Some(("db.mysql", json!({"query": "SELECT 1 AS ok"}))),
        "redis" => Some(("redis", json!({"command": "PING"}))),
        "http" if m.get("url").or_else(|| m.get("base_url")).is_some() => Some(("http.request", json!({"method": "GET", "url": m.get("url").or_else(|| m.get("base_url")).cloned()}))),
        _ => None,
    };
    let result: Result<String, String> = match probe.and_then(|(t, extra)| s.engine.registry.get(t).map(|a| (a, extra))) {
        Some((agent, extra)) => {
            let mut cfg = m.clone();
            if let Value::Object(e) = extra { for (k, v) in e { cfg.insert(k, v); } }
            let ctx = aintegra_agent_sdk::AgentCtx { task_id: "connection-test".into(), attempt: 1, config: Value::Object(cfg), vars: json!({}), props: json!({}), scope: json!({}),
                log: std::sync::Arc::new(aintegra_agent_sdk::NullSink), script: s.engine.script.clone(), tools: None };
            match tokio::time::timeout(Duration::from_secs(10), agent.execute(&ctx, aintegra_core::Envelope::new("connection-test", Value::Null))).await {
                Err(_) => Err("no answer within 10 s".into()),
                Ok(Err(e)) => Err(format!("{}: {}", e.code, e.message)),
                Ok(Ok(out)) => Ok(match out.attributes.get("http").and_then(|h| h.get("status")) { Some(st) => format!("the server answered with HTTP {st}"), None => format!("{} answered", agent.descriptor().label) }),
            }
        }
        None => match target(&c.kind, &m) {
            None => Err("nothing to test: set a url, host or brokers".into()),
            Some((h, p)) => match tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect((h.as_str(), p))).await {
                Ok(Ok(_)) => Ok(format!("{h}:{p} accepts connections")),
                Ok(Err(e)) => Err(format!("{h}:{p}: {e}")),
                Err(_) => Err(format!("{h}:{p}: no answer within 5 s")),
            },
        },
    };
    // the message may echo settings back: never let a secret through
    let mut masker = aintegra_core::mask::Masker::new();
    masker.extend(c.secrets.values().filter_map(|v| v.as_str().map(String::from)));
    let ms = t0.elapsed().as_millis() as u64;
    s.db.inner.write().unwrap().audit("connection.test", &c.name);
    Ok(Json(match result {
        Ok(msg) => json!({"ok": true, "message": masker.mask_str(&msg), "ms": ms}),
        Err(msg) => json!({"ok": false, "message": masker.mask_str(&msg), "ms": ms}),
    }))
}

/// For GitOps: connections without their secret values (which must be entered on the target server).
pub fn export(db: &Db) -> Value {
    let g = db.inner.read().unwrap();
    json!(g.connections.iter().map(|c| json!({"name": c.name, "kind": c.kind, "description": c.description, "config": c.config,
        "secrets": c.secrets.keys().map(|k| (k.clone(), Value::Null)).collect::<Map<_, _>>()})).collect::<Vec<_>>())
}

/// Upsert by name; stored secret values are kept, missing ones are reported.
pub fn import(db: &Db, list: &[Value]) -> Value {
    let mut g = db.inner.write().unwrap();
    let (mut created, mut updated, mut missing) = (0, 0, vec![]);
    for e in list {
        let Some(name) = e["name"].as_str().filter(|n| !n.trim().is_empty()) else { continue };
        let cfg = e["config"].as_object().cloned().unwrap_or_default();
        let keys: Vec<String> = e["secrets"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
        let c = if let Some(c) = g.connections.iter_mut().find(|c| c.name == name) {
            c.config = cfg; if let Some(k) = e["kind"].as_str() { c.kind = k.into(); } if let Some(d) = e["description"].as_str() { c.description = d.into(); }
            c.updated_at = Some(Utc::now()); updated += 1; c.clone()
        } else {
            let c = Connection { id: aintegra_core::new_id("conn"), name: name.into(), kind: e["kind"].as_str().unwrap_or("generic").into(), description: e["description"].as_str().unwrap_or("").into(),
                                 config: cfg, secrets: Map::new(), updated_at: Some(Utc::now()) };
            g.connections.push(c.clone()); created += 1; c
        };
        for k in keys { if !c.secrets.contains_key(&k) { missing.push(json!({"connection": name, "secret": k})); } }
        if let Some(m) = &g.meta { m.connection(&c); }
    }
    g.audit("connection.import", &format!("{created} created, {updated} updated"));
    json!({"created": created, "updated": updated, "secrets_to_enter": missing})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets_from_urls_and_hosts() {
        assert_eq!(url_target("postgres://u:p@db.local/app"), Some(("db.local".into(), 5432)));
        assert_eq!(url_target("jdbc:sqlserver://sql:1444;databaseName=x"), Some(("sql".into(), 1444)));
        assert_eq!(url_target("jdbc:oracle:thin:@//ora:1522/FREEPDB1"), Some(("ora".into(), 1522)));
        assert_eq!(url_target("https://api.example.com/v1"), Some(("api.example.com".into(), 443)));
        assert_eq!(url_target("mongodb://a:1,b:2/db"), Some(("a".into(), 1)));
        assert_eq!(url_target("amqp://[::1]:5673/%2f"), Some(("::1".into(), 5673)));
        let m = json!({"host": "mail", "tls": "implicit"}).as_object().unwrap().clone();
        assert_eq!(target("smtp", &m), Some(("mail".into(), 465)));
        let m = json!({"brokers": "k1:19092,k2:19092"}).as_object().unwrap().clone();
        assert_eq!(target("kafka", &m), Some(("k1".into(), 19092)));
    }

    #[test]
    fn apply_fills_settings_and_references_secrets() {
        let c = Connection { id: "c1".into(), name: "crm".into(), kind: "http".into(), description: String::new(),
            config: json!({"base_url": "https://crm.example.com/api/", "headers": {"accept": "application/json"}, "timeout_ms": 5000}).as_object().unwrap().clone(),
            secrets: json!({"headers.Authorization": "Bearer t0k"}).as_object().unwrap().clone(), updated_at: None };
        let mut cfg = json!({"connection": "crm", "url": "/customers", "headers": {"x-trace": "1"}, "timeout_ms": 100});
        let mut secrets = HashMap::new();
        apply(&[c], &mut cfg, &mut secrets).unwrap();
        assert_eq!(cfg["url"], "https://crm.example.com/api/customers");
        assert_eq!(cfg["timeout_ms"], 100, "the task's own setting wins");
        assert_eq!(cfg["headers"]["accept"], "application/json");
        assert_eq!(cfg["headers"]["x-trace"], "1");
        assert_eq!(cfg["headers"]["Authorization"], "${secret.conn_crm_headers_Authorization}");
        assert_eq!(secrets["conn_crm_headers_Authorization"], "Bearer t0k");
        assert!(apply(&[], &mut json!({"connection": "nope"}), &mut secrets).is_err());
    }
}

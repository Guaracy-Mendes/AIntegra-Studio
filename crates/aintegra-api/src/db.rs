//! In-memory metadata store (workflows + immutable versions, variables, deployments, audit).
//! The Postgres implementation arrives with the persistence phase; handlers only use this API.
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::{Arc, RwLock}};

#[derive(Debug, Clone, Serialize)]
pub struct Version { pub version: u32, pub hash: String, pub published_at: DateTime<Utc>, pub note: String, pub doc: Value }

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowRec {
    pub id: String, pub name: String, pub description: String,
    pub draft: Value, pub updated_at: DateTime<Utc>, pub versions: Vec<Version>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Variable {
    #[serde(default)] pub id: String, pub name: String,
    /// `global`, `env:<name>` or a workflow id (local variable).
    #[serde(default = "global_scope")] pub scope: String, #[serde(default)] pub secure: bool,
    #[serde(default)] pub description: String,
    pub value: Value,
    #[serde(default)] pub updated_at: Option<DateTime<Utc>>,
}

/// Reusable endpoint and credentials for a connector (BE-95). Tasks use it with `connection: "<name>"`:
/// `config` fills in task settings the task leaves out, and each `secrets` entry (a key or a dotted path such as
/// `headers.Authorization`) reaches the task as a masked `${secret.…}` value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Connection {
    #[serde(default)] pub id: String,
    pub name: String,
    /// postgres, mysql, jdbc, mongodb, redis, rabbitmq, kafka, http, sftp, ftp, smtp, ldap, jms, smpp, llm, aws or generic.
    #[serde(default = "generic")] pub kind: String,
    #[serde(default)] pub description: String,
    #[serde(default)] pub config: Map<String, Value>,
    #[serde(default)] pub secrets: Map<String, Value>,
    #[serde(default)] pub updated_at: Option<DateTime<Utc>>,
}
fn generic() -> String { "generic".into() }

#[derive(Debug, Clone, Serialize)]
pub struct Deployment { pub id: String, pub workflow_id: String, pub version: u32, pub env: String, pub status: String, pub deployed_at: DateTime<Utc>, pub route_bundle_hash: String }

#[derive(Debug, Clone, Serialize)]
pub struct Audit { pub ts: DateTime<Utc>, pub action: String, pub target: String, pub actor: String }

#[derive(Debug, Clone, Serialize)]
pub struct CatVersion { pub version: u32, pub uploaded_at: DateTime<Utc>, pub hash: String, pub catalog: aintegra_catalog::Catalog }

/// Durability hook for metadata; called with the lock held, so implementations must not block.
pub trait MetaStore: Send + Sync {
    fn workflow(&self, w: &WorkflowRec);
    fn workflow_deleted(&self, id: &str);
    fn variable(&self, v: &Variable);
    fn variable_deleted(&self, id: &str);
    /// Rows to upsert in order (superseded rows first, so the one-active-per-env index holds).
    fn deployments(&self, d: &[Deployment]);
    fn audit(&self, a: &Audit);
    fn catalog(&self, id: &str, v: &CatVersion);
    fn connection(&self, _c: &Connection) {}
    fn connection_deleted(&self, _id: &str) {}
}

#[derive(Default)]
pub struct Inner {
    pub meta: Option<Arc<dyn MetaStore>>,
    pub catalogs: Vec<(String, Vec<CatVersion>)>,
    pub order: Vec<String>,
    pub workflows: HashMap<String, WorkflowRec>,
    pub variables: Vec<Variable>,
    pub connections: Vec<Connection>,
    pub deployments: Vec<Deployment>,
    pub audit: Vec<Audit>,
}

tokio::task_local! {
    /// Who is making the current request (set by the auth middleware).
    pub static ACTOR: String;
}

#[derive(Default)]
pub struct Db { pub inner: RwLock<Inner> }

/// Key-sorted JSON so the hash does not depend on map order.
pub fn canonical(v: &Value) -> Value {
    match v {
        Value::Object(m) => { let mut keys: Vec<_> = m.keys().collect(); keys.sort(); let mut o = Map::new(); for k in keys { o.insert(k.clone(), canonical(&m[k])); } Value::Object(o) }
        Value::Array(a) => Value::Array(a.iter().map(canonical).collect()),
        o => o.clone(),
    }
}

pub fn content_hash(v: &Value) -> String {
    let mut h = Sha256::new();
    h.update(serde_json::to_vec(&canonical(v)).unwrap_or_default());
    format!("sha256:{}", &hex::encode(h.finalize())[..16])
}

impl Inner {
    pub fn audit(&mut self, action: &str, target: &str) {
        let actor = ACTOR.try_with(|a| a.clone()).unwrap_or_else(|_| "local-admin".into());
        let a = Audit { ts: Utc::now(), action: action.into(), target: target.into(), actor };
        if let Some(m) = &self.meta { m.audit(&a); }
        self.audit.push(a);
    }
}

fn by_id(doc: &Value, key: &str) -> HashMap<String, Value> {
    doc.get(key).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|n| n.get("id").and_then(|i| i.as_str()).map(|i| (i.to_string(), n.clone()))).collect()).unwrap_or_default()
}

/// Structural diff between two workflow documents.
pub fn diff(a: &Value, b: &Value) -> Value {
    let (na, nb) = (by_id(a, "nodes"), by_id(b, "nodes"));
    let mut added: Vec<_> = nb.keys().filter(|k| !na.contains_key(*k)).cloned().collect();
    let mut removed: Vec<_> = na.keys().filter(|k| !nb.contains_key(*k)).cloned().collect();
    let mut changed: Vec<_> = nb.iter().filter(|(k, v)| na.get(*k).map(|o| canonical(o) != canonical(v)).unwrap_or(false)).map(|(k, _)| k.clone()).collect();
    added.sort(); removed.sort(); changed.sort();
    let edge_key = |e: &Value| serde_json::to_string(&canonical(e)).unwrap_or_default();
    let ea: Vec<String> = a.get("edges").and_then(|v| v.as_array()).map(|v| v.iter().map(edge_key).collect()).unwrap_or_default();
    let eb: Vec<String> = b.get("edges").and_then(|v| v.as_array()).map(|v| v.iter().map(edge_key).collect()).unwrap_or_default();
    json!({
        "nodes": {"added": added, "removed": removed, "changed": changed},
        "edges": {"added": eb.iter().filter(|e| !ea.contains(e)).collect::<Vec<_>>(), "removed": ea.iter().filter(|e| !eb.contains(e)).collect::<Vec<_>>()},
        "properties_changed": canonical(a.get("properties").unwrap_or(&Value::Null)) != canonical(b.get("properties").unwrap_or(&Value::Null)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hash_ignores_key_order() {
        assert_eq!(content_hash(&json!({"a":1,"b":[{"x":1,"y":2}]})), content_hash(&json!({"b":[{"y":2,"x":1}],"a":1})));
        assert_ne!(content_hash(&json!({"a":1})), content_hash(&json!({"a":2})));
    }
    #[test]
    fn diff_finds_node_changes() {
        let a = json!({"nodes":[{"id":"a","config":{"x":1}},{"id":"b"}],"edges":[["a","b"]]});
        let b = json!({"nodes":[{"id":"a","config":{"x":2}},{"id":"c"}],"edges":[["a","c"]]});
        let d = diff(&a, &b);
        assert_eq!(d["nodes"]["added"], json!(["c"]));
        assert_eq!(d["nodes"]["removed"], json!(["b"]));
        assert_eq!(d["nodes"]["changed"], json!(["a"]));
    }
}

pub fn slug(s: &str) -> String {
    let t: String = s.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    t.split('-').filter(|x| !x.is_empty()).collect::<Vec<_>>().join("-")
}

impl aintegra_catalog::CatalogLookup for Db {
    fn lookup(&self, catalog: &str, version: Option<&str>) -> Option<aintegra_catalog::Catalog> {
        let g = self.inner.read().unwrap();
        let (_, vs) = g.catalogs.iter().find(|(id, vs)| id == catalog || vs.last().map(|v| v.catalog.title == catalog).unwrap_or(false))?;
        match version.filter(|v| !v.is_empty() && *v != "latest") {
            None => vs.last().map(|v| v.catalog.clone()),
            Some(v) => { let n: u32 = v.trim_start_matches('v').parse().ok()?; vs.iter().find(|x| x.version == n).map(|x| x.catalog.clone()) }
        }
    }
}

fn global_scope() -> String { "global".into() }

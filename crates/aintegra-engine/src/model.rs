//! Workflow design document (PRD §9). Stored as JSON; YAML is only a view.
use aintegra_agent_sdk::Registry;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub const CONTROL_TYPES: &[&str] = &["flow.decision", "flow.loop", "flow.split", "flow.try", "flow.parallel", "flow.subflow"];
/// Containers whose children run as a sub-graph.
pub const CONTAINER_TYPES: &[&str] = &["flow.loop", "flow.split", "flow.try", "flow.parallel"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode { #[default] Sync, Async }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryPolicy {
    #[serde(default = "one")] pub max_attempts: u32,
    #[serde(default)] pub backoff_ms: u64,
    /// `fixed` (default) or `exponential`.
    #[serde(default)] pub backoff: Option<String>,
}
fn one() -> u32 { 1 }

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MockCfg {
    #[serde(default)] pub enabled: bool,
    #[serde(default)] pub data: Value,
}

/// Circuit breaker for a task: after `threshold` consecutive failed runs the task fails fast with
/// `CIRCUIT_OPEN` for `cooldown_ms`, then one call is let through again.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CircuitCfg {
    #[serde(default = "five")] pub threshold: u32,
    #[serde(default = "thirty_s")] pub cooldown_ms: u64,
}
fn five() -> u32 { 5 }
fn thirty_s() -> u64 { 30_000 }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    #[serde(rename = "type")]
    pub type_id: String,
    #[serde(default)] pub label: String,
    #[serde(default, alias = "cfg")] pub config: Value,
    /// Container nodes (loop, try, parallel): ids of the nodes inside.
    #[serde(default)] pub children: Vec<String>,
    /// For children of `flow.try`: `try` (default), `catch` or `finally`.
    #[serde(default)] pub lane: Option<String>,
    #[serde(default)] pub retry: Option<RetryPolicy>,
    #[serde(default)] pub timeout_ms: Option<u64>,
    #[serde(default)] pub mock: Option<MockCfg>,
    #[serde(default)] pub circuit: Option<CircuitCfg>,
    /// Optional JSON Schemas: when present, the task input / output is validated against them.
    #[serde(default)] pub input_schema: Option<Value>,
    #[serde(default)] pub output_schema: Option<Value>,
    /// property name → `$.body.x` path or `${…}` expression evaluated on the task output.
    #[serde(default, rename = "mapToProperties")] pub map_to_properties: Map<String, Value>,
    /// Layout position and anything else the designer wants to keep (ignored by the engine).
    #[serde(default, flatten)] pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum EdgeRepr {
    Obj { from: String, to: String, #[serde(default)] label: Option<String>, #[serde(default)] kind: Option<String> },
    Arr(Vec<String>),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(from = "EdgeRepr")]
pub struct Edge { pub from: String, pub to: String, pub label: Option<String>, pub kind: Option<String> }

impl From<EdgeRepr> for Edge {
    fn from(r: EdgeRepr) -> Self {
        match r {
            EdgeRepr::Obj { from, to, label, kind } => Edge { from, to, label, kind },
            EdgeRepr::Arr(v) => Edge {
                from: v.first().cloned().unwrap_or_default(), to: v.get(1).cloned().unwrap_or_default(),
                label: v.get(2).filter(|s| !s.is_empty()).cloned(), kind: v.get(3).cloned(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Workflow {
    #[serde(default)] pub id: String,
    #[serde(default)] pub name: String,
    #[serde(default)] pub mode: Mode,
    #[serde(default)] pub properties: Map<String, Value>,
    pub nodes: Vec<Node>,
    #[serde(default)] pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue { pub level: &'static str, pub node: Option<String>, pub message: String }

impl Workflow {
    pub fn node(&self, id: &str) -> Option<&Node> { self.nodes.iter().find(|n| n.id == id) }

    pub fn container_of(&self, id: &str) -> Option<&Node> { self.nodes.iter().find(|n| n.children.iter().any(|c| c == id)) }

    /// Ids of nodes that live directly in the top-level scope.
    pub fn root_scope(&self) -> Vec<String> {
        self.nodes.iter().filter(|n| self.container_of(&n.id).is_none()).map(|n| n.id.clone()).collect()
    }

    fn ancestors(&self, id: &str) -> Vec<String> {
        let mut v = vec![id.to_string()];
        let mut cur = id.to_string();
        while let Some(c) = self.container_of(&cur) { v.push(c.id.clone()); cur = c.id.clone(); }
        v
    }

    /// Edges lifted to the scope that contains both endpoints (a designer may draw `d1 → k1` where
    /// `k1` sits inside a try container; the engine treats it as `d1 → try1`).
    pub fn scoped_edges(&self) -> Vec<Edge> {
        self.edges.iter().filter_map(|e| {
            let (aa, ba) = (self.ancestors(&e.from), self.ancestors(&e.to));
            // lowest common container
            let common = aa.iter().skip(1).find(|x| ba.contains(x)).cloned();
            let lift = |chain: &Vec<String>| -> Option<String> {
                match &common {
                    Some(c) => { let i = chain.iter().position(|x| x == c)?; if i == 0 { None } else { Some(chain[i - 1].clone()) } }
                    None => chain.last().cloned(),
                }
            };
            let (f, t) = (lift(&aa)?, lift(&ba)?);
            if f == t { return None; }
            Some(Edge { from: f, to: t, label: e.label.clone(), kind: e.kind.clone() })
        }).collect()
    }

    pub fn validate(&self, reg: &Registry) -> Vec<Issue> {
        let mut out = vec![];
        let mut seen = HashSet::new();
        let issue = |level, node: Option<&str>, m: String| Issue { level, node: node.map(String::from), message: m };
        for n in &self.nodes {
            if !seen.insert(&n.id) { out.push(issue("error", Some(&n.id), "duplicate node id".into())); }
            let known = CONTROL_TYPES.contains(&n.type_id.as_str()) || reg.get(&n.type_id).is_some();
            if !known { out.push(issue("error", Some(&n.id), format!("agent type `{}` is not available (not implemented)", n.type_id))); }
            for (k, sc) in [("input_schema", &n.input_schema), ("output_schema", &n.output_schema)] {
                if let Some(sc) = sc { if let Err(e) = jsonschema::validator_for(sc) { out.push(issue("error", Some(&n.id), format!("{k} is not a valid JSON Schema: {e}"))); } }
            }
            if let Some(a) = reg.get(&n.type_id) { if let Err(es) = a.validate(&n.config) { for e in es { out.push(issue("error", Some(&n.id), e)); } } }
            if n.type_id == "flow.subflow" && n.config.get("workflow").and_then(|v| v.as_str()).unwrap_or("").is_empty() { out.push(issue("error", Some(&n.id), "`workflow` (id or name of the workflow to call) is required".into())); }
            if n.type_id == "flow.subflow" && n.config.get("workflow").and_then(|v| v.as_str()) == Some(self.id.as_str()) && !self.id.is_empty() { out.push(issue("warning", Some(&n.id), "the workflow calls itself; recursion stops at depth 8".into())); }
            for c in &n.children { if self.node(c).is_none() { out.push(issue("error", Some(&n.id), format!("child `{c}` does not exist"))); } }
            if matches!(n.type_id.as_str(), "flow.loop" | "flow.split" | "flow.try") && n.children.is_empty() && n.config.get("while").is_none() { out.push(issue("warning", Some(&n.id), "container has no children".into())); }
        }
        let ids: HashSet<&String> = self.nodes.iter().map(|n| &n.id).collect();
        for e in &self.edges { if !ids.contains(&e.from) || !ids.contains(&e.to) { out.push(issue("error", None, format!("edge {} → {} references an unknown node", e.from, e.to))); } }
        if self.nodes.is_empty() { out.push(issue("error", None, "workflow has no nodes".into())); }
        else if self.entry(&self.root_scope(), &self.scoped_edges()).is_none() { out.push(issue("error", None, "no entry node (every node has an incoming edge)".into())); }
        out
    }

    /// First node of a scope: no incoming edge from inside the scope.
    pub fn entry(&self, scope: &[String], edges: &[Edge]) -> Option<String> {
        let inc: HashSet<&String> = edges.iter().filter(|e| scope.contains(&e.from) && scope.contains(&e.to) && !is_side(e)).map(|e| &e.to).collect();
        scope.iter().find(|id| !inc.contains(id)).cloned()
    }

    pub fn trigger(&self) -> Option<&Node> { self.nodes.iter().find(|n| n.type_id.starts_with("trigger.") && self.container_of(&n.id).is_none()) }

    pub fn by_id(&self) -> HashMap<&str, &Node> { self.nodes.iter().map(|n| (n.id.as_str(), n)).collect() }
}

/// `err` / `fin` edges are visual hints in the designer; lanes define the semantics.
pub fn is_side(e: &Edge) -> bool { matches!(e.kind.as_deref(), Some("err") | Some("fin")) }

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_designer_style_edges_and_cfg_alias() {
        let w: Workflow = serde_json::from_value(json!({
            "nodes": [{"id": "a", "type": "trigger.manual", "cfg": {"x": 1}}, {"id": "b", "type": "flow.respond"}],
            "edges": [["a", "b", "yes"], {"from": "b", "to": "a", "kind": "err"}]
        })).unwrap();
        assert_eq!(w.nodes[0].config["x"], 1);
        assert_eq!(w.edges[0].label.as_deref(), Some("yes"));
        assert_eq!(w.edges[1].kind.as_deref(), Some("err"));
    }

    #[test]
    fn lifts_edges_into_containers() {
        let w: Workflow = serde_json::from_value(json!({
            "nodes": [{"id": "d", "type": "flow.decision"}, {"id": "t", "type": "flow.try", "children": ["k"]}, {"id": "k", "type": "flow.delay"}],
            "edges": [["d", "k", "true"]]
        })).unwrap();
        let e = w.scoped_edges();
        assert_eq!((e[0].from.as_str(), e[0].to.as_str()), ("d", "t"));
        assert_eq!(w.root_scope(), vec!["d", "t"]);
    }
}

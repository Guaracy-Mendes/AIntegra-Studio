//! In-memory run store (executions + consolidated task runs). Persistence arrives with the Postgres
//! implementation of the same API; the engine only talks to this type.
use aintegra_core::ErrorShape;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, sync::RwLock};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ExecStatus { Running, Succeeded, Failed, Cancelled }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus { Queued, Running, Succeeded, Failed, Skipped }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Execution {
    pub id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub version: u32,
    pub env: String,
    pub trigger: String,
    pub status: ExecStatus,
    pub mode: String,
    pub correlation_id: String,
    pub uses_mocks: bool,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    pub input: Value,
    pub output: Option<Value>,
    pub error: Option<ErrorShape>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskRun {
    pub id: String,
    pub execution_id: String,
    pub parent_id: Option<String>,
    pub node_id: String,
    pub label: String,
    pub agent_type: String,
    pub iteration: Option<usize>,
    pub status: TaskStatus,
    pub attempt: u32,
    pub is_mock: bool,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
    pub duration_ms: Option<u64>,
    /// Offset from execution start, used by the playback timeline.
    pub offset_ms: Option<u64>,
    pub input: Option<Value>,
    pub output: Option<Value>,
    pub error: Option<ErrorShape>,
}

#[derive(Default)]
struct Inner { order: Vec<String>, execs: HashMap<String, Execution>, tasks: HashMap<String, Vec<TaskRun>> }

#[derive(Default)]
pub struct RunStore { inner: RwLock<Inner> }

impl RunStore {
    pub fn new() -> Self { Self::default() }
    pub fn put_exec(&self, e: Execution) { let mut g = self.inner.write().unwrap(); if !g.execs.contains_key(&e.id) { g.order.push(e.id.clone()); } g.execs.insert(e.id.clone(), e); }
    pub fn update_exec(&self, id: &str, f: impl FnOnce(&mut Execution)) -> Option<Execution> {
        let mut g = self.inner.write().unwrap(); let e = g.execs.get_mut(id)?; f(e); Some(e.clone())
    }
    pub fn get_exec(&self, id: &str) -> Option<Execution> { self.inner.read().unwrap().execs.get(id).cloned() }
    /// Newest first.
    pub fn list_execs(&self, f: impl Fn(&Execution) -> bool, limit: usize) -> Vec<Execution> {
        let g = self.inner.read().unwrap();
        g.order.iter().rev().filter_map(|id| g.execs.get(id)).filter(|e| f(e)).take(limit).cloned().collect()
    }
    pub fn put_task(&self, t: TaskRun) { self.inner.write().unwrap().tasks.entry(t.execution_id.clone()).or_default().push(t); }
    pub fn update_task(&self, exec_id: &str, id: &str, f: impl FnOnce(&mut TaskRun)) {
        if let Some(t) = self.inner.write().unwrap().tasks.get_mut(exec_id).and_then(|v| v.iter_mut().find(|t| t.id == id)) { f(t); }
    }
    pub fn tasks(&self, exec_id: &str) -> Vec<TaskRun> { self.inner.read().unwrap().tasks.get(exec_id).cloned().unwrap_or_default() }
}

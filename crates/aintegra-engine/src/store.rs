//! In-memory run store (executions + consolidated task runs). Persistence arrives with the Postgres
//! implementation of the same API; the engine only talks to this type.
use aintegra_core::ErrorShape;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::HashMap, sync::{Arc, RwLock}};

/// Durability hook: called (non-blocking) with the latest state after every change.
pub trait Persist: Send + Sync {
    fn exec(&self, e: &Execution);
    fn task(&self, t: &TaskRun);
    fn event(&self, e: &aintegra_core::ExecEvent);
    /// Executions removed by retention (tasks and events go with them).
    fn purge(&self, _ids: &[String]) {}
    /// Latest checkpoint of an execution (`None`: delete it). Holds unmasked data: store it encrypted.
    fn checkpoint(&self, _execution_id: &str, _data: Option<&Value>) {}
}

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
struct Inner { order: Vec<String>, execs: HashMap<String, Execution>, tasks: HashMap<String, Vec<TaskRun>>, checkpoints: HashMap<String, Value> }

#[derive(Default)]
pub struct RunStore { inner: RwLock<Inner>, persist: RwLock<Option<Arc<dyn Persist>>> }

impl RunStore {
    pub fn new() -> Self { Self::default() }
    pub fn set_persist(&self, p: Arc<dyn Persist>) { *self.persist.write().unwrap() = Some(p); }
    fn p(&self) -> Option<Arc<dyn Persist>> { self.persist.read().unwrap().clone() }
    /// Load previously persisted state without writing it back.
    pub fn restore(&self, e: Execution, tasks: Vec<TaskRun>) { let id = e.id.clone(); let mut g = self.inner.write().unwrap(); g.order.push(id.clone()); g.execs.insert(id.clone(), e); g.tasks.insert(id, tasks); }
    pub fn put_exec(&self, e: Execution) { if let Some(p) = self.p() { p.exec(&e); } let mut g = self.inner.write().unwrap(); if !g.execs.contains_key(&e.id) { g.order.push(e.id.clone()); } g.execs.insert(e.id.clone(), e); }
    pub fn update_exec(&self, id: &str, f: impl FnOnce(&mut Execution)) -> Option<Execution> {
        let r = { let mut g = self.inner.write().unwrap(); let e = g.execs.get_mut(id)?; f(e); e.clone() }; if let Some(p) = self.p() { p.exec(&r); } Some(r)
    }
    pub fn get_exec(&self, id: &str) -> Option<Execution> { self.inner.read().unwrap().execs.get(id).cloned() }
    pub fn save_checkpoint(&self, id: &str, cp: Value) { if let Some(p) = self.p() { p.checkpoint(id, Some(&cp)); } self.inner.write().unwrap().checkpoints.insert(id.to_string(), cp); }
    pub fn drop_checkpoint(&self, id: &str) { if self.inner.write().unwrap().checkpoints.remove(id).is_some() { if let Some(p) = self.p() { p.checkpoint(id, None); } } }
    /// Load a stored checkpoint without writing it back.
    pub fn restore_checkpoint(&self, id: &str, cp: Value) { self.inner.write().unwrap().checkpoints.insert(id.to_string(), cp); }
    /// Where a failed, cancelled or interrupted execution can continue from.
    pub fn checkpoint(&self, id: &str) -> Option<Value> { self.inner.read().unwrap().checkpoints.get(id).cloned() }
    /// Newest first.
    pub fn list_execs(&self, f: impl Fn(&Execution) -> bool, limit: usize) -> Vec<Execution> {
        let g = self.inner.read().unwrap();
        g.order.iter().rev().filter_map(|id| g.execs.get(id)).filter(|e| f(e)).take(limit).cloned().collect()
    }
    /// Remove finished executions that ended before `cutoff`; returns their ids.
    pub fn purge_finished_before(&self, cutoff: DateTime<Utc>) -> Vec<String> {
        let ids: Vec<String> = {
            let mut g = self.inner.write().unwrap();
            let old: Vec<String> = g.execs.values().filter(|e| e.status != ExecStatus::Running && e.ended_at.map(|t| t < cutoff).unwrap_or(false)).map(|e| e.id.clone()).collect();
            for id in &old { g.execs.remove(id); g.tasks.remove(id); g.checkpoints.remove(id); }
            g.order.retain(|i| !old.contains(i));
            old
        };
        if !ids.is_empty() { if let Some(p) = self.p() { p.purge(&ids); } }
        ids
    }
    /// Erase one finished execution with its tasks (right-to-erasure). Running executions are refused.
    pub fn remove_finished(&self, id: &str) -> Result<bool, ()> {
        {
            let mut g = self.inner.write().unwrap();
            match g.execs.get(id) { None => return Ok(false), Some(e) if e.status == ExecStatus::Running => return Err(()), _ => {} }
            g.execs.remove(id); g.tasks.remove(id); g.checkpoints.remove(id); g.order.retain(|i| i != id);
        }
        if let Some(p) = self.p() { p.purge(&[id.to_string()]); }
        Ok(true)
    }
    pub fn put_task(&self, t: TaskRun) { if let Some(p) = self.p() { p.task(&t); } self.inner.write().unwrap().tasks.entry(t.execution_id.clone()).or_default().push(t); }
    pub fn update_task(&self, exec_id: &str, id: &str, f: impl FnOnce(&mut TaskRun)) {
        let r = { let mut g = self.inner.write().unwrap(); g.tasks.get_mut(exec_id).and_then(|v| v.iter_mut().find(|t| t.id == id)).map(|t| { f(t); t.clone() }) };
        if let (Some(t), Some(p)) = (r, self.p()) { p.task(&t); }
    }
    pub fn tasks(&self, exec_id: &str) -> Vec<TaskRun> { self.inner.read().unwrap().tasks.get(exec_id).cloned().unwrap_or_default() }
}

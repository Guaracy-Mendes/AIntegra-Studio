//! Embedded event bus (AC-5, option C): in-process broadcast for live fan-out, with the full ordered
//! log retained per execution for cursor replay. Subscription is gap-free and duplicate-free because
//! `append` and `subscribe` serialise on the same lock.
use aintegra_core::{EventKind, ExecEvent, Level};
use chrono::Utc;
use serde_json::Value;
use std::{collections::HashMap, sync::{Arc, Mutex, RwLock}};
use crate::store::Persist;
use tokio::sync::broadcast;

struct ExecLog { events: Vec<ExecEvent>, tx: broadcast::Sender<ExecEvent> }

pub struct EventHub {
    logs: Mutex<HashMap<String, ExecLog>>,
    /// Execution status transitions for the live executions list.
    pub exec_tx: broadcast::Sender<Value>,
    persist: RwLock<Option<Arc<dyn Persist>>>,
}

impl Default for EventHub { fn default() -> Self { Self::new() } }

impl EventHub {
    pub fn new() -> Self { Self { logs: Mutex::new(HashMap::new()), exec_tx: broadcast::channel(1024).0, persist: RwLock::new(None) } }

    pub fn set_persist(&self, p: Arc<dyn Persist>) { *self.persist.write().unwrap() = Some(p); }

    /// Load persisted events (ordered by seq) without re-persisting or broadcasting.
    pub fn restore(&self, execution_id: &str, events: Vec<ExecEvent>) {
        let mut g = self.logs.lock().unwrap();
        g.insert(execution_id.to_string(), ExecLog { events, tx: broadcast::channel(16).0 });
    }

    /// A restored execution is running again: give it a full-size live channel (restored logs get a small one).
    pub fn reopen(&self, execution_id: &str) {
        if let Some(l) = self.logs.lock().unwrap().get_mut(execution_id) { l.tx = broadcast::channel(4096).0; }
    }

    pub fn append(&self, execution_id: &str, task_run_id: Option<String>, task_id: Option<String>, level: Level, kind: EventKind, data: Value) -> ExecEvent {
        let mut g = self.logs.lock().unwrap();
        let log = g.entry(execution_id.to_string()).or_insert_with(|| ExecLog { events: vec![], tx: broadcast::channel(4096).0 });
        let ev = ExecEvent { execution_id: execution_id.to_string(), seq: log.events.len() as u64 + 1, ts: Utc::now(), task_run_id, task_id, level, kind, data };
        log.events.push(ev.clone());
        let _ = log.tx.send(ev.clone());
        drop(g);
        if let Some(p) = self.persist.read().unwrap().as_ref() { p.event(&ev); }
        ev
    }

    /// Events after `cursor` (a `seq`) plus a live receiver that starts right after them.
    pub fn subscribe(&self, execution_id: &str, cursor: u64) -> (Vec<ExecEvent>, broadcast::Receiver<ExecEvent>) {
        let mut g = self.logs.lock().unwrap();
        let log = g.entry(execution_id.to_string()).or_insert_with(|| ExecLog { events: vec![], tx: broadcast::channel(4096).0 });
        let replay = log.events.iter().filter(|e| e.seq > cursor).cloned().collect();
        (replay, log.tx.subscribe())
    }

    pub fn remove(&self, execution_id: &str) { self.logs.lock().unwrap().remove(execution_id); }

    pub fn events(&self, execution_id: &str) -> Vec<ExecEvent> {
        self.logs.lock().unwrap().get(execution_id).map(|l| l.events.clone()).unwrap_or_default()
    }

    pub fn publish_exec(&self, v: Value) { let _ = self.exec_tx.send(v); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn replay_then_live_has_no_gap_or_duplicate() {
        let h = EventHub::new();
        for i in 0..3 { h.append("e1", None, None, Level::Info, EventKind::TaskLog, json!(i)); }
        let (replay, mut rx) = h.subscribe("e1", 1);
        assert_eq!(replay.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![2, 3]);
        h.append("e1", None, None, Level::Info, EventKind::TaskLog, json!(3));
        assert_eq!(rx.recv().await.unwrap().seq, 4);
    }
}

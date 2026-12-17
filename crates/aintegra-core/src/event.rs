use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "UPPERCASE")]
pub enum Level { Debug, Info, Warn, Error }

#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
pub enum EventKind {
    #[serde(rename = "execution.started")] ExecutionStarted,
    #[serde(rename = "execution.finished")] ExecutionFinished,
    #[serde(rename = "task.scheduled")] TaskScheduled,
    #[serde(rename = "task.started")] TaskStarted,
    #[serde(rename = "task.input")] TaskInput,
    #[serde(rename = "task.log")] TaskLog,
    #[serde(rename = "task.output")] TaskOutput,
    #[serde(rename = "task.retry")] TaskRetry,
    #[serde(rename = "task.error")] TaskError,
    #[serde(rename = "task.finished")] TaskFinished,
    #[serde(rename = "task.skipped")] TaskSkipped,
}

/// One ordered event of an execution; `seq` is monotonic per execution and used for replay.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ExecEvent {
    pub execution_id: String,
    pub seq: u64,
    pub ts: DateTime<Utc>,
    pub task_run_id: Option<String>,
    pub task_id: Option<String>,
    pub level: Level,
    pub kind: EventKind,
    pub data: Value,
}

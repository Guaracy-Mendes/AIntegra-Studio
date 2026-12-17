use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct CauseItem {
    pub code: String,
    pub message: String,
}

/// Fixed error shape carried in `Envelope.error` and stored on task runs.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct ErrorShape {
    pub code: String,
    pub message: String,
    #[serde(default)]
    pub details: Value,
    #[serde(default)]
    pub retryable: bool,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub cause: Vec<CauseItem>,
}

/// Error returned by agents and the engine.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{code}: {message}")]
pub struct AgentError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
    pub details: Value,
    pub cause: Vec<CauseItem>,
}

impl AgentError {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into(), retryable: false, details: Value::Null, cause: vec![] }
    }
    pub fn retryable(mut self) -> Self { self.retryable = true; self }
    pub fn with_details(mut self, d: Value) -> Self { self.details = d; self }
    pub fn caused_by(mut self, code: impl Into<String>, message: impl Into<String>) -> Self {
        self.cause.push(CauseItem { code: code.into(), message: message.into() });
        self
    }
    pub fn config(msg: impl Into<String>) -> Self { Self::new("CONFIG_ERROR", msg) }
    pub fn into_shape(self, task_id: Option<String>) -> ErrorShape {
        ErrorShape { code: self.code, message: self.message, details: self.details, retryable: self.retryable, task_id, cause: self.cause }
    }
}

impl From<ErrorShape> for AgentError {
    fn from(e: ErrorShape) -> Self {
        Self { code: e.code, message: e.message, retryable: e.retryable, details: e.details, cause: e.cause }
    }
}

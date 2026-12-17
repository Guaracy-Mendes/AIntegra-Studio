use crate::error::ErrorShape;
use crate::ids::new_id;
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq)]
pub struct Source {
    pub task_id: String,
    pub agent_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Meta {
    pub ts: DateTime<Utc>,
    pub attempt: u32,
    pub payload_bytes: u64,
}

impl Default for Meta {
    fn default() -> Self { Self { ts: Utc::now(), attempt: 1, payload_bytes: 0 } }
}

/// Canonical JSON message exchanged by every agent (PRD §5). `body` is always valid JSON.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Envelope {
    pub id: String,
    pub execution_id: String,
    #[serde(default)]
    pub correlation_id: Option<String>,
    #[serde(default)]
    pub source: Option<Source>,
    #[serde(default)]
    pub headers: Map<String, Value>,
    #[serde(default)]
    pub body: Value,
    #[serde(default)]
    pub attributes: Map<String, Value>,
    #[serde(default)]
    pub properties: Map<String, Value>,
    #[serde(default)]
    pub error: Option<ErrorShape>,
    #[serde(default)]
    pub meta: Meta,
}

impl Envelope {
    pub fn new(execution_id: impl Into<String>, body: Value) -> Self {
        let mut e = Self {
            id: new_id("msg"),
            execution_id: execution_id.into(),
            correlation_id: None,
            source: None,
            headers: Map::new(),
            body,
            attributes: Map::new(),
            properties: Map::new(),
            error: None,
            meta: Meta::default(),
        };
        e.refresh_size();
        e
    }

    pub fn refresh_size(&mut self) {
        self.meta.payload_bytes = serde_json::to_vec(&self.body).map(|v| v.len() as u64).unwrap_or(0);
    }

    /// New envelope derived from this one with a replaced body (same headers/attributes/properties).
    pub fn with_body(&self, body: Value) -> Self {
        let mut e = self.clone();
        e.id = new_id("msg");
        e.body = body;
        e.error = None;
        e.refresh_size();
        e
    }

    pub fn as_value(&self) -> Value { serde_json::to_value(self).unwrap_or(Value::Null) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_size() {
        let e = Envelope::new("exe_1", serde_json::json!({"a": 1}));
        assert!(e.meta.payload_bytes > 0);
        let s = serde_json::to_string(&e).unwrap();
        let back: Envelope = serde_json::from_str(&s).unwrap();
        assert_eq!(back.body, serde_json::json!({"a": 1}));
    }
}

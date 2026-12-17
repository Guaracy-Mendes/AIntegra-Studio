//! Agent SDK: every workflow task (including triggers) is an agent with the contract
//! `Envelope -> Envelope` (PRD §4, BE-1).
use aintegra_core::{script::ScriptRuntime, AgentError, Envelope, Level};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::Arc};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentDescriptor {
    pub type_id: String,
    pub label: String,
    pub category: String,
    /// `rust` (native agent) or `camel` (executed by the Camel runtime).
    pub backend: String,
    pub description: String,
    /// JSON Schema of the (unresolved) task configuration, used to generate forms.
    pub config_schema: Value,
    /// Config keys that must NOT be `${}`-interpolated before execution (e.g. script source).
    #[serde(default)]
    pub raw_config_keys: Vec<String>,
    pub implemented: bool,
}

impl AgentDescriptor {
    pub fn new(type_id: &str, label: &str, category: &str, description: &str) -> Self {
        Self {
            type_id: type_id.into(), label: label.into(), category: category.into(), backend: "rust".into(),
            description: description.into(), config_schema: json!({"type": "object"}), raw_config_keys: vec![], implemented: true,
        }
    }
    pub fn schema(mut self, s: Value) -> Self { self.config_schema = s; self }
    pub fn raw(mut self, keys: &[&str]) -> Self { self.raw_config_keys = keys.iter().map(|s| s.to_string()).collect(); self }
    pub fn camel(mut self) -> Self { self.backend = "camel".into(); self }
    pub fn planned(mut self) -> Self { self.implemented = false; self }
}

/// Where agents write task logs; the engine turns them into `task.log` events.
pub trait LogSink: Send + Sync {
    fn log(&self, level: Level, message: String);
}

pub struct NullSink;
impl LogSink for NullSink { fn log(&self, _l: Level, _m: String) {} }

/// Lets an agent (e.g. `ai.agent`) invoke other agents as tools. The runner resolves `${}` in the tool's
/// config template with the call arguments as `body`, and masks any secrets it touched.
#[async_trait]
pub trait ToolRunner: Send + Sync {
    async fn run(&self, agent_type: &str, config: &Value, args: &Value) -> Result<Value, AgentError>;
}

/// Execution context handed to an agent for one attempt.
#[derive(Clone)]
pub struct AgentCtx {
    pub task_id: String,
    pub attempt: u32,
    /// Task configuration with `${}` references already resolved.
    pub config: Value,
    /// Execution-scoped variables / properties snapshot (non-secret).
    pub vars: Value,
    pub props: Value,
    /// Loop scope variables (e.g. `item`).
    pub scope: Value,
    pub log: Arc<dyn LogSink>,
    pub script: Arc<dyn ScriptRuntime>,
    pub tools: Option<Arc<dyn ToolRunner>>,
}

impl AgentCtx {
    pub fn info(&self, m: impl Into<String>) { self.log.log(Level::Info, m.into()); }
    pub fn warn(&self, m: impl Into<String>) { self.log.log(Level::Warn, m.into()); }
    pub fn cfg_str(&self, k: &str) -> Option<&str> { self.config.get(k).and_then(|v| v.as_str()) }
    pub fn cfg_str_or<'a>(&'a self, k: &str, d: &'a str) -> &'a str { self.cfg_str(k).unwrap_or(d) }
    pub fn require_str(&self, k: &str) -> Result<&str, AgentError> {
        self.cfg_str(k).ok_or_else(|| AgentError::config(format!("missing required config `{k}`")))
    }
}

#[async_trait]
pub trait Agent: Send + Sync {
    fn descriptor(&self) -> AgentDescriptor;
    /// Static configuration check used by the designer and by deploy pre-flight.
    fn validate(&self, _config: &Value) -> Result<(), Vec<String>> { Ok(()) }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError>;
}

#[derive(Default, Clone)]
pub struct Registry {
    agents: HashMap<String, Arc<dyn Agent>>,
    planned: Vec<AgentDescriptor>,
}

impl Registry {
    pub fn new() -> Self { Self::default() }
    pub fn register(&mut self, a: impl Agent + 'static) -> &mut Self {
        let d = a.descriptor();
        self.agents.insert(d.type_id, Arc::new(a));
        self
    }
    /// Declare a connector that exists in the catalog but has no runtime yet.
    pub fn declare(&mut self, d: AgentDescriptor) -> &mut Self { self.planned.push(d.planned()); self }
    pub fn get(&self, type_id: &str) -> Option<Arc<dyn Agent>> { self.agents.get(type_id).cloned() }
    pub fn descriptors(&self) -> Vec<AgentDescriptor> {
        let mut v: Vec<_> = self.agents.values().map(|a| a.descriptor()).collect();
        v.extend(self.planned.iter().filter(|p| !self.agents.contains_key(&p.type_id)).cloned());
        v.sort_by(|a, b| (a.category.as_str(), a.type_id.as_str()).cmp(&(b.category.as_str(), b.type_id.as_str())));
        v
    }
}

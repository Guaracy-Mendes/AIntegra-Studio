use async_trait::async_trait;
use serde_json::Value;

#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct ScriptError(pub String);

#[derive(Debug, Clone, Default)]
pub struct ScriptOutput {
    pub value: Value,
    /// Final state of the `props` object (scripts may write properties).
    pub props: Value,
    pub logs: Vec<(String, String)>,
}

/// Sandboxed script runtime (implemented by `aintegra-script`).
/// `scope` carries `body, headers, props, vars, secrets, item, env`.
#[async_trait]
pub trait ScriptRuntime: Send + Sync {
    async fn eval(&self, code: &str, scope: Value) -> Result<ScriptOutput, ScriptError>;
}

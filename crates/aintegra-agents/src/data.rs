//! Data agents: set property, map, script, filter, validate, assert.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{script::ScriptRuntime, AgentError, Envelope, Level};
use async_trait::async_trait;
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.register(Transform).register(SetProp).register(MapAgent).register(ScriptAgent).register(FilterAgent).register(ValidateAgent).register(AssertAgent);
}

/// Scope handed to scripts: the envelope plus execution props/vars and loop scope.
pub fn script_scope(ctx: &AgentCtx, env: &Envelope, extra_item: Option<Value>) -> Value {
    let mut props = ctx.props.as_object().cloned().unwrap_or_default();
    for (k, v) in &env.properties { props.insert(k.clone(), v.clone()); }
    json!({
        "body": env.body, "headers": env.headers, "props": props, "vars": ctx.vars, "secrets": {},
        "item": extra_item.unwrap_or_else(|| ctx.scope.get("item").cloned().unwrap_or(Value::Null)), "env": {}
    })
}

pub async fn run_script(ctx: &AgentCtx, code: &str, scope: Value) -> Result<aintegra_core::script::ScriptOutput, AgentError> {
    let out = ctx.script.eval(code, scope).await.map_err(|e| AgentError::new("SCRIPT_ERROR", e.0))?;
    for (lvl, msg) in &out.logs {
        let l = match lvl.as_str() { "DEBUG" => Level::Debug, "WARN" => Level::Warn, "ERROR" => Level::Error, _ => Level::Info };
        ctx.log.log(l, msg.clone());
    }
    Ok(out)
}

fn script_cfg(ctx: &AgentCtx, key: &str) -> Result<String, AgentError> {
    let raw = ctx.require_str(key)?.trim().to_string();
    Ok(if raw.starts_with("{{") && raw.ends_with("}}") { raw[2..raw.len() - 2].trim().to_string() } else { raw })
}

// ---- JSONata transform ----
/// `data.transform`: evaluate a JSONata expression against the body (the result becomes the new body).
pub struct Transform;
#[async_trait]
impl Agent for Transform {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("data.transform", "Transform (JSONata)", "Data", "Reshape the body with a JSONata expression")
            .schema(json!({"type":"object","required":["expression"],"properties":{"expression":{"type":"string"}}})).raw(&["expression"])
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        match c.get("expression").and_then(|e| e.as_str()) {
            None | Some("") => Err(vec!["`expression` is required".into()]),
            Some(e) => jsonata_core::Expression::compile(e).map(|_| ()).map_err(|e| vec![format!("invalid JSONata: {e}")]),
        }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let src = ctx.require_str("expression")?.to_string();
        let body = input.body.clone();
        let out = tokio::task::spawn_blocking(move || -> Result<Value, AgentError> {
            let e = jsonata_core::Expression::compile(&src).map_err(|e| AgentError::new("TRANSFORM_ERROR", format!("invalid JSONata: {e}")))?;
            let r = e.evaluate(&jsonata_core::value::JValue::from(body)).map_err(|e| AgentError::new("TRANSFORM_ERROR", e.to_string()))?;
            serde_json::to_value(&r).map_err(|e| AgentError::new("TRANSFORM_ERROR", e.to_string()))
        }).await.map_err(|e| AgentError::new("TRANSFORM_ERROR", e.to_string()))??;
        Ok(input.with_body(out))
    }
}

// ---- set property ----
pub struct SetProp;
#[async_trait]
impl Agent for SetProp {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("data.setprop", "Set property / variable", "Data", "Store a value in the execution property bag")
            .schema(json!({"type":"object","required":["name"],"properties":{"name":{"type":"string"},"value":{}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let name = ctx.require_str("name")?.to_string();
        let mut out = input.clone();
        out.properties.insert(name, ctx.config.get("value").cloned().unwrap_or(Value::Null));
        Ok(out)
    }
}

// ---- map ----
pub struct MapAgent;
#[async_trait]
impl Agent for MapAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("data.map", "Map", "Data", "Build a new body from resolved expressions")
            .schema(json!({"type":"object","properties":{"mapping":{"type":"object"},"mode":{"enum":["replace","merge"]}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let mapping = ctx.config.get("mapping").cloned().ok_or_else(|| AgentError::config("missing `mapping`"))?;
        let body = if ctx.cfg_str("mode") == Some("merge") {
            let mut b = input.body.as_object().cloned().unwrap_or_default();
            if let Some(m) = mapping.as_object() { for (k, v) in m { b.insert(k.clone(), v.clone()); } }
            Value::Object(b)
        } else { mapping };
        Ok(input.with_body(body))
    }
}

// ---- script ----
pub struct ScriptAgent;
#[async_trait]
impl Agent for ScriptAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("data.script", "Script (JavaScript)", "Data", "Custom logic in a sandboxed script")
            .schema(json!({"type":"object","required":["script"],"properties":{"script":{"type":"string"},"language":{"enum":["javascript"]}}}))
            .raw(&["script"])
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let code = script_cfg(ctx, "script")?;
        let out = run_script(ctx, &code, script_scope(ctx, &input, None)).await?;
        let mut env = if out.value.is_null() { input.clone() } else { input.with_body(out.value) };
        if let Some(p) = out.props.as_object() { for (k, v) in p { if ctx.props.get(k) != Some(v) { env.properties.insert(k.clone(), v.clone()); } } }
        Ok(env)
    }
}

// ---- filter ----
pub struct FilterAgent;
#[async_trait]
impl Agent for FilterAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("data.filter", "Filter", "Data", "Keep array elements matching a condition (`item`)")
            .schema(json!({"type":"object","required":["condition"],"properties":{"condition":{"type":"string"}}})).raw(&["condition"])
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let cond = script_cfg(ctx, "condition")?;
        let arr = input.body.as_array().ok_or_else(|| AgentError::new("TYPE_ERROR", "filter expects an array body"))?;
        let mut keep = vec![];
        for it in arr {
            let o = run_script(ctx, &cond, script_scope(ctx, &input, Some(it.clone()))).await?;
            if o.value.as_bool().unwrap_or(false) { keep.push(it.clone()); }
        }
        Ok(input.with_body(Value::Array(keep)))
    }
}

// ---- validate ----
pub struct ValidateAgent;
#[async_trait]
impl Agent for ValidateAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("data.validate", "Validate", "Data", "Validate the body against a JSON Schema")
            .schema(json!({"type":"object","required":["schema"],"properties":{"schema":{"type":"object"}}}))
    }
    fn validate(&self, config: &Value) -> Result<(), Vec<String>> {
        match config.get("schema") { Some(s) => jsonschema::validator_for(s).map(|_| ()).map_err(|e| vec![e.to_string()]), None => Err(vec!["missing `schema`".into()]) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let schema = ctx.config.get("schema").ok_or_else(|| AgentError::config("missing `schema`"))?;
        let v = jsonschema::validator_for(schema).map_err(|e| AgentError::config(e.to_string()))?;
        let errs: Vec<String> = v.iter_errors(&input.body).map(|e| format!("{}: {}", e.instance_path(), e)).collect();
        if errs.is_empty() { Ok(input) } else { Err(AgentError::new("VALIDATION_FAILED", format!("{} schema violation(s)", errs.len())).with_details(json!(errs))) }
    }
}

// ---- assert ----
pub struct AssertAgent;
#[async_trait]
impl Agent for AssertAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("mock.assert", "Assert", "Mock & Test", "Fail when a condition is false")
            .schema(json!({"type":"object","required":["condition"],"properties":{"condition":{"type":"string"},"message":{"type":"string"}}})).raw(&["condition"])
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let cond = script_cfg(ctx, "condition")?;
        let o = run_script(ctx, &cond, script_scope(ctx, &input, None)).await?;
        if o.value.as_bool().unwrap_or(false) { Ok(input) } else { Err(AgentError::new("ASSERTION_FAILED", ctx.cfg_str_or("message", "assertion failed").to_string())) }
    }
}

#[allow(dead_code)]
fn _unused(_: &dyn ScriptRuntime) {}

#[cfg(test)]
mod transform_tests {
    use super::*;
    use crate::testutil::ctx;
    #[tokio::test] async fn jsonata_reshapes_and_aggregates() {
        let input = Envelope::new("e", json!({"orders":[{"product":"Laptop","price":1200},{"product":"Mouse","price":25}]}));
        let o = Transform.execute(&ctx(json!({"expression":"{ \"expensive\": orders[price > 100].product, \"total\": $sum(orders.price) }"})), input).await.unwrap();
        assert_eq!(o.body, json!({"expensive":"Laptop","total":1225}));
    }
    #[test] fn validate_catches_syntax_errors() {
        assert!(Transform.validate(&json!({"expression":"orders["})).is_err());
        assert!(Transform.validate(&json!({})).is_err());
        assert!(Transform.validate(&json!({"expression":"a.b"})).is_ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[tokio::test] async fn set_property() {
        let o = SetProp.execute(&ctx(json!({"name": "audit", "value": "SO-1"})), Envelope::new("e", json!({}))).await.unwrap();
        assert_eq!(o.properties["audit"], "SO-1");
    }
    #[tokio::test] async fn map_replace_and_merge() {
        let o = MapAgent.execute(&ctx(json!({"mapping": {"a": 1}})), Envelope::new("e", json!({"z": 9}))).await.unwrap();
        assert_eq!(o.body, json!({"a": 1}));
        let o = MapAgent.execute(&ctx(json!({"mapping": {"a": 1}, "mode": "merge"})), Envelope::new("e", json!({"z": 9}))).await.unwrap();
        assert_eq!(o.body, json!({"z": 9, "a": 1}));
    }
    #[tokio::test] async fn script_transforms_body_and_writes_props() {
        let o = ScriptAgent.execute(&ctx(json!({"script": "{{ props.n = body.items.length; return { count: body.items.length }; }}"})), Envelope::new("e", json!({"items": [1, 2, 3]}))).await.unwrap();
        assert_eq!(o.body, json!({"count": 3}));
        assert_eq!(o.properties["n"], 3);
    }
    #[tokio::test] async fn filter_by_item() {
        let o = FilterAgent.execute(&ctx(json!({"condition": "item.qty > 1"})), Envelope::new("e", json!([{"qty": 1}, {"qty": 2}, {"qty": 5}]))).await.unwrap();
        assert_eq!(o.body, json!([{"qty": 2}, {"qty": 5}]));
    }
    #[tokio::test] async fn validate_reports_violations() {
        let c = ctx(json!({"schema": {"type": "object", "required": ["id"], "properties": {"id": {"type": "string"}}}}));
        assert!(ValidateAgent.execute(&c, Envelope::new("e", json!({"id": "x"}))).await.is_ok());
        let e = ValidateAgent.execute(&c, Envelope::new("e", json!({"id": 5}))).await.unwrap_err();
        assert_eq!(e.code, "VALIDATION_FAILED");
    }
    #[tokio::test] async fn assert_fails_with_message() {
        let e = AssertAgent.execute(&ctx(json!({"condition": "body.ok === true", "message": "not ok"})), Envelope::new("e", json!({"ok": false}))).await.unwrap_err();
        assert_eq!((e.code.as_str(), e.message.as_str()), ("ASSERTION_FAILED", "not ok"));
    }
}

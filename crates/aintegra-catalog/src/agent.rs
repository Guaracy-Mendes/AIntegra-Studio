use crate::openapi::Catalog;
use crate::mock_from_schema;
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor};
use aintegra_agents::http::{call, client};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// Resolves `catalog` (+ optional `version`) to a normalized catalog; implemented by the API's store.
pub trait CatalogLookup: Send + Sync {
    fn lookup(&self, catalog: &str, version: Option<&str>) -> Option<Catalog>;
}

/// `api.catalog`: call an operation of a catalog API; params and body are validated against the spec.
pub struct ApiCatalogAgent(pub Arc<dyn CatalogLookup>);

fn path_with(path: &str, params: &Map<String, Value>) -> Result<String, AgentError> {
    let mut out = String::new();
    let mut rest = path;
    while let Some(i) = rest.find('{') {
        out.push_str(&rest[..i]);
        let j = rest[i..].find('}').ok_or_else(|| AgentError::config("bad path template"))? + i;
        let name = &rest[i + 1..j];
        let v = params.get(name).ok_or_else(|| AgentError::config(format!("missing path parameter `{name}`")))?;
        let s = match v { Value::String(s) => s.clone(), o => o.to_string() };
        out.push_str(&s.replace('/', "%2F"));
        rest = &rest[j + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[async_trait]
impl Agent for ApiCatalogAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("api.catalog", "Catalog API call", "API calls", "Call an operation of an API from the catalog").schema(json!({
            "type": "object", "required": ["catalog", "operation"],
            "properties": {"catalog": {"type": "string"}, "version": {"type": "string"}, "operation": {"type": "string"},
                           "params": {"type": "object"}, "body": {}, "base_url": {"type": "string"}, "headers": {"type": "object"}, "mock": {"type": "boolean"}}
        }))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let miss: Vec<String> = ["catalog", "operation"].iter().filter(|k| c.get(**k).and_then(|v| v.as_str()).map(|s| s.is_empty()).unwrap_or(true)).map(|k| format!("`{k}` is required")).collect();
        if miss.is_empty() { Ok(()) } else { Err(miss) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let cat = self.0.lookup(ctx.require_str("catalog")?, ctx.cfg_str("version")).ok_or_else(|| AgentError::config("catalog not found"))?;
        let opid = ctx.require_str("operation")?;
        let op = cat.operation(opid).ok_or_else(|| AgentError::config(format!("operation `{opid}` not in catalog `{}`", cat.title)))?;
        // catalog-driven mock: respond from the spec without touching the network
        if ctx.config.get("mock").and_then(|m| m.as_bool()).unwrap_or(false) {
            let (code, schema) = op.responses.iter().find(|(c, _)| c.starts_with('2')).map(|(c, s)| (c.clone(), s.clone())).unwrap_or(("200".into(), Value::Null));
            ctx.info(format!("mock response {code} generated from the catalog schema"));
            let mut o = input.with_body(mock_from_schema(&schema));
            o.attributes.insert("http".into(), json!({"status": code.parse::<u16>().unwrap_or(200), "mock": true}));
            return Ok(o);
        }
        let params = ctx.config.get("params").and_then(|p| p.as_object()).cloned().unwrap_or_default();
        let missing: Vec<&str> = op.params.iter().filter(|p| p.required && !params.contains_key(&p.name)).map(|p| p.name.as_str()).collect();
        if !missing.is_empty() { return Err(AgentError::config(format!("missing required parameter(s): {}", missing.join(", ")))); }
        let base = ctx.cfg_str("base_url").map(String::from).or_else(|| cat.servers.first().cloned()).ok_or_else(|| AgentError::config("no server URL: set `base_url`"))?;
        let url = format!("{}{}", base.trim_end_matches('/'), path_with(&op.path, &params)?);
        let sel = |loc: &str| -> Map<String, Value> { op.params.iter().filter(|p| p.location == loc).filter_map(|p| params.get(&p.name).map(|v| (p.name.clone(), v.clone()))).collect() };
        let (query, mut headers) = (sel("query"), sel("header"));
        if let Some(h) = ctx.config.get("headers").and_then(|h| h.as_object()) { headers.extend(h.clone()); }
        let body = ctx.config.get("body");
        if let (Some(b), Some(schema)) = (body, &op.request_body) {
            if let Ok(v) = jsonschema_check(schema, b) { if !v.is_empty() { return Err(AgentError::new("VALIDATION_ERROR", format!("request body does not match the catalog schema: {}", v.join("; ")))); } }
        }
        ctx.info(format!("{} {url}", op.method));
        let out = call(&client(), &op.method, &url, Some(&headers), Some(&query), body, 15_000).await?;
        let mut env = input.with_body(out["body"].clone());
        env.attributes.insert("http".into(), json!({"status": out["status"], "headers": out["headers"]}));
        Ok(env)
    }
}

/// Minimal structural check (required keys + primitive types); full JSON Schema validation lives in `data.validate`.
fn jsonschema_check(schema: &Value, v: &Value) -> Result<Vec<String>, ()> {
    let mut errs = vec![];
    if let Some(req) = schema.get("required").and_then(|r| r.as_array()) {
        for k in req.iter().filter_map(|k| k.as_str()) { if v.get(k).is_none() { errs.push(format!("missing `{k}`")); } }
    }
    if let (Some(p), Some(o)) = (schema.get("properties").and_then(|p| p.as_object()), v.as_object()) {
        for (k, s) in p {
            let (Some(x), Some(t)) = (o.get(k), s.get("type").and_then(|t| t.as_str())) else { continue };
            let ok = match t { "string" => x.is_string(), "integer" => x.is_i64() || x.is_u64(), "number" => x.is_number(), "boolean" => x.is_boolean(), "array" => x.is_array(), "object" => x.is_object(), _ => true };
            if !ok { errs.push(format!("`{k}` must be {t}")); }
        }
    }
    Ok(errs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openapi::{import_openapi, PETSTORE};
    use aintegra_agent_sdk::NullSink;
    struct One(Catalog);
    impl CatalogLookup for One { fn lookup(&self, _: &str, _: Option<&str>) -> Option<Catalog> { Some(self.0.clone()) } }
    fn ctx(config: Value) -> AgentCtx {
        AgentCtx { task_id: "t".into(), attempt: 1, config, vars: json!({}), props: json!({}), scope: json!({}), log: Arc::new(NullSink), script: Arc::new(Dummy), tools: None }
    }
    struct Dummy;
    #[async_trait]
    impl aintegra_core::script::ScriptRuntime for Dummy {
        async fn eval(&self, _: &str, _: Value) -> Result<aintegra_core::script::ScriptOutput, aintegra_core::script::ScriptError> { unimplemented!() }
    }
    fn agent() -> ApiCatalogAgent { ApiCatalogAgent(Arc::new(One(import_openapi(PETSTORE).unwrap()))) }

    #[tokio::test]
    async fn mock_mode_uses_catalog_schema() {
        let o = agent().execute(&ctx(json!({"catalog":"p","operation":"createPet","mock":true})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(o.body["name"], "string");
        assert_eq!(o.attributes["http"]["status"], 201);
    }
    #[tokio::test]
    async fn missing_required_param_and_bad_body_are_rejected() {
        let e = agent().execute(&ctx(json!({"catalog":"p","operation":"get_pets__id_"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.message.contains("id"), "{}", e.message);
        let e = agent().execute(&ctx(json!({"catalog":"p","operation":"createPet","body":{"tag":"x"}})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert_eq!(e.code, "VALIDATION_ERROR");
    }
    #[test]
    fn path_templating_encodes_slashes() {
        let p = json!({"id": "a/b"}); assert_eq!(path_with("/pets/{id}", p.as_object().unwrap()).unwrap(), "/pets/a%2Fb");
    }
}

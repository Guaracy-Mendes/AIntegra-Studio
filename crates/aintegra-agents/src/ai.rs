//! AI agents. LLM prompt talks to any OpenAI-compatible endpoint — a local Ollama / vLLM / llama.cpp
//! server by default, so air-gapped installs work (PRD §20).
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Value};

pub fn register(r: &mut Registry) { r.register(Llm).register(Embed).register(AiAgent); }

fn base(ctx: &AgentCtx) -> String { ctx.cfg_str_or("base_url", "http://localhost:11434/v1").trim_end_matches('/').to_string() }

fn headers(ctx: &AgentCtx) -> serde_json::Map<String, Value> {
    let mut h = serde_json::Map::new();
    h.insert("content-type".into(), json!("application/json"));
    if let Some(k) = ctx.cfg_str("api_key") { h.insert("authorization".into(), json!(format!("Bearer {k}"))); }
    h
}

pub struct Llm;
#[async_trait]
impl Agent for Llm {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("ai.llm", "LLM prompt", "AI & Agents", "Chat completion on a local or hosted OpenAI-compatible model").schema(json!({
            "type":"object","required":["model","prompt"],"properties":{"base_url":{"type":"string"},"model":{"type":"string"},"system":{"type":"string"},
            "prompt":{"type":"string"},"temperature":{"type":"number"},"api_key":{"type":"string"},"json_mode":{"type":"boolean"}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let mut msgs = vec![];
        if let Some(s) = ctx.cfg_str("system") { msgs.push(json!({"role":"system","content":s})); }
        msgs.push(json!({"role":"user","content":ctx.require_str("prompt")?}));
        let mut req = json!({"model": ctx.require_str("model")?, "messages": msgs, "temperature": ctx.config.get("temperature").cloned().unwrap_or(json!(0.2)), "stream": false});
        if ctx.config.get("json_mode").and_then(|v| v.as_bool()).unwrap_or(false) { req["response_format"] = json!({"type":"json_object"}); }
        let url = format!("{}/chat/completions", base(ctx));
        ctx.info(format!("LLM request to {url} model={}", req["model"]));
        let out = crate::http::call(&crate::http::client(), "POST", &url, Some(&headers(ctx)), None, Some(&req), 120_000).await?;
        let text = out["body"]["choices"][0]["message"]["content"].as_str().unwrap_or_default().to_string();
        let parsed = if ctx.config.get("json_mode").and_then(|v| v.as_bool()).unwrap_or(false) { serde_json::from_str::<Value>(&text).ok() } else { None };
        Ok(input.with_body(json!({"text": text, "json": parsed, "model": out["body"]["model"], "usage": out["body"]["usage"]})))
    }
}

pub struct Embed;
#[async_trait]
impl Agent for Embed {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("ai.embed", "Embeddings", "AI & Agents", "Text → vector (OpenAI-compatible)").schema(json!({"type":"object","required":["model","input"],"properties":{"base_url":{"type":"string"},"model":{"type":"string"},"input":{}}}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let req = json!({"model": ctx.require_str("model")?, "input": ctx.config.get("input").cloned().unwrap_or(Value::Null)});
        let url = format!("{}/embeddings", base(ctx));
        let out = crate::http::call(&crate::http::client(), "POST", &url, Some(&headers(ctx)), None, Some(&req), 60_000).await?;
        Ok(input.with_body(json!({"data": out["body"]["data"], "model": out["body"]["model"]})))
    }
}

/// `ai.agent`: an LLM that plans and calls tools (other agents) until it can answer. Opt-in non-deterministic
/// node (AC-7): the graph around it stays deterministic, and every step is logged.
pub struct AiAgent;
#[async_trait]
impl Agent for AiAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("ai.agent", "AI Agent (tools)", "AI & Agents", "LLM that plans and calls other agents as tools").schema(json!({
            "type":"object","required":["model","goal"],"properties":{"base_url":{"type":"string"},"model":{"type":"string"},"system":{"type":"string"},
            "goal":{"type":"string"},"max_steps":{"type":"integer"},"api_key":{"type":"string"},
            "tools":{"type":"array","items":{"type":"object","properties":{"name":{"type":"string"},"description":{"type":"string"},"agent":{"type":"string"},"config":{"type":"object"},"parameters":{"type":"object"}}}}}})).raw(&["tools"])
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        for k in ["model", "goal"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")); } }
        for (i, t) in c.get("tools").and_then(|t| t.as_array()).into_iter().flatten().enumerate() {
            if t["name"].as_str().unwrap_or("").is_empty() || t["agent"].as_str().unwrap_or("").is_empty() { e.push(format!("tool #{} needs `name` and `agent`", i + 1)); }
            if t["agent"] == "ai.agent" { e.push(format!("tool #{}: an AI agent cannot be a tool", i + 1)); }
        }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let tools: Vec<Value> = ctx.config.get("tools").and_then(|t| t.as_array()).cloned().unwrap_or_default();
        if !tools.is_empty() && ctx.tools.is_none() { return Err(AgentError::config("tool execution is not available in this context")); }
        let max_steps = ctx.config.get("max_steps").and_then(|v| v.as_u64()).unwrap_or(8).clamp(1, 25);
        let fn_defs: Vec<Value> = tools.iter().map(|t| json!({"type":"function","function":{"name":t["name"],"description":t["description"].as_str().unwrap_or(""),
            "parameters": t.get("parameters").cloned().unwrap_or(json!({"type":"object","properties":{}}))}})).collect();
        let mut msgs = vec![];
        if let Some(s) = ctx.cfg_str("system") { msgs.push(json!({"role":"system","content":s})); }
        msgs.push(json!({"role":"user","content": format!("{}\n\nInput:\n{}", ctx.require_str("goal")?, input.body)}));
        let url = format!("{}/chat/completions", base(ctx));
        // token usage summed over every step, so the reported cost covers the whole run
        let (mut steps, mut usage) = (vec![], json!({"prompt_tokens": 0, "completion_tokens": 0, "total_tokens": 0}));
        for step in 1..=max_steps {
            let mut req = json!({"model": ctx.require_str("model")?, "messages": msgs, "temperature": ctx.config.get("temperature").cloned().unwrap_or(json!(0.2)), "stream": false});
            if !fn_defs.is_empty() { req["tools"] = json!(fn_defs); }
            ctx.info(format!("step {step}: asking {}", req["model"]));
            let out = crate::http::call(&crate::http::client(), "POST", &url, Some(&headers(ctx)), None, Some(&req), 120_000).await?;
            for k in ["prompt_tokens", "completion_tokens", "total_tokens"] {
                usage[k] = json!(usage[k].as_u64().unwrap_or(0) + out["body"]["usage"][k].as_u64().unwrap_or(0));
            }
            let msg = out["body"]["choices"][0]["message"].clone();
            let calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
            if calls.is_empty() {
                let text = msg["content"].as_str().unwrap_or_default().to_string();
                let json_v = serde_json::from_str::<Value>(text.trim()).ok();
                return Ok(input.with_body(json!({"answer": text, "json": json_v, "steps": steps, "usage": usage})));
            }
            msgs.push(msg.clone());
            for call in calls {
                let name = call["function"]["name"].as_str().unwrap_or("").to_string();
                let args: Value = serde_json::from_str(call["function"]["arguments"].as_str().unwrap_or("{}")).unwrap_or(json!({}));
                let result = match tools.iter().find(|t| t["name"] == name) {
                    None => json!({"error": format!("unknown tool `{name}`")}),
                    Some(t) => match ctx.tools.as_ref().unwrap().run(t["agent"].as_str().unwrap_or(""), t.get("config").unwrap_or(&json!({})), &args).await {
                        Ok(v) => v,
                        Err(e) => json!({"error": format!("{}: {}", e.code, e.message)}), // let the model see and recover from tool errors
                    },
                };
                ctx.info(format!("tool {name}({args}) -> {}", result.to_string().chars().take(200).collect::<String>()));
                let shown: String = result.to_string().chars().take(8000).collect();
                steps.push(json!({"tool": name, "arguments": args, "result": result}));
                msgs.push(json!({"role":"tool","tool_call_id": call["id"], "content": shown}));
            }
        }
        Err(AgentError::new("AGENT_STEP_LIMIT", format!("no final answer after {max_steps} steps")).with_details(json!({"steps": steps})))
    }
}

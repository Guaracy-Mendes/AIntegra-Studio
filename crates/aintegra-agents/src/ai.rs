//! AI agents. LLM prompt talks to any OpenAI-compatible endpoint — a local Ollama / vLLM / llama.cpp
//! server by default, so air-gapped installs work (PRD §20).
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Value};

pub fn register(r: &mut Registry) { r.register(Llm).register(Embed); }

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

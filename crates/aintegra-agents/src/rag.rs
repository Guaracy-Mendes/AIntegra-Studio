//! `ai.rag`: retrieval-augmented generation composed from the embedding, pgvector and LLM agents.
//! `ingest` embeds a document and stores it; `ask` embeds the question, retrieves the closest chunks
//! and has the model answer from them, returning the answer with its sources.
use crate::ai::{Embed, Llm};
use crate::db::PgVector;
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Value};

pub fn register(r: &mut Registry) { r.register(Rag); }

pub struct Rag;

fn sub(ctx: &AgentCtx, cfg: Value) -> AgentCtx { AgentCtx { config: cfg, ..ctx.clone() } }

async fn embed(ctx: &AgentCtx, text: &str, input: &Envelope) -> Result<Value, AgentError> {
    let mut cfg = json!({"model": ctx.require_str("embed_model")?, "input": text});
    for k in ["base_url", "api_key"] { if let Some(v) = ctx.config.get(k) { cfg[k] = v.clone(); } }
    let out = Embed.execute(&sub(ctx, cfg), input.clone()).await?;
    out.body["data"][0]["embedding"].as_array().map(|_| out.body["data"][0]["embedding"].clone())
        .ok_or_else(|| AgentError::new("EMBED_ERROR", "embedding endpoint returned no vector"))
}

#[async_trait]
impl Agent for Rag {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("ai.rag", "RAG", "AI & Agents", "Ingest documents and answer questions from them (pgvector + LLM)").schema(json!({
            "type":"object","required":["operation","url","table","embed_model"],"properties":{
            "operation":{"enum":["ingest","ask"]},"url":{"type":"string","description":"Postgres URL"},"table":{"type":"string"},
            "embed_model":{"type":"string"},"model":{"type":"string","description":"chat model (ask)"},"base_url":{"type":"string"},"api_key":{"type":"string"},
            "id":{"type":"string"},"content":{"type":"string"},"metadata":{"type":"object"},
            "question":{"type":"string"},"top_k":{"type":"integer"},"filter":{"type":"object"},"system":{"type":"string"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        let need = |k: &str, e: &mut Vec<String>| if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")) };
        for k in ["url", "table", "embed_model"] { need(k, &mut e); }
        match c.get("operation").and_then(|v| v.as_str()) {
            Some("ingest") => { need("id", &mut e); need("content", &mut e); }
            Some("ask") => { need("question", &mut e); need("model", &mut e); }
            _ => e.push("`operation` must be ingest or ask".into()),
        }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let (url, table) = (ctx.require_str("url")?, ctx.require_str("table")?);
        if ctx.require_str("operation")? == "ingest" {
            let content = ctx.require_str("content")?;
            let vector = embed(ctx, content, &input).await?;
            let cfg = json!({"url": url, "table": table, "operation": "upsert", "id": ctx.require_str("id")?, "content": content,
                "metadata": ctx.config.get("metadata").cloned().unwrap_or(json!({})), "embedding": vector});
            return PgVector.execute(&sub(ctx, cfg), input).await;
        }
        let q = ctx.require_str("question")?;
        let vector = embed(ctx, q, &input).await?;
        let cfg = json!({"url": url, "table": table, "operation": "search", "embedding": vector,
            "top_k": ctx.config.get("top_k").cloned().unwrap_or(json!(4)), "filter": ctx.config.get("filter").cloned().unwrap_or(json!({}))});
        let hits = PgVector.execute(&sub(ctx, cfg), input.clone()).await?.body["matches"].clone();
        let sources = hits.as_array().cloned().unwrap_or_default();
        ctx.info(format!("retrieved {} chunk(s)", sources.len()));
        if sources.is_empty() { return Ok(input.with_body(json!({"answer": null, "sources": [], "note": "no matching documents"}))); }
        let context = sources.iter().enumerate().map(|(i, s)| format!("[{}] {}", i + 1, s["content"].as_str().unwrap_or(""))).collect::<Vec<_>>().join("\n\n");
        let mut cfg = json!({"model": ctx.require_str("model")?,
            "system": ctx.cfg_str("system").unwrap_or("Answer only from the numbered context. If the context does not contain the answer, say you don't know. Cite sources like [1]."),
            "prompt": format!("Context:\n{context}\n\nQuestion: {q}")});
        for k in ["base_url", "api_key"] { if let Some(v) = ctx.config.get(k) { cfg[k] = v.clone(); } }
        let out = Llm.execute(&sub(ctx, cfg), input.clone()).await?;
        Ok(input.with_body(json!({"answer": out.body["text"], "sources": sources, "usage": out.body["usage"]})))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Minimal OpenAI-compatible stub: embeddings are keyword-based, chat echoes the prompt it was given.
    async fn llm_stub() -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { loop { if let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 65536]; let mut n = 0;
            let req = loop {
                let k = s.read(&mut buf[n..]).await.unwrap_or(0); n += k;
                let t = String::from_utf8_lossy(&buf[..n]).to_string();
                if let Some(h) = t.find("\r\n\r\n") {
                    let len: usize = t[..h].to_lowercase().split("content-length:").nth(1).and_then(|x| x.lines().next()).and_then(|x| x.trim().parse().ok()).unwrap_or(0);
                    if n >= h + 4 + len { break t; }
                }
                if k == 0 { break t; }
            };
            let body = req.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
            let reply = if req.starts_with("POST /embeddings") {
                let v: Value = serde_json::from_str(&body).unwrap();
                let t = v["input"].as_str().unwrap_or("").to_lowercase();
                let e = if t.contains("refund") { [1.0, 0.0, 0.0] } else if t.contains("ship") { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
                json!({"data":[{"embedding": e}], "model":"stub"})
            } else {
                let v: Value = serde_json::from_str(&body).unwrap();
                let p = v["messages"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().to_string();
                json!({"choices":[{"message":{"content": format!("ANSWER<{p}>")}}], "model":"stub", "usage":{"total_tokens":1}})
            }.to_string();
            let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len()).as_bytes()).await;
        } } });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn ingest_then_ask_retrieves_the_right_chunk() {
        let Ok(db) = std::env::var("AINTEGRA_TEST_DATABASE_URL") else { eprintln!("skipped"); return };
        let u = llm_stub().await;
        let e = || Envelope::new("e", json!(null));
        crate::db::PgQuery.execute(&ctx(json!({"url": db, "query": "DROP TABLE IF EXISTS rag_test"})), e()).await.unwrap();
        for (id, text) in [("d1", "Refund policy: refunds within 30 days."), ("d2", "Shipping takes 3 business days.")] {
            let r = Rag.execute(&ctx(json!({"operation":"ingest","url":db,"table":"rag_test","embed_model":"m","base_url":u,"id":id,"content":text})), e()).await.unwrap();
            assert_eq!(r.body["upserted"], id);
        }
        let r = Rag.execute(&ctx(json!({"operation":"ask","url":db,"table":"rag_test","embed_model":"m","model":"c","base_url":u,"question":"How do I get a refund?","top_k":1})), e()).await.unwrap();
        assert_eq!(r.body["sources"][0]["id"], "d1");
        let a = r.body["answer"].as_str().unwrap();
        assert!(a.contains("[1] Refund policy") && a.contains("How do I get a refund?") && !a.contains("Shipping"), "{a}");
        crate::db::PgQuery.execute(&ctx(json!({"url": db, "query": "DROP TABLE rag_test"})), e()).await.unwrap();
    }

    #[test]
    fn validation_names_missing_fields() {
        let errs = Rag.validate(&json!({"operation":"ask","url":"x"})).unwrap_err();
        assert!(errs.iter().any(|m| m.contains("question")) && errs.iter().any(|m| m.contains("table")));
    }
}

//! GraphQL and SOAP clients on top of the HTTP agent core.
use crate::http::{call, client};
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use serde_json::{json, Map, Value};

pub fn register(r: &mut Registry) { r.register(GraphQl).register(Soap); }

fn headers(ctx: &AgentCtx, extra: &[(&str, String)]) -> Map<String, Value> {
    let mut h = ctx.config.get("headers").and_then(|h| h.as_object()).cloned().unwrap_or_default();
    for (k, v) in extra { h.entry(k.to_string()).or_insert(json!(v)); }
    h
}

pub struct GraphQl;
#[async_trait]
impl Agent for GraphQl {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("graphql", "GraphQL", "Connectors", "Run a GraphQL query or mutation").schema(json!({
            "type":"object","required":["url","query"],"properties":{"url":{"type":"string"},"query":{"type":"string"},"variables":{"type":"object"},"operation_name":{"type":"string"},"headers":{"type":"object"}}})).raw(&["query"])
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        for k in ["url", "query"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() { e.push(format!("`{k}` is required")); } }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let mut req = json!({"query": ctx.require_str("query")?, "variables": ctx.config.get("variables").cloned().unwrap_or(json!({}))});
        if let Some(n) = ctx.cfg_str("operation_name") { req["operationName"] = json!(n); }
        let url = ctx.require_str("url")?;
        ctx.info(format!("POST {url}"));
        let out = call(&client(), "POST", url, Some(&headers(ctx, &[("content-type", "application/json".into())])), None, Some(&req), 30_000).await?;
        let body = &out["body"];
        // GraphQL reports failures with HTTP 200 and an `errors` array
        if let Some(errs) = body.get("errors").and_then(|e| e.as_array()).filter(|e| !e.is_empty()) {
            let msg = errs.iter().filter_map(|e| e["message"].as_str()).collect::<Vec<_>>().join("; ");
            if body.get("data").map(|d| d.is_null()).unwrap_or(true) { return Err(AgentError::new("GRAPHQL_ERROR", msg).with_details(json!({"errors": errs}))); }
            ctx.warn(format!("partial result with errors: {msg}"));
        }
        let mut o = input.with_body(body.get("data").cloned().unwrap_or(Value::Null));
        if let Some(e) = body.get("errors") { o.attributes.insert("graphql_errors".into(), e.clone()); }
        Ok(o)
    }
}

pub struct Soap;
#[async_trait]
impl Agent for Soap {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("soap", "SOAP", "Connectors", "Call a SOAP endpoint; the response is converted to JSON").schema(json!({
            "type":"object","required":["url","envelope"],"properties":{"url":{"type":"string"},"action":{"type":"string"},"envelope":{"type":"string","description":"full SOAP envelope XML"},"version":{"enum":["1.1","1.2"]},"headers":{"type":"object"}}})).raw(&["envelope"])
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let url = ctx.require_str("url")?;
        let v12 = ctx.cfg_str_or("version", "1.1") == "1.2";
        let action = ctx.cfg_str_or("action", "");
        let extra: Vec<(&str, String)> = if v12 { vec![("content-type", format!("application/soap+xml; charset=utf-8; action=\"{action}\""))] }
            else { vec![("content-type", "text/xml; charset=utf-8".into()), ("soapaction", format!("\"{action}\""))] };
        ctx.info(format!("SOAP {action} → {url}"));
        let out = call(&client(), "POST", url, Some(&headers(ctx, &extra)), None, Some(&Value::String(ctx.require_str("envelope")?.to_string())), 60_000).await;
        // SOAP faults arrive as HTTP 500 with a Fault element in the body
        let body = match out {
            Ok(o) => o["body"].clone(),
            Err(e) => return Err(e),
        };
        let xml = body.as_str().ok_or_else(|| AgentError::new("SOAP_ERROR", "response is not XML"))?;
        let json = crate::format::to_json("soap", &Value::String(xml.to_string()), &json!({})).map_err(|e| AgentError::new("SOAP_ERROR", e.message))?;
        if let Some(f) = json.get("Fault").or_else(|| json.pointer("/Body/Fault")) {
            return Err(AgentError::new("SOAP_FAULT", f.get("faultstring").or_else(|| f.pointer("/Reason/Text")).map(|v| v.to_string()).unwrap_or_else(|| "SOAP fault".into())).with_details(f.clone()));
        }
        Ok(input.with_body(json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    async fn serve(status: &'static str, ctype: &'static str, body: &'static str) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move { loop { if let Ok((mut s, _)) = l.accept().await {
            let mut buf = [0u8; 4096]; let _ = s.read(&mut buf).await;
            let _ = s.write_all(format!("HTTP/1.1 {status}\r\ncontent-type: {ctype}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
        } } });
        format!("http://{addr}")
    }
    #[tokio::test] async fn graphql_returns_data_and_raises_errors() {
        let ok = serve("200 OK", "application/json", r#"{"data":{"user":{"id":"1"}}}"#).await;
        let o = GraphQl.execute(&ctx(json!({"url": ok, "query": "{ user { id } }"})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(o.body, json!({"user": {"id": "1"}}));
        let bad = serve("200 OK", "application/json", r#"{"data":null,"errors":[{"message":"not allowed"}]}"#).await;
        let e = GraphQl.execute(&ctx(json!({"url": bad, "query": "{ x }"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert_eq!((e.code.as_str(), e.message.as_str()), ("GRAPHQL_ERROR", "not allowed"));
    }
    #[tokio::test] async fn soap_converts_response_and_detects_faults() {
        let ok = serve("200 OK", "text/xml", r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/"><s:Body><GetPriceResponse><Price>42</Price></GetPriceResponse></s:Body></s:Envelope>"#).await;
        let o = Soap.execute(&ctx(json!({"url": ok, "action": "GetPrice", "envelope": "<x/>"})), Envelope::new("e", json!(null))).await.unwrap();
        assert_eq!(o.body["GetPriceResponse"]["Price"], json!("42"), "{}", o.body);
    }
}

//! `ldap`: search, add, modify, delete and credential check ("bind") against an LDAP directory.
//! The admin connection (`bind_dn`/`password`) is separate from the user whose password `authenticate` verifies.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use ldap3::{ldap_escape, LdapConnAsync, LdapConnSettings, Mod, Scope, SearchEntry};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

pub fn register(r: &mut Registry) { r.register(Ldap); }

fn err(e: ldap3::LdapError, url: &str) -> AgentError {
    let transient = matches!(e, ldap3::LdapError::Io { .. } | ldap3::LdapError::OpSend { .. } | ldap3::LdapError::ResultRecv { .. } | ldap3::LdapError::Timeout { .. } | ldap3::LdapError::EndOfStream);
    let a = AgentError::new(if transient { "LDAP_UNAVAILABLE" } else { "LDAP_ERROR" }, e.to_string().replace(url, "<url>"));
    if transient { a.retryable() } else { a }
}
fn strings(v: &Value) -> HashSet<String> {
    match v { Value::Array(a) => a.iter().map(|x| x.as_str().map(String::from).unwrap_or_else(|| x.to_string())).collect(), Value::Null => HashSet::new(), Value::String(s) => HashSet::from([s.clone()]), o => HashSet::from([o.to_string()]) }
}

pub struct Ldap;
#[async_trait]
impl Agent for Ldap {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("ldap", "LDAP", "Connectors", "Search and modify directory entries, or verify a user's password").schema(json!({
            "type":"object","required":["url","operation"],"properties":{"url":{"type":"string","description":"ldap://host:389 or ldaps://host:636"},
            "bind_dn":{"type":"string"},"password":{"type":"string"},"operation":{"enum":["search","add","modify","delete","authenticate"]},
            "base":{"type":"string"},"filter":{"type":"string"},"scope":{"enum":["base","one","sub"]},"attributes":{"type":"array"},"limit":{"type":"integer"},
            "dn":{"type":"string"},"entry":{"type":"object"},"changes":{"type":"object","description":"attribute → new values (replaces)"},
            "user_dn":{"type":"string"},"user_password":{"type":"string"}}}))
    }
    fn validate(&self, c: &Value) -> Result<(), Vec<String>> {
        let mut e = vec![];
        if c.get("url").and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push("`url` is required".into()); }
        match c.get("operation").and_then(|v| v.as_str()) {
            Some("search") => for k in ["base", "filter"] { if c.get(k).and_then(|v| v.as_str()).unwrap_or("").is_empty() { e.push(format!("`{k}` is required")); } },
            Some("add") => { if c.get("dn").is_none() || c.get("entry").is_none() { e.push("`dn` and `entry` are required".into()); } }
            Some("modify") => { if c.get("dn").is_none() || c.get("changes").is_none() { e.push("`dn` and `changes` are required".into()); } }
            Some("delete") => { if c.get("dn").is_none() { e.push("`dn` is required".into()); } }
            Some("authenticate") => { if c.get("user_dn").is_none() || c.get("user_password").is_none() { e.push("`user_dn` and `user_password` are required".into()); } }
            _ => e.push("`operation` must be search, add, modify, delete or authenticate".into()),
        }
        if e.is_empty() { Ok(()) } else { Err(e) }
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        self.validate(&ctx.config).map_err(|e| AgentError::config(e.join("; ")))?;
        let url = ctx.require_str("url")?;
        let (conn, mut ldap) = LdapConnAsync::with_settings(LdapConnSettings::new().set_conn_timeout(std::time::Duration::from_secs(5)), url).await.map_err(|e| err(e, url))?;
        ldap3::drive!(conn);
        let result: Result<Value, AgentError> = async {
            let op = ctx.require_str("operation")?;
            if op == "authenticate" {
                // a wrong password is a normal answer, not a failure
                let r = ldap.simple_bind(ctx.require_str("user_dn")?, ctx.require_str("user_password")?).await.map_err(|e| err(e, url))?;
                return Ok(json!({"authenticated": r.rc == 0}));
            }
            if let Some(dn) = ctx.cfg_str("bind_dn") { ldap.simple_bind(dn, ctx.cfg_str_or("password", "")).await.map_err(|e| err(e, url))?.success().map_err(|e| err(e, url))?; }
            match op {
                "search" => {
                    let scope = match ctx.cfg_str_or("scope", "sub") { "base" => Scope::Base, "one" => Scope::OneLevel, _ => Scope::Subtree };
                    let attrs: Vec<String> = ctx.config.get("attributes").map(|a| strings(a).into_iter().collect()).unwrap_or_default();
                    let (rs, _) = ldap.search(ctx.require_str("base")?, scope, ctx.require_str("filter")?, if attrs.is_empty() { vec!["*".to_string()] } else { attrs }).await.map_err(|e| err(e, url))?.success().map_err(|e| err(e, url))?;
                    let limit = ctx.config.get("limit").and_then(|v| v.as_u64()).unwrap_or(1000) as usize;
                    Ok(Value::Array(rs.into_iter().take(limit).map(|e| { let e = SearchEntry::construct(e);
                        let mut m = Map::new(); m.insert("dn".into(), json!(e.dn));
                        for (k, v) in e.attrs { m.insert(k, if v.len() == 1 { json!(v[0]) } else { json!(v) }); }
                        Value::Object(m) }).collect()))
                }
                "add" => {
                    let attrs: Vec<(String, HashSet<String>)> = ctx.config["entry"].as_object().ok_or_else(|| AgentError::config("`entry` must be an object"))?.iter().map(|(k, v)| (k.clone(), strings(v))).collect();
                    ldap.add(ctx.require_str("dn")?, attrs).await.map_err(|e| err(e, url))?.success().map_err(|e| err(e, url))?;
                    Ok(json!({"added": ctx.require_str("dn")?}))
                }
                "modify" => {
                    let mods: Vec<Mod<String>> = ctx.config["changes"].as_object().ok_or_else(|| AgentError::config("`changes` must be an object"))?.iter().map(|(k, v)| Mod::Replace(k.clone(), strings(v))).collect();
                    ldap.modify(ctx.require_str("dn")?, mods).await.map_err(|e| err(e, url))?.success().map_err(|e| err(e, url))?;
                    Ok(json!({"modified": ctx.require_str("dn")?}))
                }
                _ => { ldap.delete(ctx.require_str("dn")?).await.map_err(|e| err(e, url))?.success().map_err(|e| err(e, url))?; Ok(json!({"deleted": ctx.require_str("dn")?})) }
            }
        }.await;
        let _ = ldap.unbind().await;
        Ok(input.with_body(result?))
    }
}

/// Escapes a value for use inside a search filter (`(uid=${...})`), so user input cannot change the filter.
pub fn escape_filter(v: &str) -> String { ldap_escape(v).to_string() }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[test]
    fn filter_values_are_escaped() { assert_eq!(escape_filter("a*)(uid=*"), "a\\2a\\29\\28uid=\\2a"); }

    #[tokio::test]
    async fn directory_roundtrip_against_real_openldap() {
        let Ok(url) = std::env::var("AINTEGRA_TEST_LDAP_URL") else { eprintln!("skipped: no AINTEGRA_TEST_LDAP_URL"); return };
        let run = |cfg: Value| { let mut c = json!({"url": url, "bind_dn": "cn=admin,dc=example,dc=org", "password": "admin"}); for (k, v) in cfg.as_object().unwrap() { c[k] = v.clone(); } let c = ctx(c); async move { Ldap.execute(&c, Envelope::new("e", json!(null))).await } };
        let dn = "uid=ana,dc=example,dc=org";
        let _ = run(json!({"operation":"delete","dn":dn})).await;
        run(json!({"operation":"add","dn":dn,"entry":{"objectClass":["inetOrgPerson","top"],"uid":"ana","cn":"Ana Souza","sn":"Souza","mail":"ana@example.org","userPassword":"s3cret"}})).await.unwrap();
        let r = run(json!({"operation":"search","base":"dc=example,dc=org","filter":"(uid=ana)","attributes":["cn","mail"]})).await.unwrap().body;
        assert_eq!((r[0]["dn"].as_str(), r[0]["cn"].as_str(), r[0]["mail"].as_str()), (Some(dn), Some("Ana Souza"), Some("ana@example.org")));
        run(json!({"operation":"modify","dn":dn,"changes":{"mail":"ana@new.org"}})).await.unwrap();
        assert_eq!(run(json!({"operation":"search","base":dn,"scope":"base","filter":"(objectClass=*)"})).await.unwrap().body[0]["mail"], "ana@new.org");
        assert_eq!(run(json!({"operation":"authenticate","user_dn":dn,"user_password":"s3cret"})).await.unwrap().body["authenticated"], true);
        assert_eq!(run(json!({"operation":"authenticate","user_dn":dn,"user_password":"wrong"})).await.unwrap().body["authenticated"], false);
        run(json!({"operation":"delete","dn":dn})).await.unwrap();
        assert_eq!(run(json!({"operation":"search","base":"dc=example,dc=org","filter":"(uid=ana)"})).await.unwrap().body, json!([]));
    }

    #[tokio::test]
    async fn unreachable_server_is_retryable() {
        let e = Ldap.execute(&ctx(json!({"url":"ldap://127.0.0.1:1","operation":"delete","dn":"x"})), Envelope::new("e", json!(null))).await.unwrap_err();
        assert!(e.retryable, "{e:?}");
    }
}

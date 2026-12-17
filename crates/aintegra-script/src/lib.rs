//! Sandboxed JavaScript runtime (QuickJS): memory and CPU limits, no ambient I/O (BE-20).
use aintegra_core::script::{ScriptError, ScriptOutput, ScriptRuntime};
use async_trait::async_trait;
use rquickjs::{Context, Function, Runtime};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct QuickJs {
    pub memory_limit: usize,
    pub timeout: Duration,
}

impl Default for QuickJs {
    fn default() -> Self { Self { memory_limit: 16 * 1024 * 1024, timeout: Duration::from_millis(500) } }
}

fn looks_like_statements(code: &str) -> bool {
    let c = code.trim();
    if c.contains("return ") || c.contains("return;") || c.contains(';') || c.starts_with("//") { return true; }
    ["const ", "let ", "var ", "if", "while", "for", "do", "try", "throw", "switch", "function "].iter().any(|k| c.starts_with(k) && c[k.len()..].starts_with(|ch: char| !ch.is_alphanumeric() && ch != '_' || k.ends_with(' ')))
}

impl QuickJs {
    pub fn eval_sync(&self, code: &str, scope: &Value) -> Result<ScriptOutput, ScriptError> {
        let rt = Runtime::new().map_err(|e| ScriptError(e.to_string()))?;
        rt.set_memory_limit(self.memory_limit);
        rt.set_max_stack_size(512 * 1024);
        let deadline = Instant::now() + self.timeout;
        rt.set_interrupt_handler(Some(Box::new(move || Instant::now() > deadline)));
        let ctx = Context::full(&rt).map_err(|e| ScriptError(e.to_string()))?;
        let logs: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
        let body = if looks_like_statements(code) { code.to_string() } else { format!("return ({});", code.trim().trim_end_matches(';')) };
        let program = format!(
            r#"(function(){{
  const S = JSON.parse(__scope);
  const log = {{ debug:(...a)=>__log('DEBUG',a.map(x=>typeof x==='string'?x:JSON.stringify(x)).join(' ')), info:(...a)=>__log('INFO',a.map(x=>typeof x==='string'?x:JSON.stringify(x)).join(' ')), warn:(...a)=>__log('WARN',a.map(x=>typeof x==='string'?x:JSON.stringify(x)).join(' ')), error:(...a)=>__log('ERROR',a.map(x=>typeof x==='string'?x:JSON.stringify(x)).join(' ')) }};
  const fn = function(body,headers,props,vars,secrets,item,env,log){{ {body} }};
  const r = fn.call(null,S.body,S.headers,S.props,S.vars,S.secrets,S.item,S.env,log);
  return JSON.stringify({{ r: r === undefined ? null : r, p: S.props }});
}})()"#
        );
        let scope_s = scope.to_string();
        let logs2 = logs.clone();
        let out: Result<String, String> = ctx.with(|ctx| {
            let g = ctx.globals();
            g.set("__scope", scope_s).map_err(|e| e.to_string())?;
            let f = Function::new(ctx.clone(), move |lvl: String, msg: String| { logs2.lock().unwrap().push((lvl, msg)); })
                .map_err(|e| e.to_string())?;
            g.set("__log", f).map_err(|e| e.to_string())?;
            ctx.eval::<String, _>(program.as_str()).map_err(|e| {
                let caught = ctx.catch();
                let detail = caught.as_exception().map(|x| x.message().unwrap_or_default()).unwrap_or_else(|| e.to_string());
                if Instant::now() > deadline { "script timed out".to_string() } else { detail }
            })
        });
        let s = out.map_err(ScriptError)?;
        let v: Value = serde_json::from_str(&s).map_err(|e| ScriptError(e.to_string()))?;
        let logs = logs.lock().unwrap().clone();
        Ok(ScriptOutput { value: v.get("r").cloned().unwrap_or(Value::Null), props: v.get("p").cloned().unwrap_or(json!({})), logs })
    }
}

#[async_trait]
impl ScriptRuntime for QuickJs {
    async fn eval(&self, code: &str, scope: Value) -> Result<ScriptOutput, ScriptError> {
        let me = self.clone();
        let code = code.to_string();
        tokio::task::spawn_blocking(move || me.eval_sync(&code, &scope))
            .await
            .map_err(|e| ScriptError(e.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn scope() -> Value { json!({"body": {"total": 1280.5, "items": [{"qty": 2, "price": 10}, {"qty": 1, "price": 5}]}, "headers": {}, "props": {}, "vars": {"n": 2}, "secrets": {}, "item": null, "env": {}}) }

    #[test] fn expression() {
        let o = QuickJs::default().eval_sync("body.total > 1000", &scope()).unwrap();
        assert_eq!(o.value, json!(true));
    }
    #[test] fn statements_logs_and_props() {
        let o = QuickJs::default().eval_sync("const t = body.items.reduce((s,i)=>s+i.qty*i.price,0);\nlog.info('total', t);\nprops.orderTotal = t;\nreturn {t};", &scope()).unwrap();
        assert_eq!(o.value, json!({"t": 25}));
        assert_eq!(o.props["orderTotal"], json!(25));
        assert_eq!(o.logs, vec![("INFO".to_string(), "total 25".to_string())]);
    }
    #[test] fn infinite_loop_is_interrupted() {
        let rt = QuickJs { timeout: Duration::from_millis(100), ..Default::default() };
        let e = rt.eval_sync("while(true){}", &scope()).unwrap_err();
        assert!(e.0.contains("timed out") || e.0.to_lowercase().contains("interrupt"), "{}", e.0);
    }
    #[test] fn memory_bomb_is_limited() {
        let rt = QuickJs { memory_limit: 4 * 1024 * 1024, ..Default::default() };
        assert!(rt.eval_sync("const a=[]; while(true){a.push('x'.repeat(100000));}", &scope()).is_err());
    }
    #[test] fn no_ambient_io() {
        let o = QuickJs::default().eval_sync("typeof require + typeof process + typeof fetch + typeof XMLHttpRequest", &scope()).unwrap();
        assert_eq!(o.value, json!("undefinedundefinedundefinedundefined"));
    }
    #[test] fn syntax_error_reports() { assert!(QuickJs::default().eval_sync("body.(", &scope()).is_err()); }
    #[tokio::test] async fn async_trait_works() {
        let o = QuickJs::default().eval("vars.n * 21", scope()).await.unwrap();
        assert_eq!(o.value, json!(42));
    }
}

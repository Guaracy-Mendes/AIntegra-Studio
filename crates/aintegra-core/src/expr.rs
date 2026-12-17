//! `${…}` expression interpolation (PRD §10.3).
//!
//! * `${prop.name}`, `${var.name}`, `${global.name}`, `${secret.name}`, `${task.<id>.output.path}`,
//!   `${body.a.b[0]}`, `${header.x}`, `${env.NAME}`, plus any loop scope variable (e.g. `${item.sku}`).
//! * Coalesce chain: `${prop.a | var.b | 'literal'}` — first defined (non-null) wins.
//! * Whole-string single reference keeps its JSON type; otherwise values are stringified.
//! * `$${` is an escaped literal `${`.
//! * `{{ … }}` (whole string) is an inline script, evaluated through the supplied callback.
use serde_json::{Map, Value};

#[derive(Debug, Clone, Default)]
pub struct ExprCtx {
    pub props: Value,
    pub vars: Value,
    pub globals: Value,
    pub secrets: Value,
    pub body: Value,
    pub headers: Value,
    pub env: Value,
    /// `{ "<task id>": { "output": … } }`
    pub tasks: Value,
    /// Extra scope variables such as the loop `item`.
    pub scope: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OnMissing { #[default] Error, Empty }

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ExprError {
    #[error("unresolved reference: ${{{0}}}")]
    Unresolved(String),
    #[error("unterminated ${{ expression in: {0}")]
    Unterminated(String),
    #[error("inline script not available here: {0}")]
    NoScript(String),
    #[error("inline script failed: {0}")]
    Script(String),
}

/// What a resolution touched: used for masking and for "where used" analysis.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Resolved string values of secrets (to be masked everywhere).
    pub secrets: Vec<String>,
    pub refs: Vec<String>,
}

pub type ScriptFn<'a> = &'a (dyn Fn(&str) -> Result<Value, String> + Sync);

pub struct Interp<'a> {
    pub ctx: &'a ExprCtx,
    pub on_missing: OnMissing,
    pub script: Option<ScriptFn<'a>>,
}

#[derive(Debug)]
enum Piece { Lit(String), Ref(String) }

fn tokenize(s: &str) -> Result<Vec<Piece>, ExprError> {
    let b: Vec<char> = s.chars().collect();
    let (mut i, mut lit, mut out) = (0, String::new(), vec![]);
    while i < b.len() {
        if b[i] == '$' && b.get(i + 1) == Some(&'$') && b.get(i + 2) == Some(&'{') {
            lit.push_str("${");
            i += 3;
        } else if b[i] == '$' && b.get(i + 1) == Some(&'{') {
            let mut j = i + 2;
            let mut quote: Option<char> = None;
            let mut found = false;
            while j < b.len() {
                let c = b[j];
                match quote {
                    Some(q) => { if c == q { quote = None; } }
                    None => {
                        if c == '\'' || c == '"' { quote = Some(c); }
                        else if c == '}' { found = true; break; }
                    }
                }
                j += 1;
            }
            if !found { return Err(ExprError::Unterminated(s.to_string())); }
            if !lit.is_empty() { out.push(Piece::Lit(std::mem::take(&mut lit))); }
            out.push(Piece::Ref(b[i + 2..j].iter().collect::<String>().trim().to_string()));
            i = j + 1;
        } else {
            lit.push(b[i]);
            i += 1;
        }
    }
    if !lit.is_empty() { out.push(Piece::Lit(lit)); }
    Ok(out)
}

fn split_alts(s: &str) -> Vec<String> {
    let (mut out, mut cur, mut quote) = (vec![], String::new(), None::<char>);
    for c in s.chars() {
        match quote {
            Some(q) => { cur.push(c); if c == q { quote = None; } }
            None => match c {
                '\'' | '"' => { quote = Some(c); cur.push(c); }
                '|' => { out.push(cur.trim().to_string()); cur.clear(); }
                _ => cur.push(c),
            },
        }
    }
    out.push(cur.trim().to_string());
    out
}

fn path_get<'v>(mut v: &'v Value, path: &str) -> Option<&'v Value> {
    let mut seg = String::new();
    let mut parts: Vec<String> = vec![];
    for c in path.chars() {
        match c {
            '.' => { if !seg.is_empty() { parts.push(std::mem::take(&mut seg)); } }
            '[' => { if !seg.is_empty() { parts.push(std::mem::take(&mut seg)); } }
            ']' => { if !seg.is_empty() { parts.push(std::mem::take(&mut seg)); } }
            _ => seg.push(c),
        }
    }
    if !seg.is_empty() { parts.push(seg); }
    for p in parts {
        v = match v {
            Value::Object(m) => m.get(&p)?,
            Value::Array(a) => a.get(p.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(v)
}

impl<'a> Interp<'a> {
    pub fn new(ctx: &'a ExprCtx) -> Self { Self { ctx, on_missing: OnMissing::Error, script: None } }
    pub fn with_script(mut self, f: ScriptFn<'a>) -> Self { self.script = Some(f); self }
    pub fn on_missing(mut self, m: OnMissing) -> Self { self.on_missing = m; self }

    fn root(&self, name: &str) -> Option<(&'a Value, bool)> {
        let c = self.ctx;
        Some(match name {
            "prop" | "property" | "props" => (&c.props, false),
            "var" | "vars" | "local" => (&c.vars, false),
            "global" => (&c.globals, false),
            "secret" | "secrets" => (&c.secrets, true),
            "body" => (&c.body, false),
            "header" | "headers" => (&c.headers, false),
            "env" => (&c.env, false),
            "task" => (&c.tasks, false),
            _ => return None,
        })
    }

    fn lookup(&self, expr: &str, rep: &mut Report) -> Option<Value> {
        let (head, rest) = match expr.find(|c| c == '.' || c == '[') {
            Some(i) => (&expr[..i], expr[i..].trim_start_matches('.')),
            None => (expr, ""),
        };
        let (root, secure) = match self.root(head) {
            Some(r) => r,
            None => {
                // scope variable (loop item, …) — the head itself is a key of `scope`
                let v = path_get(&self.ctx.scope, expr)?;
                return if v.is_null() { None } else { Some(v.clone()) };
            }
        };
        let v = if rest.is_empty() { root } else { path_get(root, rest)? };
        if v.is_null() { return None; }
        if secure {
            match v { Value::String(s) => rep.secrets.push(s.clone()), o => rep.secrets.push(o.to_string()) }
        }
        Some(v.clone())
    }

    fn eval_ref(&self, expr: &str, rep: &mut Report) -> Result<Option<Value>, ExprError> {
        for alt in split_alts(expr) {
            if alt.len() >= 2 && ((alt.starts_with('\'') && alt.ends_with('\'')) || (alt.starts_with('"') && alt.ends_with('"'))) {
                return Ok(Some(Value::String(alt[1..alt.len() - 1].to_string())));
            }
            if let Ok(n) = alt.parse::<f64>() { return Ok(Some(serde_json::json!(n))); }
            if alt == "true" || alt == "false" { return Ok(Some(Value::Bool(alt == "true"))); }
            rep.refs.push(alt.clone());
            if let Some(v) = self.lookup(&alt, rep) { return Ok(Some(v)); }
        }
        Ok(None)
    }

    /// Resolve one string (type-preserving for a lone reference).
    pub fn resolve_str(&self, s: &str, rep: &mut Report) -> Result<Value, ExprError> {
        let t = s.trim();
        if t.starts_with("{{") && t.ends_with("}}") && t.len() >= 4 {
            let code = t[2..t.len() - 2].trim();
            let f = self.script.ok_or_else(|| ExprError::NoScript(code.to_string()))?;
            return f(code).map_err(ExprError::Script);
        }
        if !s.contains("${") { return Ok(Value::String(s.to_string())); }
        let pieces = tokenize(s)?;
        if pieces.len() == 1 {
            if let Piece::Ref(r) = &pieces[0] {
                return match self.eval_ref(r, rep)? {
                    Some(v) => Ok(v),
                    None => self.missing(r),
                };
            }
        }
        let mut out = String::new();
        for p in pieces {
            match p {
                Piece::Lit(l) => out.push_str(&l),
                Piece::Ref(r) => match self.eval_ref(&r, rep)? {
                    Some(Value::String(x)) => out.push_str(&x),
                    Some(v) => out.push_str(&v.to_string()),
                    None => if let Value::String(x) = self.missing(&r)? { out.push_str(&x) },
                },
            }
        }
        Ok(Value::String(out))
    }

    fn missing(&self, r: &str) -> Result<Value, ExprError> {
        match self.on_missing {
            OnMissing::Error => Err(ExprError::Unresolved(r.to_string())),
            OnMissing::Empty => Ok(Value::String(String::new())),
        }
    }

    /// Recursively resolve every string inside a JSON config.
    pub fn resolve_value(&self, v: &Value, rep: &mut Report) -> Result<Value, ExprError> {
        Ok(match v {
            Value::String(s) => self.resolve_str(s, rep)?,
            Value::Array(a) => Value::Array(a.iter().map(|x| self.resolve_value(x, rep)).collect::<Result<_, _>>()?),
            Value::Object(m) => {
                let mut o = Map::new();
                for (k, x) in m { o.insert(k.clone(), self.resolve_value(x, rep)?); }
                Value::Object(o)
            }
            other => other.clone(),
        })
    }
}

/// Static analysis: every `${…}` reference (all alternatives) found in a JSON value.
pub fn scan_refs(v: &Value) -> Vec<String> {
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::String(s) => {
                if let Ok(ps) = tokenize(s) {
                    for p in ps { if let Piece::Ref(r) = p { for a in split_alts(&r) { if !a.starts_with('\'') && !a.starts_with('"') { out.push(a); } } } }
                }
            }
            Value::Array(a) => a.iter().for_each(|x| walk(x, out)),
            Value::Object(m) => m.values().for_each(|x| walk(x, out)),
            _ => {}
        }
    }
    let mut out = vec![];
    walk(v, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx() -> ExprCtx {
        ExprCtx {
            props: json!({"topic": "orders.created", "crm": {"baseUrl": "https://crm"}}),
            vars: json!({"orderId": "SO-1", "n": 3}),
            secrets: json!({"crm": {"key": "sk_live_9"}}),
            body: json!({"total": 12.5, "items": [{"sku": "A"}, {"sku": "B"}]}),
            scope: json!({"item": {"sku": "Z"}}),
            tasks: json!({"c1": {"output": {"customer": {"id": "C-1"}}}}),
            ..Default::default()
        }
    }
    fn r(s: &str) -> Result<Value, ExprError> { let c = ctx(); Interp::new(&c).resolve_str(s, &mut Report::default()) }

    #[test] fn literal_passthrough() { assert_eq!(r("hello").unwrap(), json!("hello")); }
    #[test] fn single_ref_keeps_type() { assert_eq!(r("${body.total}").unwrap(), json!(12.5)); assert_eq!(r("${var.n}").unwrap(), json!(3)); }
    #[test] fn interpolation_stringifies() { assert_eq!(r("${prop.crm.baseUrl}/x/${var.orderId}").unwrap(), json!("https://crm/x/SO-1")); }
    #[test] fn coalesce_first_defined_wins() {
        assert_eq!(r("${prop.topic | var.topic}").unwrap(), json!("orders.created"));
        assert_eq!(r("${var.topic | prop.topic}").unwrap(), json!("orders.created"));
        assert_eq!(r("${var.nope | prop.nope | 'default'}").unwrap(), json!("default"));
    }
    #[test] fn array_index_and_task_output() {
        assert_eq!(r("${body.items[1].sku}").unwrap(), json!("B"));
        assert_eq!(r("${task.c1.output.customer.id}").unwrap(), json!("C-1"));
        assert_eq!(r("${item.sku}").unwrap(), json!("Z"));
    }
    #[test] fn escape_dollar() { assert_eq!(r("$${not.a.ref}").unwrap(), json!("${not.a.ref}")); }
    #[test] fn missing_is_error_or_empty() {
        assert!(matches!(r("${var.nope}"), Err(ExprError::Unresolved(_))));
        let c = ctx();
        let v = Interp::new(&c).on_missing(OnMissing::Empty).resolve_str("a${var.nope}b", &mut Report::default()).unwrap();
        assert_eq!(v, json!("ab"));
    }
    #[test] fn secrets_are_reported() {
        let c = ctx(); let mut rep = Report::default();
        let v = Interp::new(&c).resolve_str("Bearer ${secret.crm.key}", &mut rep).unwrap();
        assert_eq!(v, json!("Bearer sk_live_9"));
        assert_eq!(rep.secrets, vec!["sk_live_9".to_string()]);
    }
    #[test] fn unterminated_is_error() { assert!(matches!(r("${body.total"), Err(ExprError::Unterminated(_)))); }
    #[test] fn inline_script_uses_callback() {
        let c = ctx();
        let f = |code: &str| -> Result<Value, String> { Ok(json!(format!("ran:{code}"))) };
        let v = Interp::new(&c).with_script(&f).resolve_str("{{ body.total * 2 }}", &mut Report::default()).unwrap();
        assert_eq!(v, json!("ran:body.total * 2"));
        assert!(matches!(r("{{ 1 }}"), Err(ExprError::NoScript(_))));
    }
    #[test] fn resolves_nested_json_and_scans_refs() {
        let c = ctx();
        let cfg = json!({"a": ["${var.orderId}", 1], "b": {"c": "${prop.topic | 'x'}"}});
        let out = Interp::new(&c).resolve_value(&cfg, &mut Report::default()).unwrap();
        assert_eq!(out, json!({"a": ["SO-1", 1], "b": {"c": "orders.created"}}));
        let mut refs = scan_refs(&cfg); refs.sort();
        assert_eq!(refs, vec!["prop.topic", "var.orderId"]);
    }
}

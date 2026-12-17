use serde_json::{Map, Value};

pub const MASK: &str = "••••••";

/// Masks secrets in any JSON before it is stored, logged or returned.
/// Value-based (exact resolved secret values) and key-based (password, token, authorization…).
#[derive(Debug, Clone, Default)]
pub struct Masker {
    secrets: Vec<String>,
}

fn sensitive_key(k: &str) -> bool {
    let k = k.to_ascii_lowercase();
    ["password", "passwd", "secret", "token", "authorization", "api_key", "apikey", "api-key", "x-api-key"]
        .iter()
        .any(|p| k.contains(p))
}

impl Masker {
    pub fn new() -> Self { Self::default() }
    pub fn add(&mut self, secret: impl Into<String>) {
        let s = secret.into();
        if s.len() >= 3 && !self.secrets.contains(&s) { self.secrets.push(s); }
    }
    pub fn extend(&mut self, it: impl IntoIterator<Item = String>) { for s in it { self.add(s); } }

    pub fn mask_str(&self, s: &str) -> String {
        let mut out = s.to_string();
        for sec in &self.secrets { if out.contains(sec.as_str()) { out = out.replace(sec.as_str(), MASK); } }
        out
    }

    pub fn mask_value(&self, v: &Value) -> Value {
        match v {
            Value::String(s) => Value::String(self.mask_str(s)),
            Value::Array(a) => Value::Array(a.iter().map(|x| self.mask_value(x)).collect()),
            Value::Object(m) => {
                let mut o = Map::new();
                for (k, x) in m {
                    if sensitive_key(k) && !x.is_null() && !matches!(x, Value::Object(_) | Value::Array(_)) {
                        o.insert(k.clone(), Value::String(MASK.into()));
                    } else {
                        o.insert(k.clone(), self.mask_value(x));
                    }
                }
                Value::Object(o)
            }
            other => other.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn masks_by_value_and_key() {
        let mut m = Masker::new();
        m.add("sk_live_123");
        let v = json!({"url": "https://x/?k=sk_live_123", "headers": {"Authorization": "Bearer zzz"}, "ok": 1});
        let out = m.mask_value(&v);
        assert_eq!(out["url"], "https://x/?k=••••••");
        assert_eq!(out["headers"]["Authorization"], MASK);
        assert_eq!(out["ok"], 1);
    }
}

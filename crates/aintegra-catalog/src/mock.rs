use serde_json::{json, Map, Value};

/// Deterministic example value for a (dereferenced) JSON Schema. Used for mock data and schema previews.
pub fn mock_from_schema(s: &Value) -> Value {
    if let Some(e) = s.get("example") { return e.clone(); }
    if let Some(d) = s.get("default") { return d.clone(); }
    if let Some(Value::Array(e)) = s.get("enum") { return e.first().cloned().unwrap_or(Value::Null); }
    if let Some(Value::Array(a)) = s.get("oneOf").or_else(|| s.get("anyOf")) { return a.first().map(mock_from_schema).unwrap_or(Value::Null); }
    if let Some(Value::Array(a)) = s.get("allOf") {
        let mut o = Map::new();
        for p in a { if let Value::Object(m) = mock_from_schema(p) { o.extend(m); } }
        return Value::Object(o);
    }
    let ty = s.get("type").and_then(|t| t.as_str()).or_else(|| s.get("properties").map(|_| "object"));
    match ty {
        Some("object") => {
            let mut o = Map::new();
            if let Some(Value::Object(p)) = s.get("properties") { for (k, v) in p { o.insert(k.clone(), mock_from_schema(v)); } }
            Value::Object(o)
        }
        Some("array") => json!([s.get("items").map(mock_from_schema).unwrap_or(Value::Null)]),
        Some("integer") => json!(s.get("minimum").and_then(|m| m.as_i64()).unwrap_or(1)),
        Some("number") => json!(s.get("minimum").and_then(|m| m.as_f64()).unwrap_or(1.5)),
        Some("boolean") => json!(true),
        Some("string") => match s.get("format").and_then(|f| f.as_str()) {
            Some("date-time") => json!("2025-01-01T00:00:00Z"), Some("date") => json!("2025-01-01"),
            Some("email") => json!("user@example.com"), Some("uuid") => json!("00000000-0000-4000-8000-000000000000"),
            Some("uri") | Some("url") => json!("https://example.com"), _ => json!("string"),
        },
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mocks_nested_objects() {
        let m = mock_from_schema(&json!({"type":"object","properties":{"id":{"type":"integer"},"s":{"enum":["a","b"]},"t":{"type":"array","items":{"type":"string","format":"email"}},"x":{"example":42}}}));
        assert_eq!(m, json!({"id":1,"s":"a","t":["user@example.com"],"x":42}));
    }
}

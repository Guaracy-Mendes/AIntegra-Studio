//! Format agent: any payload format ⇄ JSON (BE-10). XML mapping: attributes → `@attr`, text → `#text`,
//! repeated elements → arrays (or forced by `array_hints`), namespaces optionally stripped.
use aintegra_agent_sdk::{Agent, AgentCtx, AgentDescriptor, Registry};
use aintegra_core::{AgentError, Envelope};
use async_trait::async_trait;
use quick_xml::{events::Event, Reader};
use serde_json::{json, Map, Value};

pub fn register(r: &mut Registry) { r.register(FormatAgent); }

pub struct FormatAgent;

#[async_trait]
impl Agent for FormatAgent {
    fn descriptor(&self) -> AgentDescriptor {
        AgentDescriptor::new("data.format", "Format (⇄ JSON)", "Data", "Translate XML, CSV, YAML, SOAP, form, text ⇄ JSON").schema(json!({
            "type": "object", "required": ["direction", "format"],
            "properties": {
                "direction": {"enum": ["to_json", "from_json"]},
                "format": {"enum": ["xml", "csv", "yaml", "soap", "form", "text", "json"]},
                "array_hints": {"type": "array", "items": {"type": "string"}, "description": "XML elements that are always arrays"},
                "strip_namespaces": {"type": "boolean"}, "root": {"type": "string"},
                "delimiter": {"type": "string"}, "infer_types": {"type": "boolean"}
            }}))
    }
    async fn execute(&self, ctx: &AgentCtx, input: Envelope) -> Result<Envelope, AgentError> {
        let dir = ctx.require_str("direction")?.to_string();
        let fmt = ctx.require_str("format")?.to_ascii_lowercase();
        let body = match dir.as_str() {
            "to_json" => to_json(&fmt, &input.body, &ctx.config)?,
            "from_json" => Value::String(from_json(&fmt, &input.body, &ctx.config)?),
            d => return Err(AgentError::config(format!("unknown direction `{d}`"))),
        };
        let mut out = input.with_body(body);
        if dir == "to_json" { out.headers.insert("content-type-original".into(), json!(fmt)); }
        Ok(out)
    }
}

fn bad(fmt: &str, e: impl std::fmt::Display) -> AgentError { AgentError::new("FORMAT_ERROR", format!("invalid {fmt} payload: {e}")) }

pub fn to_json(fmt: &str, body: &Value, cfg: &Value) -> Result<Value, AgentError> {
    let text = |b: &Value| -> Option<String> { b.as_str().map(|s| s.to_string()) };
    match fmt {
        "json" => match body { Value::String(s) => serde_json::from_str(s).map_err(|e| bad(fmt, e)), v => Ok(v.clone()) },
        "text" => Ok(match body { Value::String(_) => body.clone(), v => Value::String(v.to_string()) }),
        _ if !body.is_string() => Ok(body.clone()), // already structured
        "xml" | "soap" => {
            let hints: Vec<String> = cfg.get("array_hints").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
            let strip = cfg.get("strip_namespaces").and_then(|v| v.as_bool()).unwrap_or(fmt == "soap");
            let v = xml_to_json(&text(body).unwrap(), &hints, strip).map_err(|e| bad(fmt, e))?;
            if fmt == "soap" { Ok(v.pointer("/Envelope/Body").cloned().unwrap_or(v)) } else { Ok(v) }
        }
        "csv" => {
            let delim = cfg.get("delimiter").and_then(|v| v.as_str()).and_then(|s| s.bytes().next()).unwrap_or(b',');
            let infer = cfg.get("infer_types").and_then(|v| v.as_bool()).unwrap_or(true);
            let csv_text = text(body).unwrap();
            let mut rd = csv::ReaderBuilder::new().delimiter(delim).flexible(true).from_reader(csv_text.as_bytes());
            let headers = rd.headers().map_err(|e| bad(fmt, e))?.clone();
            let mut rows = vec![];
            for rec in rd.records() {
                let rec = rec.map_err(|e| bad(fmt, e))?;
                let mut m = Map::new();
                for (h, v) in headers.iter().zip(rec.iter()) { m.insert(h.to_string(), if infer { infer_scalar(v) } else { json!(v) }); }
                rows.push(Value::Object(m));
            }
            Ok(Value::Array(rows))
        }
        "yaml" => serde_yaml::from_str::<Value>(&text(body).unwrap()).map_err(|e| bad(fmt, e)),
        "form" => {
            let pairs: Vec<(String, String)> = serde_urlencoded::from_str(&text(body).unwrap()).map_err(|e| bad(fmt, e))?;
            let mut m = Map::new();
            for (k, v) in pairs {
                match m.get_mut(&k) {
                    Some(Value::Array(a)) => a.push(json!(v)),
                    Some(old) => { let o = old.take(); *old = json!([o, v]); }
                    None => { m.insert(k, json!(v)); }
                }
            }
            Ok(Value::Object(m))
        }
        other => Err(AgentError::config(format!("unsupported format `{other}`"))),
    }
}

pub fn from_json(fmt: &str, body: &Value, cfg: &Value) -> Result<String, AgentError> {
    match fmt {
        "json" => Ok(serde_json::to_string_pretty(body).unwrap_or_default()),
        "text" => Ok(match body { Value::String(s) => s.clone(), v => v.to_string() }),
        "yaml" => serde_yaml::to_string(body).map_err(|e| bad(fmt, e)),
        "xml" | "soap" => {
            let root = cfg.get("root").and_then(|v| v.as_str()).unwrap_or("root");
            let inner = json_to_xml(body, root);
            if fmt == "soap" { Ok(format!("<soap:Envelope xmlns:soap=\"http://schemas.xmlsoap.org/soap/envelope/\"><soap:Body>{inner}</soap:Body></soap:Envelope>")) } else { Ok(inner) }
        }
        "csv" => {
            let rows = body.as_array().ok_or_else(|| bad(fmt, "expected an array of objects"))?;
            let mut headers: Vec<String> = vec![];
            for r in rows { if let Some(m) = r.as_object() { for k in m.keys() { if !headers.contains(k) { headers.push(k.clone()); } } } }
            let mut w = csv::WriterBuilder::new().terminator(csv::Terminator::Any(b'\n')).from_writer(vec![]);
            w.write_record(&headers).map_err(|e| bad(fmt, e))?;
            for r in rows {
                let rec: Vec<String> = headers.iter().map(|h| match r.get(h) { Some(Value::String(s)) => s.clone(), Some(Value::Null) | None => String::new(), Some(v) => v.to_string() }).collect();
                w.write_record(&rec).map_err(|e| bad(fmt, e))?;
            }
            String::from_utf8(w.into_inner().map_err(|e| bad(fmt, e))?).map_err(|e| bad(fmt, e))
        }
        "form" => {
            let m = body.as_object().ok_or_else(|| bad(fmt, "expected an object"))?;
            let mut pairs = vec![];
            for (k, v) in m {
                match v {
                    Value::Array(a) => for x in a { pairs.push((k.clone(), scalar_str(x))); },
                    other => pairs.push((k.clone(), scalar_str(other))),
                }
            }
            serde_urlencoded::to_string(pairs).map_err(|e| bad(fmt, e))
        }
        other => Err(AgentError::config(format!("unsupported format `{other}`"))),
    }
}

fn scalar_str(v: &Value) -> String { match v { Value::String(s) => s.clone(), Value::Null => String::new(), o => o.to_string() } }

fn infer_scalar(s: &str) -> Value {
    if s.is_empty() { return Value::Null; }
    if let Ok(i) = s.parse::<i64>() { if i.to_string() == s { return json!(i); } }
    if let Ok(f) = s.parse::<f64>() { if s.contains('.') && !s.ends_with('.') { return json!(f); } }
    match s { "true" => json!(true), "false" => json!(false), _ => json!(s) }
}

// ---------------- XML ----------------
struct Node { name: String, obj: Map<String, Value>, text: String, has_children: bool }

fn local(name: &str, strip: bool) -> String { if strip { name.rsplit(':').next().unwrap_or(name).to_string() } else { name.to_string() } }

fn finish(n: Node) -> Value {
    if n.obj.is_empty() && !n.has_children {
        let t = n.text.trim();
        return if t.is_empty() { Value::Null } else { Value::String(t.to_string()) };
    }
    let mut o = n.obj;
    let t = n.text.trim();
    if !t.is_empty() { o.insert("#text".into(), Value::String(t.to_string())); }
    Value::Object(o)
}

fn add_child(parent: &mut Node, name: String, v: Value, hints: &[String]) {
    parent.has_children = true;
    match parent.obj.get_mut(&name) {
        Some(Value::Array(a)) => a.push(v),
        Some(old) => { let o = old.take(); *old = Value::Array(vec![o, v]); }
        None => { parent.obj.insert(name.clone(), if hints.contains(&name) { Value::Array(vec![v]) } else { v }); }
    }
}

pub fn xml_to_json(xml: &str, hints: &[String], strip_ns: bool) -> Result<Value, String> {
    let mut rd = Reader::from_str(xml);
    let mut stack: Vec<Node> = vec![Node { name: "#doc".into(), obj: Map::new(), text: String::new(), has_children: false }];
    loop {
        let ev = rd.read_event().map_err(|e| e.to_string())?;
        match ev {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let name = local(e.name().as_ref(), strip_ns);
                let mut obj = Map::new();
                for a in e.attributes().flatten() {
                    let k = a.key.as_ref().to_string();
                    if strip_ns && (k == "xmlns" || k.starts_with("xmlns:")) { continue; }
                    let v = a.normalized_value(quick_xml::XmlVersion::Implicit1_0).map_err(|e| e.to_string())?.to_string();
                    obj.insert(format!("@{}", local(&k, strip_ns)), Value::String(v));
                }
                let node = Node { name: name.clone(), obj, text: String::new(), has_children: false };
                if matches!(ev, Event::Empty(_)) {
                    let v = finish(node);
                    add_child(stack.last_mut().unwrap(), name, v, hints);
                } else { stack.push(node); }
            }
            Event::End(_) => {
                let n = stack.pop().ok_or("unbalanced xml")?;
                let name = n.name.clone();
                let v = finish(n);
                add_child(stack.last_mut().ok_or("unbalanced xml")?, name, v, hints);
            }
            Event::Text(t) => { let s = t.xml10_content(); let s = quick_xml::escape::unescape(&s).map_err(|e| e.to_string())?; stack.last_mut().unwrap().text.push_str(&s); }
            Event::CData(c) => { stack.last_mut().unwrap().text.push_str(&c.xml10_content()); }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() != 1 { return Err("unclosed element".into()); }
    let doc = stack.pop().unwrap();
    if doc.obj.is_empty() { return Err("empty document".into()); }
    Ok(Value::Object(doc.obj))
}

fn xml_esc(s: &str) -> String { s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;") }

pub fn json_to_xml(v: &Value, root: &str) -> String {
    // A single-key object is rendered with that key as root element.
    if let Value::Object(m) = v { if m.len() == 1 { let (k, x) = m.iter().next().unwrap(); if !k.starts_with('@') && k != "#text" { return elem(k, x); } } }
    elem(root, v)
}

fn elem(name: &str, v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().map(|x| elem(name, x)).collect(),
        Value::Object(m) => {
            let attrs: String = m.iter().filter(|(k, _)| k.starts_with('@')).map(|(k, x)| format!(" {}=\"{}\"", &k[1..], xml_esc(&scalar_str(x)))).collect();
            let text = m.get("#text").map(scalar_str).map(|t| xml_esc(&t)).unwrap_or_default();
            let kids: String = m.iter().filter(|(k, _)| !k.starts_with('@') && *k != "#text").map(|(k, x)| elem(k, x)).collect();
            format!("<{name}{attrs}>{text}{kids}</{name}>")
        }
        Value::Null => format!("<{name}/>"),
        other => format!("<{name}>{}</{name}>", xml_esc(&scalar_str(other))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;

    #[test]
    fn xml_attrs_text_arrays() {
        let v = xml_to_json(r#"<order id="7"><item>A</item><item>B</item><note/><total cur="EUR">12.5</total></order>"#, &[], false).unwrap();
        assert_eq!(v, json!({"order": {"@id": "7", "item": ["A", "B"], "note": null, "total": {"@cur": "EUR", "#text": "12.5"}}}));
    }
    #[test] fn xml_array_hint_forces_single_element_array() {
        let v = xml_to_json("<o><item>A</item></o>", &["item".into()], false).unwrap();
        assert_eq!(v, json!({"o": {"item": ["A"]}}));
    }
    #[test] fn xml_roundtrip() {
        let j = json!({"order": {"@id": "7", "item": ["A", "B"], "total": "12.5"}});
        let x = json_to_xml(&j, "root");
        assert_eq!(xml_to_json(&x, &[], false).unwrap(), j);
    }
    #[test] fn soap_unwraps_body() {
        let x = r#"<soap:Envelope xmlns:soap="http://s"><soap:Body><getCustomer><id>C-1</id></getCustomer></soap:Body></soap:Envelope>"#;
        let v = to_json("soap", &json!(x), &json!({})).unwrap();
        assert_eq!(v, json!({"getCustomer": {"id": "C-1"}}));
    }
    #[test] fn csv_infers_types_and_roundtrips() {
        let v = to_json("csv", &json!("sku,qty,price\nA,2,1.5\nB,1,\n"), &json!({})).unwrap();
        assert_eq!(v, json!([{"sku": "A", "qty": 2, "price": 1.5}, {"sku": "B", "qty": 1, "price": null}]));
        let s = from_json("csv", &v, &json!({})).unwrap();
        assert!(s.starts_with("sku,qty,price\nA,2,1.5"), "{s:?}");
    }
    #[test] fn yaml_and_form() {
        assert_eq!(to_json("yaml", &json!("a: 1\nb: [x, y]"), &json!({})).unwrap(), json!({"a": 1, "b": ["x", "y"]}));
        assert_eq!(to_json("form", &json!("a=1&a=2&b=x%20y"), &json!({})).unwrap(), json!({"a": ["1", "2"], "b": "x y"}));
        assert_eq!(from_json("form", &json!({"b": "x y"}), &json!({})).unwrap(), "b=x+y");
    }
    #[test] fn invalid_xml_is_format_error() {
        let e = to_json("xml", &json!("<a><b></a>"), &json!({})).unwrap_err();
        assert_eq!(e.code, "FORMAT_ERROR");
    }
    #[tokio::test] async fn agent_adds_original_content_type() {
        let a = FormatAgent;
        let out = a.execute(&ctx(json!({"direction": "to_json", "format": "xml"})), Envelope::new("e", json!("<a>1</a>"))).await.unwrap();
        assert_eq!(out.body, json!({"a": "1"}));
        assert_eq!(out.headers["content-type-original"], "xml");
    }
}

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Param { pub name: String, #[serde(rename = "in")] pub location: String, pub required: bool, pub schema: Value }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Operation {
    /// `operationId`, or `<method>_<path>` when the spec has none.
    pub id: String,
    pub method: String,
    pub path: String,
    pub summary: String,
    pub params: Vec<Param>,
    pub request_body: Option<Value>,
    /// status code → response schema (null when the response has no JSON body)
    pub responses: Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Catalog { pub title: String, pub version: String, pub servers: Vec<String>, pub operations: Vec<Operation> }

impl Catalog {
    pub fn operation(&self, id: &str) -> Option<&Operation> { self.operations.iter().find(|o| o.id == id) }
}

const METHODS: [&str; 7] = ["get", "put", "post", "delete", "patch", "head", "options"];

/// Inline local `$ref`s (`#/…`) with a depth limit so recursive schemas terminate.
fn deref(root: &Value, v: &Value, depth: u8) -> Value {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(r)) = m.get("$ref") {
                if depth == 0 { return json!({"type": "object", "description": format!("recursive: {r}")}); }
                return match r.strip_prefix('#').and_then(|p| root.pointer(p)) {
                    Some(t) => deref(root, t, depth - 1),
                    None => json!({"description": format!("unresolved: {r}")}),
                };
            }
            Value::Object(m.iter().map(|(k, x)| (k.clone(), deref(root, x, depth))).collect())
        }
        Value::Array(a) => Value::Array(a.iter().map(|x| deref(root, x, depth)).collect()),
        o => o.clone(),
    }
}

fn json_schema(root: &Value, content: Option<&Value>) -> Option<Value> {
    let c = content?.as_object()?;
    let media = c.get("application/json").or_else(|| c.iter().find(|(k, _)| k.contains("json")).map(|(_, v)| v))?;
    Some(deref(root, media.get("schema").unwrap_or(&Value::Null), 8))
}

/// Parse an OpenAPI 3.x document (JSON or YAML).
pub fn import_openapi(text: &str) -> Result<Catalog, String> {
    let root: Value = serde_json::from_str(text).or_else(|_| serde_yaml::from_str(text)).map_err(|e| format!("not valid JSON or YAML: {e}"))?;
    match root.get("openapi").and_then(|v| v.as_str()) {
        Some(v) if v.starts_with("3.") => {}
        Some(v) => return Err(format!("unsupported OpenAPI version {v} (3.x required)")),
        None => return Err("missing `openapi` field; Swagger 2.0 is not supported".into()),
    }
    let info = root.get("info");
    let paths = root.get("paths").and_then(|p| p.as_object()).ok_or("missing `paths`")?;
    let mut ops = vec![];
    for (path, item) in paths {
        let shared: Vec<Value> = item.get("parameters").and_then(|p| p.as_array()).cloned().unwrap_or_default();
        for m in METHODS {
            let Some(op) = item.get(m) else { continue };
            let mut params = vec![];
            let all = shared.iter().chain(op.get("parameters").and_then(|p| p.as_array()).into_iter().flatten());
            for p in all {
                let p = deref(&root, p, 4);
                let loc = p["in"].as_str().unwrap_or("query").to_string();
                params.push(Param { name: p["name"].as_str().unwrap_or("").into(), required: p["required"].as_bool().unwrap_or(loc == "path"), location: loc, schema: p.get("schema").cloned().unwrap_or(json!({})) });
            }
            let body = op.get("requestBody").map(|b| deref(&root, b, 4)).and_then(|b| json_schema(&root, b.get("content")));
            let mut responses = Map::new();
            if let Some(rs) = op.get("responses").and_then(|r| r.as_object()) {
                for (code, r) in rs { let r = deref(&root, r, 4); responses.insert(code.clone(), json_schema(&root, r.get("content")).unwrap_or(Value::Null)); }
            }
            let id = op.get("operationId").and_then(|v| v.as_str()).map(String::from)
                .unwrap_or_else(|| format!("{m}_{}", path.trim_matches('/').replace(['/', '{', '}'], "_")));
            ops.push(Operation { id, method: m.to_ascii_uppercase(), path: path.clone(), summary: op.get("summary").and_then(|s| s.as_str()).unwrap_or("").into(), params, request_body: body, responses });
        }
    }
    Ok(Catalog {
        title: info.and_then(|i| i["title"].as_str()).unwrap_or("Untitled API").into(),
        version: info.and_then(|i| i["version"].as_str()).unwrap_or("0").into(),
        servers: root.get("servers").and_then(|s| s.as_array()).map(|a| a.iter().filter_map(|s| s["url"].as_str().map(String::from)).collect()).unwrap_or_default(),
        operations: ops,
    })
}

#[cfg(test)]
pub(crate) const PETSTORE: &str = r##"
openapi: 3.0.3
info: {title: Pets, version: "1.0"}
servers: [{url: "https://api.example.com/v1"}]
paths:
  /pets:
    get:
      operationId: listPets
      parameters: [{name: limit, in: query, schema: {type: integer}}]
      responses:
        "200": {description: ok, content: {application/json: {schema: {type: array, items: {$ref: "#/components/schemas/Pet"}}}}}
    post:
      operationId: createPet
      requestBody: {content: {application/json: {schema: {$ref: "#/components/schemas/NewPet"}}}}
      responses: {"201": {description: created, content: {application/json: {schema: {$ref: "#/components/schemas/Pet"}}}}}
  /pets/{id}:
    parameters: [{name: id, in: path, required: true, schema: {type: string}}]
    get:
      responses: {"200": {description: ok, content: {application/json: {schema: {$ref: "#/components/schemas/Pet"}}}}, "404": {description: nf}}
components:
  schemas:
    NewPet: {type: object, required: [name], properties: {name: {type: string}, tag: {type: string}}}
    Pet:
      type: object
      required: [id, name]
      properties: {id: {type: integer, format: int64}, name: {type: string}, status: {type: string, enum: [available, sold]}, parent: {$ref: "#/components/schemas/Pet"}}
"##;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn imports_operations_refs_and_shared_params() {
        let c = import_openapi(PETSTORE).unwrap();
        assert_eq!((c.title.as_str(), c.servers[0].as_str()), ("Pets", "https://api.example.com/v1"));
        assert_eq!(c.operations.len(), 3);
        let get = c.operation("get_pets__id_").unwrap();
        assert!(get.params[0].required && get.params[0].location == "path");
        let create = c.operation("createPet").unwrap();
        assert_eq!(create.request_body.as_ref().unwrap()["required"][0], "name");
        assert_eq!(c.operation("listPets").unwrap().responses["200"]["items"]["properties"]["name"]["type"], "string");
    }
    #[test]
    fn recursive_schema_terminates() { assert!(import_openapi(PETSTORE).is_ok()); }
    #[test]
    fn rejects_swagger2_and_garbage() {
        assert!(import_openapi("swagger: '2.0'\npaths: {}").unwrap_err().contains("missing `openapi`"));
        assert!(import_openapi("{{{").is_err());
    }
}

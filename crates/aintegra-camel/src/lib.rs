//! Deployment bundle for the Camel runtime (AC-2): one Camel YAML-DSL route per workflow version plus a
//! manifest holding every task's configuration. Control flow maps to native EIPs (choice, split, doTry,
//! multicast); each agent task becomes a call to the `aintegra:` component, except plain HTTP calls with a
//! literal URL, which use Camel's own http component. The AIntegra `${}` expressions are kept verbatim in the
//! manifest and resolved by the runtime's agent bridge; they are never rewritten into Camel Simple.
use aintegra_engine::{model::is_side, Edge, Node, Workflow};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

pub struct Bundle { pub files: Vec<(String, String)>, pub hash: String }

fn slug(s: &str) -> String {
    let t: String = s.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    t.split('-').filter(|x| !x.is_empty()).collect::<Vec<_>>().join("-")
}

struct Gen<'a> { wf: &'a Workflow, edges: Vec<Edge>, cfg: Map<String, Value> }

impl Gen<'_> {
    fn chain(&mut self, scope: &[String], start: Option<String>) -> Vec<Value> {
        let (mut out, mut cur, mut guard) = (vec![], start, 0);
        while let Some(id) = cur.take() {
            guard += 1; if guard > 1000 { break; }
            let Some(node) = self.wf.node(&id).cloned() else { break };
            let outgoing: Vec<Edge> = self.edges.iter().filter(|e| e.from == id && scope.contains(&e.to) && !is_side(e)).cloned().collect();
            if node.type_id == "flow.decision" {
                let branch = |this: &mut Self, labels: &[&str]| {
                    let t = outgoing.iter().find(|e| e.label.as_deref().map(|l| labels.contains(&l.to_lowercase().as_str())).unwrap_or(false)).map(|e| e.to.clone());
                    this.chain(scope, t)
                };
                let (yes, no) = (branch(self, &["true", "yes", "y"]), branch(self, &["false", "no", "n", "else"]));
                self.cfg.insert(node.id.clone(), node_cfg(&node));
                out.push(json!({"choice": {"when": [{"simple": format!("${{exchangeProperty.aintegra.decision.{}}}", node.id), "steps": yes}], "otherwise": {"steps": no}}}));
                break; // branches own the rest of the flow
            }
            out.extend(self.node_steps(&node));
            cur = outgoing.first().map(|e| e.to.clone());
        }
        out
    }

    fn inner(&mut self, node: &Node, lane: Option<&str>) -> Vec<Value> {
        let ids: Vec<String> = node.children.iter().filter(|c| lane.map(|l| self.wf.node(c).map(|n| n.lane.as_deref().unwrap_or("try") == l).unwrap_or(false)).unwrap_or(true)).cloned().collect();
        let entry = self.wf.entry(&ids, &self.edges);
        self.chain(&ids, entry)
    }

    fn node_steps(&mut self, n: &Node) -> Vec<Value> {
        self.cfg.insert(n.id.clone(), node_cfg(n));
        match n.type_id.as_str() {
            "flow.loop" => vec![json!({"split": {"id": n.id, "expression": {"simple": "${body}"}, "steps": self.inner(n, None)}})],
            "flow.split" => vec![json!({"split": {"id": n.id, "expression": {"simple": "${body}"}, "parallelProcessing": true, "steps": self.inner(n, None)}})],
            "flow.parallel" => {
                let incoming: Vec<&String> = self.edges.iter().filter(|e| n.children.contains(&e.from) && n.children.contains(&e.to)).map(|e| &e.to).collect();
                let heads: Vec<String> = n.children.iter().filter(|c| !incoming.contains(c)).cloned().collect();
                let branches: Vec<Value> = heads.into_iter().map(|h| json!({"pipeline": {"steps": self.chain(&n.children.clone(), Some(h))}})).collect();
                vec![json!({"multicast": {"id": n.id, "parallelProcessing": true, "steps": branches}})]
            }
            "flow.try" => {
                let (t, c, f) = (self.inner(n, Some("try")), self.inner(n, Some("catch")), self.inner(n, Some("finally")));
                let mut dt = json!({"id": n.id, "steps": t, "doCatch": [{"exception": ["java.lang.Exception"], "steps": c}]});
                if !f.is_empty() { dt["doFinally"] = json!({"steps": f}); }
                vec![json!({"doTry": dt})]
            }
            t if t.starts_with("trigger.") => vec![],
            "api.http" | "http.request" => {
                let url = n.config.get("url").and_then(|u| u.as_str()).unwrap_or("");
                if !url.is_empty() && !url.contains("${") && (url.starts_with("http://") || url.starts_with("https://")) {
                    let m = n.config.get("method").and_then(|m| m.as_str()).unwrap_or("GET").to_uppercase();
                    vec![json!({"setHeader": {"name": "CamelHttpMethod", "constant": m}}),
                         json!({"to": {"id": n.id, "uri": url.replacen("://", ":", 1), "parameters": {"bridgeEndpoint": true, "throwExceptionOnFailure": true}}})]
                } else { vec![self.agent_call(n)] }
            }
            _ => vec![self.agent_call(n)],
        }
    }

    fn agent_call(&self, n: &Node) -> Value {
        json!({"to": {"id": n.id, "uri": format!("aintegra:{}", n.type_id), "parameters": {"task": n.id}}})
    }
}

fn node_cfg(n: &Node) -> Value {
    json!({"type": n.type_id, "label": n.label, "config": n.config, "retry": n.retry, "timeout_ms": n.timeout_ms, "mapToProperties": n.map_to_properties, "lane": n.lane})
}

fn trigger_uri(t: Option<&Node>, route_id: &str) -> (String, Value) {
    let Some(t) = t else { return (format!("direct:{route_id}"), json!({})) };
    let g = |k: &str| t.config.get(k).and_then(|v| v.as_str());
    match t.type_id.as_str() {
        "trigger.webhook" => (format!("platform-http:/{}", g("path").unwrap_or("hook").trim_matches('/')), json!({"httpMethodRestrict": g("method").unwrap_or("POST")})),
        "trigger.schedule" => match g("cron") {
            Some(c) => (format!("quartz:{route_id}"), json!({"cron": c.replace(' ', "+")})),
            None => (format!("timer:{route_id}"), json!({"period": 60000})),
        },
        _ => (format!("direct:{route_id}"), json!({})),
    }
}

/// Collect `${secret.x}` / `${var.x}` style names so the runtime can check they exist before starting a route.
fn references(cfg: &Map<String, Value>) -> Vec<String> {
    let mut r: Vec<String> = cfg.values().flat_map(|v| aintegra_core::expr::scan_refs(&v["config"])).collect();
    r.retain(|x| ["prop.", "var.", "global.", "secret."].iter().any(|p| x.starts_with(p)));
    r.sort(); r.dedup(); r
}

pub fn export_bundle(wf: &Workflow, version: u32, env: &str) -> Bundle {
    let route_id = format!("{}-v{}", slug(if wf.name.is_empty() { &wf.id } else { &wf.name }), version);
    let mut g = Gen { wf, edges: wf.scoped_edges(), cfg: Map::new() };
    let root = wf.root_scope();
    let entry = wf.entry(&root, &g.edges);
    let steps = g.chain(&root, entry.filter(|e| wf.node(e).map(|n| !n.type_id.starts_with("trigger.")).unwrap_or(true)).or_else(|| {
        // start after the trigger
        let e = wf.entry(&root, &g.edges)?;
        g.edges.iter().find(|x| x.from == e).map(|x| x.to.clone())
    }));
    let (uri, params) = trigger_uri(wf.trigger(), &route_id);
    let mut from = json!({"uri": uri, "steps": steps});
    if params.as_object().map(|p| !p.is_empty()).unwrap_or(false) { from["parameters"] = params; }
    let route = json!([{"route": {"id": route_id, "description": format!("{} (AIntegra workflow version {version}, env {env})", wf.name), "from": from}}]);
    let manifest = json!({
        "route_id": route_id, "workflow_id": wf.id, "workflow": wf.name, "version": version, "env": env, "mode": wf.mode,
        "properties": wf.properties, "references": references(&g.cfg), "tasks": g.cfg,
    });
    let yaml = serde_yaml::to_string(&route).unwrap_or_default();
    let manifest = serde_json::to_string_pretty(&manifest).unwrap_or_default();
    let mut h = Sha256::new(); h.update(yaml.as_bytes()); h.update(manifest.as_bytes());
    Bundle { files: vec![("route.camel.yaml".into(), yaml), ("manifest.json".into(), manifest)], hash: format!("sha256:{}", &hex::encode(h.finalize())[..16]) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn wf(v: Value) -> Workflow { serde_json::from_value(v).unwrap() }

    #[test]
    fn webhook_decision_http_and_agents() {
        let w = wf(json!({"id":"w1","name":"Order Intake","nodes":[
            {"id":"t","type":"trigger.webhook","config":{"path":"/orders","method":"POST"}},
            {"id":"f","type":"data.format","config":{"direction":"to_json","format":"xml"}},
            {"id":"d","type":"flow.decision","config":{"condition":"${body.n}"}},
            {"id":"h","type":"http.request","config":{"method":"POST","url":"https://erp.example.com/orders"}},
            {"id":"a","type":"api.catalog","config":{"catalog":"x","operation":"y","params":{"id":"${secret.k}"}}}],
            "edges":[["t","f"],["f","d"],["d","h","true"],["d","a","false"]]}));
        let b = export_bundle(&w, 3, "prod");
        let y = &b.files[0].1;
        let doc: Value = serde_yaml::from_str(y).unwrap();
        let route = &doc[0]["route"];
        assert_eq!(route["id"], "order-intake-v3");
        assert_eq!(route["from"]["uri"], "platform-http:/orders");
        assert_eq!(route["from"]["parameters"]["httpMethodRestrict"], "POST");
        let steps = route["from"]["steps"].as_array().unwrap();
        assert_eq!(steps[0]["to"]["uri"], "aintegra:data.format");
        let choice = &steps[1]["choice"];
        assert_eq!(choice["when"][0]["steps"][1]["to"]["uri"], "https:erp.example.com/orders");
        assert_eq!(choice["otherwise"]["steps"][0]["to"]["uri"], "aintegra:api.catalog");
        let m: Value = serde_json::from_str(&b.files[1].1).unwrap();
        assert_eq!(m["references"], json!(["secret.k"]));
        assert_eq!(m["tasks"]["a"]["config"]["operation"], "y");
        assert_eq!(export_bundle(&w, 3, "prod").hash, b.hash); // deterministic
    }

    #[test]
    fn containers_map_to_eips() {
        let w = wf(json!({"name":"c","nodes":[
            {"id":"t","type":"trigger.manual"},
            {"id":"l","type":"flow.loop","children":["x"]},{"id":"x","type":"data.map"},
            {"id":"tr","type":"flow.try","children":["a","b","c"]},
            {"id":"a","type":"data.map"},{"id":"b","type":"data.map","lane":"catch"},{"id":"c","type":"data.map","lane":"finally"},
            {"id":"p","type":"flow.parallel","children":["p1","p2"]},{"id":"p1","type":"data.map"},{"id":"p2","type":"data.map"}],
            "edges":[["t","l"],["l","tr"],["tr","p"]]}));
        let d: Value = serde_yaml::from_str(&export_bundle(&w, 1, "dev").files[0].1).unwrap();
        let steps = d[0]["route"]["from"]["steps"].as_array().unwrap();
        assert_eq!(d[0]["route"]["from"]["uri"], "direct:c-v1");
        assert!(steps[0]["split"]["steps"][0]["to"]["uri"].as_str().unwrap().ends_with("data.map"));
        assert_eq!(steps[1]["doTry"]["doCatch"][0]["steps"].as_array().unwrap().len(), 1);
        assert_eq!(steps[1]["doTry"]["doFinally"]["steps"].as_array().unwrap().len(), 1);
        assert_eq!(steps[2]["multicast"]["steps"].as_array().unwrap().len(), 2);
    }
}

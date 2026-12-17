use crate::openapi::{Catalog, Operation};
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize, Default, PartialEq)]
pub struct CatalogDiff {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
    /// Human-readable reasons a consumer of the old version could break.
    pub breaking: Vec<String>,
}

fn props(s: &Value) -> Vec<(String, String, bool)> {
    let req: Vec<&str> = s.get("required").and_then(|r| r.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    s.get("properties").and_then(|p| p.as_object()).map(|p| p.iter().map(|(k, v)| (k.clone(), v.get("type").and_then(|t| t.as_str()).unwrap_or("").to_string(), req.contains(&k.as_str()))).collect()).unwrap_or_default()
}

fn compare(old: &Operation, new: &Operation, out: &mut CatalogDiff) -> bool {
    let before = out.breaking.len();
    let id = &old.id;
    for p in &new.params {
        match old.params.iter().find(|o| o.name == p.name && o.location == p.location) {
            None if p.required => out.breaking.push(format!("{id}: new required parameter `{}`", p.name)),
            Some(o) if !o.required && p.required => out.breaking.push(format!("{id}: parameter `{}` became required", p.name)),
            Some(o) if o.schema.get("type") != p.schema.get("type") => out.breaking.push(format!("{id}: parameter `{}` changed type", p.name)),
            _ => {}
        }
    }
    for o in &old.params { if !new.params.iter().any(|p| p.name == o.name && p.location == o.location) { out.breaking.push(format!("{id}: parameter `{}` removed", o.name)); } }
    // request: new required fields or type changes break callers
    if let (Some(a), Some(b)) = (&old.request_body, &new.request_body) {
        let old_p = props(a);
        for (k, t, req) in props(b) {
            match old_p.iter().find(|(n, _, _)| *n == k) {
                None if req => out.breaking.push(format!("{id}: request field `{k}` is now required")),
                Some((_, _, false)) if req => out.breaking.push(format!("{id}: request field `{k}` is now required")),
                Some((_, ot, _)) if *ot != t => out.breaking.push(format!("{id}: request field `{k}` changed type {ot} → {t}")),
                _ => {}
            }
        }
    }
    // response: removed or retyped fields break readers
    for (code, a) in &old.responses {
        match new.responses.get(code) {
            None => out.breaking.push(format!("{id}: response {code} removed")),
            Some(b) => {
                let new_p = props(b);
                for (k, t, _) in props(a) {
                    match new_p.iter().find(|(n, _, _)| *n == k) {
                        None => out.breaking.push(format!("{id}: response {code} field `{k}` removed")),
                        Some((_, nt, _)) if *nt != t => out.breaking.push(format!("{id}: response {code} field `{k}` changed type {t} → {nt}")),
                        _ => {}
                    }
                }
            }
        }
    }
    out.breaking.len() > before || old != new
}

pub fn diff_catalogs(old: &Catalog, new: &Catalog) -> CatalogDiff {
    let mut d = CatalogDiff::default();
    for n in &new.operations { if old.operation(&n.id).is_none() { d.added.push(n.id.clone()); } }
    for o in &old.operations {
        match new.operation(&o.id) {
            None => { d.removed.push(o.id.clone()); d.breaking.push(format!("{}: operation removed", o.id)); }
            Some(n) => {
                if o.method != n.method || o.path != n.path { d.breaking.push(format!("{}: route changed {} {} → {} {}", o.id, o.method, o.path, n.method, n.path)); }
                if compare(o, n, &mut d) { d.changed.push(o.id.clone()); }
            }
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openapi::{import_openapi, PETSTORE};
    #[test]
    fn detects_breaking_changes() {
        let old = import_openapi(PETSTORE).unwrap();
        let newer = PETSTORE.replace("required: [name]", "required: [name, tag]").replace("name: {type: string}, status", "status");
        let d = diff_catalogs(&old, &import_openapi(&newer).unwrap());
        assert!(d.breaking.iter().any(|b| b.contains("request field `tag` is now required")), "{:?}", d.breaking);
        assert!(d.breaking.iter().any(|b| b.contains("field `name` removed")), "{:?}", d.breaking);
        assert!(d.changed.contains(&"createPet".to_string()));
    }
    #[test]
    fn identical_catalogs_have_no_diff() { let c = import_openapi(PETSTORE).unwrap(); assert_eq!(diff_catalogs(&c, &c), CatalogDiff::default()); }
    #[test]
    fn removed_and_added_operations() {
        let old = import_openapi(PETSTORE).unwrap();
        let mut n = old.clone(); n.operations.remove(0); n.operations.push(Operation { id: "ping".into(), ..old.operations[0].clone() });
        let d = diff_catalogs(&old, &n);
        assert_eq!((d.added, d.removed), (vec!["ping".to_string()], vec!["listPets".to_string()]));
    }
}

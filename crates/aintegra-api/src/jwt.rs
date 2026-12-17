//! OIDC / JWT bearer authentication. Tokens are verified locally (HS256 shared secret, or RS256/ES256 keys
//! from the identity provider's JWKS endpoint, cached and refreshed on an unknown `kid`), so it works with
//! Keycloak, Auth0, Entra ID or any OIDC provider without calling out per request.
use crate::Role;
use jsonwebtoken::{decode, decode_header, jwk::JwkSet, Algorithm, DecodingKey, Validation};
use serde_json::Value;
use std::sync::{Arc, RwLock};

pub struct Jwt {
    pub secret: Option<Vec<u8>>,
    pub jwks_url: Option<String>,
    pub issuer: Option<String>,
    pub audience: Option<String>,
    keys: RwLock<Option<JwkSet>>,
}

pub struct Identity { pub name: String, pub role: Role, /// `aintegra_tenant` claim; a token without it only works on the default tenant.
    pub tenant: Option<String> }

impl Jwt {
    pub fn from_env() -> Option<Arc<Self>> {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let (secret, jwks_url) = (get("AINTEGRA_JWT_SECRET").map(String::into_bytes), get("AINTEGRA_JWT_JWKS_URL"));
        (secret.is_some() || jwks_url.is_some()).then(|| Arc::new(Self::new(secret, jwks_url, get("AINTEGRA_JWT_ISSUER"), get("AINTEGRA_JWT_AUDIENCE"))))
    }
    pub fn new(secret: Option<Vec<u8>>, jwks_url: Option<String>, issuer: Option<String>, audience: Option<String>) -> Self {
        Self { secret, jwks_url, issuer, audience, keys: RwLock::new(None) }
    }

    async fn refresh(&self) -> Option<()> {
        let url = self.jwks_url.as_ref()?;
        let set: JwkSet = reqwest::get(url).await.ok()?.json().await.ok()?;
        *self.keys.write().unwrap() = Some(set);
        Some(())
    }
    async fn key_for(&self, kid: Option<&str>) -> Option<DecodingKey> {
        let find = |s: &Option<JwkSet>| s.as_ref().and_then(|s| match kid { Some(k) => s.find(k), None => s.keys.first() }).and_then(|j| DecodingKey::from_jwk(j).ok());
        if let Some(k) = find(&self.keys.read().unwrap()) { return Some(k); }
        self.refresh().await?;
        find(&self.keys.read().unwrap())
    }

    /// Verifies signature, expiry, issuer and audience; maps claims to a name and the highest matching role.
    pub async fn verify(&self, token: &str) -> Option<Identity> {
        if token.matches('.').count() != 2 { return None; }
        let header = decode_header(token).ok()?;
        let (key, algs) = match header.alg {
            Algorithm::HS256 | Algorithm::HS384 | Algorithm::HS512 => (DecodingKey::from_secret(self.secret.as_ref()?).ok()?, vec![header.alg]),
            Algorithm::RS256 | Algorithm::RS384 | Algorithm::RS512 | Algorithm::ES256 | Algorithm::ES384 | Algorithm::PS256 => (self.key_for(header.kid.as_deref()).await?, vec![header.alg]),
            _ => return None,
        };
        let mut v = Validation::new(algs[0]);
        v.algorithms = algs;
        v.validate_exp = true;
        match &self.issuer { Some(i) => v.set_issuer(&[i]), None => {} }
        match &self.audience { Some(a) => v.set_audience(&[a]), None => v.validate_aud = false }
        let claims: Value = decode(token, &key, &v).ok()?.claims;
        let name = ["preferred_username", "email", "sub"].iter().find_map(|k| claims.get(*k).and_then(|v| v.as_str())).unwrap_or("oidc-user").to_string();
        Some(Identity { name, role: role_from(&claims), tenant: claims.get("aintegra_tenant").and_then(|v| v.as_str()).map(String::from) })
    }
}

/// Role names come from `aintegra_role`, `role`, `roles`, or Keycloak's `realm_access.roles`; the highest wins, default viewer.
fn role_from(c: &Value) -> Role {
    let mut names: Vec<&str> = vec![];
    for k in ["aintegra_role", "role"] { if let Some(s) = c.get(k).and_then(|v| v.as_str()) { names.push(s); } }
    for arr in [c.get("roles"), c.pointer("/realm_access/roles")].into_iter().flatten() { names.extend(arr.as_array().into_iter().flatten().filter_map(|v| v.as_str())); }
    names.iter().filter_map(|n| match n.to_lowercase().as_str() { "admin" => Some(Role::Admin), "editor" => Some(Role::Editor), "viewer" => Some(Role::Viewer), _ => None }).max().unwrap_or(Role::Viewer)
}

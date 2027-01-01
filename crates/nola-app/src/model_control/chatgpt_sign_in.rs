// SPDX-License-Identifier: AGPL-3.0-only
//! Sign in with ChatGPT as OpenAI documents it for apps on a person's own computer or phone:
//! https://developers.openai.com/siwc/token-sharing-open-source/sign-in
//! Nola registers under its own name. The Mac bridge and every other client use this one flow.
use crate::json_args::JsonValueExt;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use nola_mcp::loopback::Visit;
use nola_store::Store;
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, time::Duration};
use url::Url;

pub(crate) type Result<T> = std::result::Result<T, &'static str>;
pub(crate) const REAUTHORIZE: &str = "chatgpt_plan_reauthorization_required";
const AUTH: &str = "https://auth.openai.com";
const API: &str = "https://api.openai.com";
const RESOURCE: &str = "https://api.openai.com/v1";
/// Opens the first sign-in. The callback names the client that OpenAI made for this Nola.
const FIRST_CLIENT: &str = "dynamic_agent_client";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const HOST_ID: &str = "web:chatgpt-plan:host";
/// Nola 0.1.9 and before signed in with the client of the Codex CLI. Such a session works until the
/// person signs in again; no new one is made.
const EARLIER_CLIENT: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const EARLIER_ENDPOINT: &str = "https://chatgpt.com/backend-api/codex";

pub(crate) fn is_earlier(client: &str) -> bool { client.is_empty() || client == EARLIER_CLIENT }

/// Where the models of a session are.
pub(crate) fn endpoint(client: &str) -> String {
    if is_earlier(client) { EARLIER_ENDPOINT.into() } else { service(API, "/v1") }
}

/// A debug build can be pointed at a stand-in for OpenAI on this computer. The tests sign in there.
fn service(base: &str, path: &str) -> String {
    #[cfg(debug_assertions)]
    if let Some(stand_in) = crate::signin_page::loopback_address(std::env::var("NOLA_OPENAI_STAND_IN").ok().as_deref()) {
        return format!("{}{path}", stand_in.trim_end_matches('/'));
    }
    format!("{base}{path}")
}

pub(crate) fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| "random_unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn http(seconds: u64) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder().redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(seconds)).user_agent("Nola/2.0")
        .build().map_err(|_| "authorization_unavailable")
}

fn json_response(res: reqwest::blocking::Response) -> Result<Value> {
    if !res.status().is_success() { return Err("provider_request_failed"); }
    let mut buf = Vec::new();
    res.take(2_000_001).read_to_end(&mut buf).map_err(|_| "provider_request_failed")?;
    if buf.len() > 2_000_000 { return Err("invalid_provider_response"); }
    serde_json::from_slice(&buf).map_err(|_| "invalid_provider_response")
}

/// One sign-in, from the page that the browser opens to the tokens.
#[derive(Clone)]
pub(crate) struct SignIn {
    pub(crate) address: String,
    redirect: String,
    state: String,
    nonce: String,
    verifier: String,
    client: String,
    subject: String,
}

pub(crate) struct Signed {
    pub(crate) client: String,
    pub(crate) subject: String,
    pub(crate) email: Option<String>,
    pub(crate) tokens: Value,
}

impl SignIn {
    /// `client`, `subject` and `email` are of the session that is renewed; empty for a new one.
    pub(crate) fn new(store: &Store, port: u16, client: &str, subject: &str, email: &str) -> Result<Self> {
        let known = !is_earlier(client);
        let host = match store.get_kv(HOST_ID).map_err(|_| "storage_error")? {
            Some(id) => id.as_str().ok_or("storage_error")?.to_owned(),
            None => {
                let id = format!("urn:uuid:{}", nola_types::new_id());
                store.set_kv(HOST_ID, &json!(id)).map_err(|_| "storage_error")?;
                id
            }
        };
        let mut this = Self {
            address: String::new(), redirect: format!("http://127.0.0.1:{port}/auth/callback"),
            state: random()?, nonce: random()?, verifier: random()?,
            client: if known { client.to_owned() } else { String::new() },
            subject: if known { subject.to_owned() } else { String::new() },
        };
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(this.verifier.as_bytes()));
        let mut url = Url::parse(&service(AUTH, "/api/accounts/authorize")).map_err(|_| "authorization_unavailable")?;
        url.query_pairs_mut().extend_pairs([
            ("client_id", if known { client } else { FIRST_CLIENT }),
            ("ext_agent_host_id", &host), ("response_type", "code"), ("redirect_uri", &this.redirect),
            ("scope", SCOPE), ("resource", RESOURCE), ("state", &this.state), ("nonce", &this.nonce),
            ("code_challenge_method", "S256"), ("code_challenge", &challenge),
        ]);
        if !known { url.query_pairs_mut().append_pair("agent_name_hint", "Nola"); }
        else if email.contains('@') { url.query_pairs_mut().append_pair("login_hint", email); }
        this.address = url.into();
        Ok(this)
    }

    /// What a request to the callback address means. `finish` stores the session, and the page shows how it went.
    pub(crate) fn visit(&self, address: &Url, back: Option<&str>, finish: impl FnOnce(Signed) -> Result<()>) -> Visit<Result<()>> {
        if address.path() != "/auth/callback" { return Visit::Other(404); }
        let mut fields = BTreeMap::new();
        for (key, value) in address.query_pairs() {
            if fields.insert(key.into_owned(), value.into_owned()).is_some() { return Visit::Other(400); }
        }
        if fields.get("state") != Some(&self.state) { return Visit::Other(400); }
        let result = self.redeem(&fields).and_then(finish);
        let page = crate::signin_page::answer(200, result.is_ok(), back);
        Visit::Done(result, page)
    }

    fn redeem(&self, fields: &BTreeMap<String, String>) -> Result<Signed> {
        if fields.contains_key("error") { return Err("authorization_declined"); }
        let client = self.issued(fields.get("client_id").map(String::as_str))?;
        let code = fields.get("code").filter(|code| !code.is_empty()).ok_or("invalid_callback")?;
        let http = http(15)?;
        let tokens = json_response(http.post(service(AUTH, "/api/accounts/oauth/token")).form(&[
            ("grant_type", "authorization_code"), ("code", code), ("client_id", client),
            ("redirect_uri", &self.redirect), ("code_verifier", &self.verifier), ("resource", RESOURCE),
        ]).send().map_err(|_| "provider_request_failed")?)?;
        let keys = json_response(http.get(service(AUTH, "/.well-known/jwks.json")).send().map_err(|_| "provider_request_failed")?)?;
        let identity = verify_identity(tokens["id_token"].as_str().unwrap_or(""), client, &self.nonce, &keys)?;
        let subject = identity["sub"].as_str().ok_or("invalid_identity")?;
        if !self.subject.is_empty() && subject != self.subject { return Err("account_mismatch"); }
        // The answer lists what was granted. Without a list everything was.
        if tokens["scope"].as_str().is_some_and(|granted| !granted.split_whitespace().any(|one| one == PLAN_SCOPE)) {
            return Err("plan_consent_required");
        }
        Ok(Signed {
            client: client.to_owned(), subject: subject.to_owned(),
            email: identity["email"].as_str().filter(|s| !s.is_empty() && s.len() <= 256).map(str::to_owned),
            tokens,
        })
    }

    fn issued<'a>(&'a self, named: Option<&'a str>) -> Result<&'a str> {
        if !self.client.is_empty() && named.is_some_and(|id| id != self.client) { return Err("invalid_client"); }
        named.or((!self.client.is_empty()).then_some(&self.client))
            .filter(|id| !id.is_empty() && *id != FIRST_CLIENT && id.len() <= 256
                && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
            .ok_or("invalid_client")
    }
}

/// New tokens for a session.
pub(crate) fn renew(client: &str, refresh_token: &str) -> Result<Value> {
    if refresh_token.is_empty() { return Err(REAUTHORIZE); }
    let earlier = is_earlier(client);
    let mut form = vec![("grant_type", "refresh_token"), ("refresh_token", refresh_token),
        ("client_id", if earlier { EARLIER_CLIENT } else { client })];
    if !earlier { form.push(("resource", RESOURCE)); }
    let path = if earlier { "/oauth/token" } else { "/api/accounts/oauth/token" };
    let response = http(15)?.post(service(AUTH, path)).form(&form).send().map_err(|_| "provider_request_failed")?;
    if matches!(response.status().as_u16(), 400 | 401) { return Err(REAUTHORIZE); }
    json_response(response)
}

/// Whether OpenAI confirmed that the session has ended.
pub(crate) fn revoke(client: &str, refresh_token: &str) -> bool {
    if refresh_token.is_empty() { return true; }
    let earlier = is_earlier(client);
    let path = if earlier { "/oauth/revoke" } else { "/api/accounts/oauth/revoke" };
    http(15).is_ok_and(|http| http.post(service(AUTH, path)).form(&[
        ("token", refresh_token), ("token_type_hint", "refresh_token"),
        ("client_id", if earlier { EARLIER_CLIENT } else { client }),
    ]).send().is_ok_and(|response| response.status() == reqwest::StatusCode::OK))
}

/// The models of the plan, as OpenAI lists them for this account.
pub(crate) fn models(client: &str, access_token: &str) -> Option<Vec<Value>> {
    let token = access_token.trim();
    if token.is_empty() { return None; }
    let request = if is_earlier(client) {
        // The list depends on the version of the interface that is asked for.
        http(8).ok()?.get(format!("{EARLIER_ENDPOINT}/models?client_version=0.174.0")).header("originator", "nola")
    } else {
        http(8).ok()?.get(format!("{}/models", endpoint(client)))
    };
    let body = json_response(request.bearer_auth(token).send().ok()?).ok()?;
    let list = body.arr_any(&["models", "data"])?;
    let listed = list.iter().any(|item| item["visibility"] == "list");
    Some(list.iter().filter(|item| !listed || item["visibility"] == "list").cloned().collect())
}

fn jwt_segment(input: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(input).map_err(|_| "invalid_identity")
}

fn verify_identity(raw: &str, client_id: &str, nonce: &str, jwks: &Value) -> Result<Value> {
    if raw.len() > 32_768 { return Err("invalid_identity"); }
    let mut parts = raw.split('.');
    let (Some(header), Some(payload), Some(signature), None) =
        (parts.next(), parts.next(), parts.next(), parts.next()) else { return Err("invalid_identity"); };
    let head: Value = serde_json::from_slice(&jwt_segment(header)?).map_err(|_| "invalid_identity")?;
    let kid = head["kid"].as_str().filter(|s| !s.is_empty()).ok_or("invalid_identity")?;
    if head["alg"] != "RS256" { return Err("invalid_identity"); }
    let key = jwks["keys"].as_array().and_then(|keys| keys.iter().find(|k|
        k["kid"] == kid && k["kty"] == "RSA" && k["use"].as_str().is_none_or(|s| s == "sig")
        && k["alg"].as_str().is_none_or(|s| s == "RS256"))).ok_or("invalid_identity")?;
    let n = jwt_segment(key["n"].as_str().ok_or("invalid_identity")?)?;
    let e = jwt_segment(key["e"].as_str().ok_or("invalid_identity")?)?;
    RsaPublicKeyComponents { n: &n, e: &e }
        .verify(&RSA_PKCS1_2048_8192_SHA256, format!("{header}.{payload}").as_bytes(), &jwt_segment(signature)?)
        .map_err(|_| "invalid_identity")?;
    let claims: Value = serde_json::from_slice(&jwt_segment(payload)?).map_err(|_| "invalid_identity")?;
    let (aud, now) = (&claims["aud"], nola_types::now_ms() / 1000);
    if claims["iss"] != AUTH || claims["nonce"] != nonce
        || !(aud == client_id || aud.as_array().is_some_and(|a| a.iter().any(|item| item == client_id)))
        || claims["exp"].as_i64().is_none_or(|exp| exp <= now)
        || claims["nbf"].as_i64().is_some_and(|nbf| nbf > now + 30)
        || claims["sub"].as_str().is_none_or(|s| s.is_empty() || s.len() > 512) {
        return Err("invalid_identity");
    }
    Ok(claims)
}

// SPDX-License-Identifier: Apache-2.0
//! Official ChatGPT plan authorization for the local Web/Windows Host.
//! Tokens never enter the public model catalog, applied config or gateway.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use nola_store::{Store, Vault};
use nola_types::{ModelCapabilities, ModelProtocol, ModelRouteConfig};
use ring::signature::{RsaPublicKeyComponents, RSA_PKCS1_2048_8192_SHA256};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, io::Read, path::PathBuf, sync::Mutex, time::{Duration, Instant}};
use tiny_http::{Header, Method, Response, Server};
use url::Url;

const AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const REVOKE: &str = "https://auth.openai.com/api/accounts/oauth/revoke";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const ISSUER: &str = "https://auth.openai.com";
pub(crate) const RESOURCE: &str = "https://api.openai.com/v1";
const SIWC_ENDPOINT: &str = "https://chatgpt.com/backend-api/codex";
pub(crate) const SOURCE_PREFIX: &str = "chatgpt-plan:";
const SCOPE: &str = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const PLAN_SCOPE: &str = "chatgpt.tokens.use.direct";
const SECRET: &str = "web:chatgpt-plan:v1";
const HOST_ID: &str = "web:chatgpt-plan:host";
const TTL: Duration = Duration::from_secs(300);
type Result<T> = std::result::Result<T, &'static str>;

// A single renewable account per Web Host vault. Serialize token rotation,
// sign-out and callback commits within the active Host process.
static SESSION: Mutex<()> = Mutex::new(());
static ATTEMPT: Mutex<Option<Attempt>> = Mutex::new(None);
struct Attempt { vault_path: PathBuf, id: String, pending: bool, error: Option<&'static str> }

#[derive(Clone, Deserialize, Serialize)]
struct CatalogModel { slug: String, display_name: String }
#[derive(Default, Deserialize, Serialize)]
struct Account {
    client_id: String,
    subject: String,
    label: String,
    access: String,
    refresh: String,
    expires_at: i64,
    models: Vec<CatalogModel>,
}

impl Account {
    fn source(&self) -> String {
        format!("{SOURCE_PREFIX}{}", hex::encode(Sha256::digest(
            format!("{}\0{}", self.client_id, self.subject).as_bytes())))
    }
    fn plan_enabled(&self) -> bool { !self.access.is_empty() || !self.refresh.is_empty() }
    fn signed_in(&self) -> bool { !self.client_id.is_empty() && !self.subject.is_empty() }
}

fn now() -> i64 { nola_types::now_ms() / 1000 }
fn random() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|_| "random_unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn account_lock(store: &Store) -> Result<std::fs::File> {
    let path = plan_vault_path(store).with_extension("chatgpt-plan.lock");
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|_| "session_unavailable")?;
    }
    let file = std::fs::File::options().read(true).write(true).create(true).truncate(false)
        .open(path).map_err(|_| "session_unavailable")?;
    file.try_lock().map_err(|_| "chatgpt_plan_busy")?;
    Ok(file)
}
#[derive(Clone, Debug)]
pub(crate) struct BridgedPlanAccountSummary {
    pub account_id: String,
    pub label: String,
    pub models: Vec<(String, String)>,
}

struct BridgedSiwcAccount {
    source: String,
    label: String,
    access: String,
    models: Vec<CatalogModel>,
}

fn parse_siwc_catalog_models(arr: &[Value]) -> Vec<CatalogModel> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for item in arr {
        let Some(slug) = item
            .get("model_id")
            .or_else(|| item.get("slug"))
            .or_else(|| item.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| model_slug(s))
        else {
            continue;
        };
        if !seen.insert(slug.to_string()) {
            continue;
        }
        let display_name = item
            .get("display_name")
            .or_else(|| item.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .unwrap_or(slug);
        out.push(CatalogModel {
            slug: slug.to_string(),
            display_name: display_name.to_string(),
        });
        if out.len() >= 128 {
            break;
        }
    }
    out
}

/// Non-destructive read-through from `cli::model_siwc` (KV `siwc_account` / `model_account` +
/// main vault `siwc_access_token`) when the side-vault `.chatgpt-plan.json` has no active account.
/// Raw tokens stay in memory only and are never copied into `.chatgpt-plan.json` or JSON projections.
fn read_siwc_fallback(store: &Store) -> Option<BridgedSiwcAccount> {
    let vault_path = crate::config::resolve_vault_path_for_store(store);
    if !vault_path.is_file() {
        return None;
    }
    let siwc_kv = store.get_kv("siwc_account").ok().flatten();
    if let Some(ref kv) = siwc_kv {
        if kv.get("authenticated").and_then(Value::as_bool) == Some(false) {
            return None;
        }
    }
    let meta = siwc_kv.filter(|v| v.is_object()).or_else(|| {
        store
            .list_module_records::<Value>("model_account")
            .ok()?
            .into_iter()
            .find(|rec| {
                rec.get("source").and_then(Value::as_str) == Some("nola_chatgpt")
                    && rec.get("state").and_then(Value::as_str) == Some("ready")
            })
    });
    let account_id = meta
        .as_ref()
        .and_then(|m| {
            m.get("account_id")
                .or_else(|| m.get("id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or("siwc-default")
        .to_string();
    let main_vault = Vault::open(vault_path).ok()?;
    let access = main_vault
        .get_secret(&format!("siwc_access_token:{account_id}"))
        .ok()
        .flatten()
        .or_else(|| main_vault.get_secret("siwc_access_token").ok().flatten())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let label = meta
        .as_ref()
        .and_then(|m| {
            m.get("email")
                .or_else(|| m.get("display_name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256)
        })
        .unwrap_or("ChatGPT")
        .to_string();
    let source = format!(
        "{SOURCE_PREFIX}{}",
        hex::encode(Sha256::digest(format!("siwc\0{account_id}").as_bytes()))
    );
    let models = store
        .get_kv(&format!("siwc_connection:{account_id}"))
        .ok()
        .flatten()
        .and_then(|snap| {
            snap.pointer("/document/catalog/models")
                .and_then(Value::as_array)
                .map(|arr| parse_siwc_catalog_models(arr))
        })
        .filter(|m| !m.is_empty())
        .or_else(|| {
            store
                .get_module_record::<Value>("model_connection", &format!("siwc-{account_id}"))
                .ok()
                .flatten()
                .and_then(|rec| {
                    rec.pointer("/catalog/models")
                        .and_then(Value::as_array)
                        .map(|arr| parse_siwc_catalog_models(arr))
                })
                .filter(|m| !m.is_empty())
        })
        .unwrap_or_else(|| {
            let snap = crate::cli::model_siwc::siwc_default_connection_snapshot(&account_id, 1);
            snap.pointer("/document/catalog/models")
                .and_then(Value::as_array)
                .map(|arr| parse_siwc_catalog_models(arr))
                .unwrap_or_default()
        });
    Some(BridgedSiwcAccount {
        source,
        label,
        access,
        models,
    })
}

/// Non-destructive, token-free summary of an active `.chatgpt-plan.json` account
/// for read-through by `cli::model_siwc` status & model discovery.
pub(crate) fn read_bridged_account_summary(store: &Store) -> Option<BridgedPlanAccountSummary> {
    let account = read_if_present(store).ok()?;
    if !account.plan_enabled() {
        return None;
    }
    let label = if account.label.trim().is_empty() {
        "ChatGPT".to_string()
    } else {
        account.label.clone()
    };
    Some(BridgedPlanAccountSummary {
        account_id: account.source(),
        label,
        models: account
            .models
            .iter()
            .map(|m| (m.slug.clone(), m.display_name.clone()))
            .collect(),
    })
}

fn read_if_present(store: &Store) -> Result<Account> {
    if plan_vault_path(store).is_file() {
        read(&vault(store)?)
    } else {
        Ok(Account::default())
    }
}
fn plan_vault_path(store: &Store) -> PathBuf {
    // Separate from API credentials so generic credential references and export
    // paths never resolve this privileged session or its encryption key.
    crate::config::resolve_vault_path_for_store(store).with_extension("chatgpt-plan.json")
}
fn vault(store: &Store) -> Result<Vault> {
    Vault::open(plan_vault_path(store)).map_err(|_| "vault_unavailable")
}
fn read(vault: &Vault) -> Result<Account> {
    match vault.get_secret(SECRET).map_err(|_| "vault_unavailable")? {
        None => Ok(Account::default()),
        Some(raw) => serde_json::from_str(&raw).map_err(|_| "vault_unavailable"),
    }
}
fn save(vault: &Vault, account: &Account) -> Result<()> {
    let value = serde_json::to_string(account).map_err(|_| "vault_unavailable")?;
    vault.set_secret(SECRET, &value).map_err(|_| "vault_unavailable")
}
fn http() -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build().map_err(|_| "authorization_unavailable")
}
fn json_response(res: reqwest::blocking::Response) -> Result<Value> {
    if !res.status().is_success() { return Err("provider_request_failed"); }
    let mut buf = Vec::new();
    res.take(2_000_001).read_to_end(&mut buf).map_err(|_| "provider_request_failed")?;
    if buf.len() > 2_000_000 { return Err("invalid_provider_response"); }
    serde_json::from_slice(&buf).map_err(|_| "invalid_provider_response")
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
    let aud = &claims["aud"];
    if claims["iss"] != ISSUER || claims["nonce"] != nonce
        || !(aud == client_id || aud.as_array().is_some_and(|a| a.len() == 1 && a[0] == client_id))
        || claims["exp"].as_i64().is_none_or(|exp| exp <= now())
        || claims["nbf"].as_i64().is_some_and(|nbf| nbf > now() + 30)
        || claims["sub"].as_str().is_none_or(|s| s.is_empty() || s.len() > 512) {
        return Err("invalid_identity");
    }
    Ok(claims)
}
fn scope_granted(value: &Value) -> bool {
    value["scope"].as_str().is_some_and(|s| s.split_whitespace().any(|part| part == PLAN_SCOPE))
}
fn token_field<'a>(value: &'a Value, name: &str) -> Result<&'a str> {
    value[name].as_str().filter(|s| !s.is_empty() && s.len() <= 32_768 && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or("invalid_token_response")
}
fn install_access(account: &mut Account, value: &Value, keep_refresh: bool) -> Result<()> {
    if value["token_type"].as_str().is_none_or(|s| !s.eq_ignore_ascii_case("bearer")) {
        return Err("invalid_token_response");
    }
    let access = token_field(value, "access_token")?;
    let lifetime = value["expires_in"].as_i64().filter(|n| *n > 0 && *n <= 604_800)
        .ok_or("invalid_token_response")?;
    let refresh = if value.get("refresh_token").is_none() { if keep_refresh { &account.refresh } else { "" } }
        else { token_field(value, "refresh_token")? };
    account.refresh = refresh.to_owned();
    account.access = access.to_owned();
    account.expires_at = now() + lifetime;
    Ok(())
}
fn model_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn parse_catalog(body: &Value) -> Result<Vec<CatalogModel>> {
    let list = body["models"].as_array().ok_or("invalid_model_catalog")?;
    let mut seen = std::collections::HashSet::new();
    Ok(list.iter().filter_map(|item| {
        let slug = item["slug"].as_str()?.trim();
        if item["visibility"] != "list" || !model_slug(slug) || !seen.insert(slug) { return None; }
        let label = item["display_name"].as_str().filter(|s| !s.is_empty() && s.len() <= 256).unwrap_or(slug);
        Some(CatalogModel { slug: slug.to_owned(), display_name: label.to_owned() })
    }).take(128).collect())
}
fn models(client: &reqwest::blocking::Client, access: &str) -> Result<Vec<CatalogModel>> {
    let response = client.get(format!("{RESOURCE}/models")).bearer_auth(access).send()
        .map_err(|_| "provider_request_failed")?;
    parse_catalog(&json_response(response)?)
}
fn refresh(vault: &Vault, account: &mut Account, client: &reqwest::blocking::Client) -> Result<()> {
    if !account.access.is_empty() && account.expires_at > now() + 60 { return Ok(()); }
    if account.refresh.is_empty() { return Err("chatgpt_plan_reauthorization_required"); }
    let response = client.post(TOKEN).form(&[
        ("grant_type", "refresh_token"),
        ("client_id", account.client_id.as_str()),
        ("refresh_token", account.refresh.as_str()),
        ("resource", RESOURCE),
    ]).send().map_err(|_| "provider_request_failed")?;
    if response.status() == reqwest::StatusCode::BAD_REQUEST || response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("chatgpt_plan_reauthorization_required");
    }
    let val = json_response(response)?;
    if val.get("scope").is_some() && !scope_granted(&val) { return Err("chatgpt_plan_reauthorization_required"); }
    install_access(account, &val, true)?;
    save(vault, account)
}

fn callback_url(target: &str) -> Result<BTreeMap<String, String>> {
    if !target.starts_with("/auth/callback?") || target.len() > 8192 { return Err("invalid_callback"); }
    let (_, query) = target.split_once('?').ok_or("invalid_callback")?;
    let mut fields = BTreeMap::new();
    for (k,v) in url::form_urlencoded::parse(query.as_bytes()) {
        if fields.insert(k.into_owned(), v.into_owned()).is_some() { return Err("invalid_callback"); }
    }
    Ok(fields)
}
fn callback_page(request: tiny_http::Request, status: u16, message: &'static str) {
    let mut response = Response::from_string(message).with_status_code(status);
    for (name, value) in [("Cache-Control", "no-store"), ("Referrer-Policy", "no-referrer"), ("Content-Security-Policy", "default-src 'none'")] {
        if let Ok(header) = Header::from_bytes(name.as_bytes(), value.as_bytes()) { response.add_header(header); }
    }
    let _ = request.respond(response);
}
fn callback_client(params: &BTreeMap<String, String>, issued: &str) -> Result<String> {
    let returned = params.get("client_id").map(String::as_str);
    if !issued.is_empty() && returned.is_some_and(|id| id != issued) { return Err("invalid_client"); }
    let id = returned.or_else(|| (!issued.is_empty()).then_some(issued)).ok_or("invalid_client")?;
    if id.is_empty() || id == "dynamic_agent_client" || id.len() > 256
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err("invalid_client");
    }
    Ok(id.to_owned())
}
struct Flow {
    id: String,
    state: String,
    nonce: String,
    verifier: String,
    redirect: String,
    client: String,
    subject: String,
}
fn still_pending(path: &PathBuf, id: &str) -> bool {
    ATTEMPT.lock().is_ok_and(|a| a.as_ref().is_some_and(|a| &a.vault_path == path && a.id == id && a.pending))
}
fn finish(path: &PathBuf, id: &str, result: Result<()>) {
    if let Ok(mut a) = ATTEMPT.lock() {
        if let Some(a) = a.as_mut().filter(|a| &a.vault_path == path && a.id == id && a.pending) {
            a.pending = false;
            a.error = result.err();
        }
    }
}
fn exchange(store: &Store, path: &PathBuf, flow: &Flow, params: &BTreeMap<String, String>) -> Result<()> {
    if params.contains_key("error") { return Err("authorization_declined"); }
    let client_id = callback_client(params, &flow.client)?;
    let code = params.get("code").filter(|s| !s.is_empty()).ok_or("invalid_callback")?;
    let client = http()?;
    let tok = json_response(client.post(TOKEN).form(&[
        ("grant_type", "authorization_code"), ("code", code.as_str()),
        ("client_id", client_id.as_str()), ("redirect_uri", flow.redirect.as_str()),
        ("code_verifier", flow.verifier.as_str()), ("resource", RESOURCE),
    ]).send().map_err(|_| "provider_request_failed")?)?;
    let keys = json_response(client.get(JWKS).send().map_err(|_| "provider_request_failed")?)?;
    let identity = verify_identity(token_field(&tok, "id_token")?, &client_id, &flow.nonce, &keys)?;
    let subject = identity["sub"].as_str().ok_or("invalid_identity")?;
    if !flow.subject.is_empty() && subject != flow.subject { return Err("account_mismatch"); }
    let mut account = Account {
        client_id, subject: subject.to_owned(),
        label: identity["email"].as_str().filter(|s| !s.is_empty() && s.len() <= 256).unwrap_or("ChatGPT").into(),
        ..Account::default()
    };
    let granted = scope_granted(&tok);
    if granted {
        install_access(&mut account, &tok, false)?;
        // Keep the validated account if model listing is transiently unavailable.
        account.models = models(&client, &account.access).unwrap_or_default();
    }
    let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
    if !still_pending(path, &flow.id) { return Err("authorization_cancelled"); }
    let _account = account_lock(store)?;
    save(&vault(store)?, &account)?;
    finish(path, &flow.id, Ok(()));
    Ok(())
}
fn listen(server: Server, store: Store, path: PathBuf, flow: Flow) {
    let deadline = Instant::now() + TTL;
    while Instant::now() < deadline && still_pending(&path, &flow.id) {
        let request = match server.recv_timeout(Duration::from_millis(200)) {
            Ok(Some(req)) => req, Ok(None) => continue, Err(_) => break,
        };
        let Ok(params) = callback_url(request.url()) else {
            callback_page(request, 404, "Not found.");
            continue;
        };
        if request.method() != &Method::Get || params.get("state") != Some(&flow.state) {
            callback_page(request, 400, "This sign-in attempt did not match.");
            continue;
        }
        // No script, credentials or application data are returned to this listener.
        callback_page(request, 200, "Return to Nola to check the result of your ChatGPT sign-in.");
        let result = exchange(&store, &path, &flow, &params);
        finish(&path, &flow.id, result);
        return;
    }
    finish(&path, &flow.id, Err("authorization_expired"));
}
fn start(store: &Store) -> Result<Value> {
    let _session = SESSION.lock().map_err(|_| "session_unavailable")?;
    let _account = account_lock(store)?;
    let mut attempt = ATTEMPT.lock().map_err(|_| "session_unavailable")?;
    if attempt.as_ref().is_some_and(|v| v.pending) { return Err("authorization_already_pending"); }
    let account = read_if_present(store)?;
    let host = match store.get_kv(HOST_ID).map_err(|_| "storage_error")? {
        Some(v) => v.as_str().ok_or("storage_error")?.to_owned(),
        None => {
            let id = format!("nola-{}", random()?);
            store.set_kv(HOST_ID, &json!(id)).map_err(|_| "storage_error")?;
            id
        }
    };
    let srv = Server::http("127.0.0.1:0").map_err(|_| "callback_unavailable")?;
    let port = srv.server_addr().to_ip().ok_or("callback_unavailable")?.port();
    let flow = Flow { id: random()?, state: random()?, nonce: random()?, verifier: random()?,
        redirect: format!("http://127.0.0.1:{port}/auth/callback"),
        client: account.client_id,
        subject: account.subject,
    };
    let mut url = Url::parse(AUTHORIZE).map_err(|_| "authorization_unavailable")?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("client_id", if flow.client.is_empty() { "dynamic_agent_client" } else { &flow.client })
            .append_pair("ext_agent_host_id", &host).append_pair("response_type", "code")
            .append_pair("redirect_uri", &flow.redirect).append_pair("scope", SCOPE)
            .append_pair("resource", RESOURCE).append_pair("state", &flow.state)
            .append_pair("nonce", &flow.nonce).append_pair("code_challenge_method", "S256")
            .append_pair("code_challenge", &challenge);
        if flow.client.is_empty() { q.append_pair("agent_name_hint", "Nola"); }
    }
    let path = plan_vault_path(store);
    let id = flow.id.clone();
    *attempt = Some(Attempt { vault_path: path.clone(), id: id.clone(), pending: true, error: None });
    let owned_store = store.clone();
    if std::thread::Builder::new().name("nola-chatgpt-plan".into())
        .spawn(move || listen(srv, owned_store, path, flow)).is_err() {
        *attempt = None;
        return Err("callback_unavailable");
    }
    Ok(json!({"state":"pending", "attemptId":id, "authorizationUrl":url.as_str()}))
}
fn status(store: &Store) -> Result<Value> {
    let account = read_if_present(store)?;
    let path = plan_vault_path(store);
    let a = ATTEMPT.lock().map_err(|_| "session_unavailable")?;
    let a = a.as_ref().filter(|a| a.vault_path == path);
    if !a.is_some_and(|a| a.pending) && !account.plan_enabled() && !account.signed_in() {
        if let Some(siwc) = read_siwc_fallback(store) {
            return Ok(json!({
                "state": "connected",
                "attemptId": Value::Null,
                "error": a.and_then(|a| a.error),
                "account": siwc.label,
                "models": siwc.models.iter().map(|m| json!({"id": profile_id(&siwc.source, &m.slug), "name": m.display_name})).collect::<Vec<_>>()
            }));
        }
    }
    let state = if a.is_some_and(|a| a.pending) { "pending" }
        else if account.plan_enabled() { "connected" }
        else if account.signed_in() && !account.label.is_empty() { "plan_disabled" }
        else { "signed_out" };
    Ok(json!({"state":state,"attemptId":a.filter(|a| a.pending).map(|a| &a.id),"error":a.and_then(|a| a.error),"account":if account.label.is_empty() { None } else { Some(&account.label) },
        "models":account.models.iter().map(|m| json!({"id":profile_id(&account.source(), &m.slug), "name":m.display_name})).collect::<Vec<_>>() }))
}
fn cancel(store: &Store, id: &str) -> Result<Value> {
    let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
    let path = plan_vault_path(store);
    finish(&path, id, Err("authorization_cancelled"));
    drop(_guard);
    status(store)
}
fn sign_out(store: &Store) -> Result<Value> {
    let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
    let _account = account_lock(store)?;
    let path = plan_vault_path(store);
    if let Some(a) = ATTEMPT.lock().map_err(|_| "session_unavailable")?.as_mut().filter(|a| a.vault_path == path) {
        a.pending = false;
        a.error = None;
    }
    let vault = vault(store)?;
    let mut account = read(&vault)?;
    let confirmed = account.refresh.is_empty() || http().and_then(|c| c.post(REVOKE).form(&[
        ("token", account.refresh.as_str()), ("token_type_hint", "refresh_token"),
        ("client_id", account.client_id.as_str())]).send().map_err(|_| "provider_request_failed"))
        .is_ok_and(|res| res.status() == reqwest::StatusCode::OK);
    account.access.clear();
    account.refresh.clear();
    account.expires_at = 0;
    account.models.clear();
    account.label.clear();
    account.subject.clear();
    account.client_id.clear();
    save(&vault,&account)?;
    Ok(json!({"state":"signed_out","remoteRevoked":confirmed,"models":[]}))
}
pub(crate) fn handle(store: &Store, action: &str, body: &Value) -> (u16, Value) {
    let result = match action {
        "status" => status(store),
        "start" => start(store),
        "cancel" => body["attemptId"].as_str().ok_or("invalid_callback").and_then(|id| cancel(store,id)),
        "disconnect" => sign_out(store),
        "refresh-models" => (|| {
            let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
            let _account = account_lock(store)?;
            let vault = vault(store)?;
            let mut account = read(&vault)?;
            let client = http()?;
            refresh(&vault,&mut account,&client)?;
            account.models = models(&client,&account.access)?;
            save(&vault,&account)?;
            status(store)
        })(),
        _ => Err("invalid_operation"),
    };
    match result { Ok(result) => (200,result), Err(e) => (400,json!({"error":e})) }
}
fn profile_id(source: &str, model: &str) -> String { format!("{source}/{model}") }
pub(crate) fn add_profiles(store: &Store, payload: &mut Value) {
    let Some(profiles) = payload["profiles"].as_array_mut() else { return; };
    if let Ok(account) = read_if_present(store) {
        if account.plan_enabled() {
            let source = account.source();
            for (index, model) in account.models.iter().enumerate() {
                profiles.push(json!({
                    "id":profile_id(&source,&model.slug), "provider":"chatgpt-plan", "connectionId":source,
                    "displayName":model.display_name,"modelName":model.slug,"revision":0,"enabled":true,
                    "selected":false,"priority":50,"order":index,"capabilities":["chat"],"parameters":{},
                    "endpoint":{"id":source,"name":"ChatGPT","baseURL":RESOURCE,"wireProtocol":"responses","enabled":true,"order":999}
                }));
            }
            return;
        }
    }
    if let Some(siwc) = read_siwc_fallback(store) {
        for (index, model) in siwc.models.iter().enumerate() {
            profiles.push(json!({
                "id":profile_id(&siwc.source,&model.slug), "provider":"chatgpt-plan", "connectionId":siwc.source,
                "displayName":model.display_name,"modelName":model.slug,"revision":0,"enabled":true,
                "selected":false,"priority":50,"order":index,"capabilities":["chat"],"parameters":{},
                "endpoint":{"id":siwc.source,"name":"ChatGPT","baseURL":SIWC_ENDPOINT,"wireProtocol":"siwc_responses","enabled":true,"order":999}
            }));
        }
    }
}
pub(crate) fn is_loopback_host(host: &str) -> bool {
    !host.is_empty() && !host.bytes().any(|b| b"/?#@\\".contains(&b) || b.is_ascii_whitespace())
        && Url::parse(&format!("http://{host}")).is_ok_and(|url| {
            matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        })
}
pub(crate) fn is_plan_reference(s: &str) -> bool { s.starts_with(SOURCE_PREFIX) }
pub(crate) fn route(store: &Store, source: &str, selection: &str) -> Result<ModelRouteConfig> {
    let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
    if plan_vault_path(store).is_file() {
        let _account = account_lock(store)?;
        let vault = vault(store)?;
        let mut account = read(&vault)?;
        if account.plan_enabled() && account.source() == source {
            let model = account.models.iter().find(|m| profile_id(source,&m.slug) == selection || m.slug == selection)
                .map(|m| m.slug.clone()).ok_or("chatgpt_model_unavailable")?;
            refresh(&vault, &mut account, &http()?)?;
            let context_window = crate::model_catalog::resolve_model_context_window(
                None,
                RESOURCE,
                &model,
                false,
            );
            let cache_key = profile_id(source, &model);
            let mut capabilities = ModelCapabilities::default();
            capabilities.reasoning = true;
            return Ok(ModelRouteConfig {
                connection_id:source.to_owned(), endpoint:RESOURCE.into(), protocol:ModelProtocol::OpenAiResponses,
                model, api_key:account.access, context_window, compact_threshold_tokens:None,
                max_output_tokens:None, temperature:None, top_p:None, top_k:None,
                capabilities, reasoning_effort:None, prompt_cache_key:Some(cache_key),
            });
        }
    }
    if let Some(siwc) = read_siwc_fallback(store) {
        if siwc.source == source && !siwc.access.is_empty() {
            let model = siwc.models.iter().find(|m| profile_id(source, &m.slug) == selection || m.slug == selection)
                .map(|m| m.slug.clone()).ok_or("chatgpt_model_unavailable")?;
            let context_window = crate::model_catalog::resolve_model_context_window(
                None,
                SIWC_ENDPOINT,
                &model,
                false,
            );
            let cache_key = profile_id(source, &model);
            let mut capabilities = ModelCapabilities::default();
            capabilities.reasoning = true;
            return Ok(ModelRouteConfig {
                connection_id: source.to_owned(),
                endpoint: SIWC_ENDPOINT.into(),
                protocol: ModelProtocol::SiwcResponses,
                model,
                api_key: siwc.access,
                context_window,
                compact_threshold_tokens: None,
                max_output_tokens: None,
                temperature: None,
                top_p: None,
                top_k: None,
                capabilities,
                reasoning_effort: None,
                prompt_cache_key: Some(cache_key),
            });
        }
    }
    Err("chatgpt_plan_reauthorization_required")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projected_models_never_serialize_tokens_or_use_another_account() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("fixture.db")).unwrap();
        crate::config::bind_store_vault_path(&store, &dir.path().join("vault.json")).unwrap();
        let account = Account {
            client_id: "oaiapp_fixture".into(),
            subject: "verified-fixture".into(),
            label: "Fixture".into(),
            access: "fixture-access-only".into(),
            refresh: "fixture-refresh-only".into(),
            expires_at: now() + 3600,
            models: vec![CatalogModel { slug: "gpt-fixture".into(), display_name: "Fixture".into() }],
        };
        let source = account.source();
        save(&vault(&store).unwrap(), &account).unwrap();
        let api_vault = Vault::open(dir.path().join("vault.json")).unwrap();
        assert!(api_vault.get_secret(SECRET).unwrap().is_none());
        let mut output = json!({"profiles":[]});
        add_profiles(&store, &mut output);
        assert_eq!(output["profiles"][0]["endpoint"]["id"], source);
        assert_eq!(
            output["profiles"][0]["displayName"], "Fixture",
            "chatgpt_plan profile displayName must not append redundant ' · ChatGPT' suffix"
        );
        assert!(!output.to_string().contains("fixture-access-only"));
        assert!(!output.to_string().contains("fixture-refresh-only"));
        let selection = profile_id(&source, "gpt-fixture");
        assert!(route(&store, "chatgpt-plan:other", &selection).is_err());
        assert!(route(&store, &source, "gpt-other").is_err());
        let bound = route(&store, &source, &selection).unwrap();
        assert_eq!(bound.endpoint, RESOURCE);
        assert_eq!(bound.api_key, account.access);
        assert!(
            bound.context_window >= 128_000,
            "chatgpt-plan route must not hardcode 32k window, got {}",
            bound.context_window
        );
        assert!(bound.capabilities.reasoning, "chatgpt-plan route must enable reasoning");
        assert!(
            bound
                .prompt_cache_key
                .as_deref()
                .is_some_and(|k| k.starts_with(SOURCE_PREFIX) && !k.is_empty()),
            "chatgpt-plan route must set non-empty prompt_cache_key, got {:?}",
            bound.prompt_cache_key
        );
        assert!(is_loopback_host("127.0.0.1:1234"));
        assert!(!is_loopback_host("untrusted.example"));
        assert!(!is_loopback_host("untrusted.example@127.0.0.1"));
    }

    #[test]
    fn catalog_only_exposes_selectable_models_and_callback_is_unambiguous() {
        let models = parse_catalog(&json!({"models":[
            {"visibility":"list","slug":"gpt-fixture","display_name":"Fixture"},
            {"visibility":"hidden","slug":"hidden"},{"visibility":"list","slug":"gpt-fixture"},
            {"visibility":"list","slug":"../../not-a-model"}
        ]})).unwrap();
        assert_eq!(models.len(),1);
        assert_eq!(models[0].slug,"gpt-fixture");
        assert!(callback_url("/auth/callback?state=a&state=b").is_err());
        assert!(callback_url("/?state=a").is_err());
        let p=callback_url("/auth/callback?state=a&code=b&client_id=oaiapp_registered").unwrap();
        assert!(callback_client(&p,"oaiapp_other").is_err());
        assert_eq!(callback_client(&p,"").unwrap(),"oaiapp_registered");
        assert!(!scope_granted(&json!({"scope":"openid profile"})));
    }

    #[test]
    fn siwc_and_chatgpt_plan_bridge_read_through_without_token_leakage() {
        // Direction A: SIWC signed in (KV + main vault), no `.chatgpt-plan.json` side-vault.
        let dir_a = tempfile::tempdir().unwrap();
        let store_a = Store::open(&dir_a.path().join("siwc.db")).unwrap();
        let vault_path_a = dir_a.path().join("vault.json");
        crate::config::bind_store_vault_path(&store_a, &vault_path_a).unwrap();
        let main_vault_a = Vault::open(vault_path_a).unwrap();
        let siwc_secret = "siwc-secret-access-token-xyz";
        main_vault_a
            .set_secret("siwc_access_token:acct-siwc-1", siwc_secret)
            .unwrap();
        store_a
            .set_kv(
                "siwc_account",
                &json!({
                    "account_id": "acct-siwc-1",
                    "email": "siwc-user@example.com",
                    "display_name": "siwc-user@example.com",
                    "authenticated": true
                }),
            )
            .unwrap();
        store_a
            .set_kv(
                "siwc_connection:acct-siwc-1",
                &json!({
                    "revision": 1,
                    "document": {
                        "catalog": {
                            "models": [
                                {"model_id": "gpt-5.4-codex", "display_name": "GPT-5.4 Codex"}
                            ]
                        }
                    }
                }),
            )
            .unwrap();

        let (code, status_json) = handle(&store_a, "status", &json!({}));
        assert_eq!(code, 200);
        assert_eq!(status_json["state"], "connected");
        assert_eq!(status_json["account"], "siwc-user@example.com");
        assert_eq!(status_json["models"].as_array().unwrap().len(), 1);
        assert!(!status_json.to_string().contains(siwc_secret));
        assert!(
            !plan_vault_path(&store_a).exists(),
            "read-through from SIWC must not create or copy tokens into .chatgpt-plan.json"
        );

        let mut profiles_payload = json!({"profiles": []});
        add_profiles(&store_a, &mut profiles_payload);
        let prof = &profiles_payload["profiles"][0];
        assert_eq!(prof["modelName"], "gpt-5.4-codex");
        assert_eq!(prof["endpoint"]["wireProtocol"], "siwc_responses");
        assert!(!profiles_payload.to_string().contains(siwc_secret));

        let source = prof["connectionId"].as_str().unwrap();
        let selection = prof["id"].as_str().unwrap();
        let routed = route(&store_a, source, selection).unwrap();
        assert_eq!(routed.protocol, ModelProtocol::SiwcResponses);
        assert_eq!(routed.endpoint, SIWC_ENDPOINT);
        assert_eq!(routed.model, "gpt-5.4-codex");
        assert_eq!(routed.api_key, siwc_secret);
        assert!(!plan_vault_path(&store_a).exists());

        // Direction B: `chatgpt_plan` signed in (`.chatgpt-plan.json`), no `siwc_account` or `siwc_access_token`.
        let dir_b = tempfile::tempdir().unwrap();
        let store_b = Store::open(&dir_b.path().join("plan.db")).unwrap();
        let vault_path_b = dir_b.path().join("vault.json");
        crate::config::bind_store_vault_path(&store_b, &vault_path_b).unwrap();
        let plan_access = "plan-secret-access-token-abc";
        let plan_refresh = "plan-secret-refresh-token-def";
        let plan_account = Account {
            client_id: "oaiapp_bridge".into(),
            subject: "sub-bridge-1".into(),
            label: "plan-user@example.com".into(),
            access: plan_access.into(),
            refresh: plan_refresh.into(),
            expires_at: now() + 3600,
            models: vec![CatalogModel {
                slug: "gpt-5.4".into(),
                display_name: "GPT-5.4".into(),
            }],
        };
        save(&vault(&store_b).unwrap(), &plan_account).unwrap();
        let main_vault_b = Vault::open(vault_path_b).unwrap();

        let siwc_status = crate::cli::model_siwc::query_siwc_status(&store_b, &main_vault_b);
        assert_eq!(siwc_status["status"], "connected");
        assert_eq!(siwc_status["authenticated"], true);
        assert_eq!(siwc_status["account"]["email"], "plan-user@example.com");
        assert_eq!(siwc_status["account"]["source"], "chatgpt_plan");
        assert!(!siwc_status.to_string().contains(plan_access));
        assert!(!siwc_status.to_string().contains(plan_refresh));

        let summary = read_bridged_account_summary(&store_b).unwrap();
        let conn_snap =
            crate::cli::model_siwc::bridged_chatgpt_plan_connection_snapshot(&summary, 1);
        assert_eq!(
            conn_snap["document"]["catalog"]["models"][0]["model_id"],
            "gpt-5.4"
        );
        assert!(!conn_snap.to_string().contains(plan_access));
        assert!(!conn_snap.to_string().contains(plan_refresh));
        assert!(
            main_vault_b.get_secret("siwc_access_token").unwrap().is_none(),
            "read-through from chatgpt_plan must not copy raw tokens into main vault"
        );
    }
}

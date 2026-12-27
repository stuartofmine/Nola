// SPDX-License-Identifier: AGPL-3.0-only
//! Official ChatGPT plan authorization for the local Web/Windows Host.
//! Tokens never enter the public model catalog, applied config or gateway.
use crate::json_args::JsonValueExt;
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

const AUTHORIZE: &str = "https://auth.openai.com/oauth/authorize";
const TOKEN: &str = "https://auth.openai.com/oauth/token";
const REVOKE: &str = "https://auth.openai.com/oauth/revoke";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const ISSUER: &str = "https://auth.openai.com";
const OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
pub(crate) const RESOURCE: &str = "https://api.openai.com/v1";
const SIWC_ENDPOINT: &str = "https://chatgpt.com/backend-api/codex";
pub(crate) const SOURCE_PREFIX: &str = "chatgpt-plan:";
const SCOPE: &str = "openid profile email offline_access";
const SECRET: &str = "web:chatgpt-plan:v1";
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

struct AccountLock(std::fs::File);

impl Drop for AccountLock {
    fn drop(&mut self) {
        // A concurrently spawned child can still hold a duplicate until exec.
        // Release our lock at the end of the operation even during that window.
        let _ = self.0.unlock();
    }
}

fn account_lock(store: &Store) -> Result<AccountLock> {
    let path = plan_vault_path(store).with_extension("chatgpt-plan.lock");
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|_| "session_unavailable")?;
    }
    let file = std::fs::File::options().read(true).write(true).create(true).truncate(false)
        .open(path).map_err(|_| "session_unavailable")?;
    file.try_lock().map_err(|_| "chatgpt_plan_busy")?;
    Ok(AccountLock(file))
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
        let Some(slug) = item.str_any(&["model_id", "slug", "id"])
            .map(str::trim)
            .filter(|s| model_slug(s))
        else {
            continue;
        };
        if !seen.insert(slug.to_string()) {
            continue;
        }
        let display_name = item.str_any(&["display_name", "name"])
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
        if kv.bool_any(&["authenticated"]) == Some(false) {
            return None;
        }
    }
    let meta = siwc_kv.filter(|v| v.is_object()).or_else(|| {
        store
            .list_module_records::<Value>("model_account")
            .ok()?
            .into_iter()
            .find(|rec| {
                rec.str_any(&["source"]) == Some("nola_chatgpt")
                    && rec.str_any(&["state"]) == Some("ready")
            })
    });
    let account_id = meta
        .as_ref()
        .and_then(|m| {
            m.str_any(&["account_id", "id"])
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
            m.str_any(&["email", "display_name"])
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
    let nonce_ok = claims["nonce"].as_str().is_none_or(|n| n == nonce);
    if claims["iss"] != ISSUER || !nonce_ok
        || !(aud == client_id || aud.as_array().is_some_and(|a| a.iter().any(|item| item == client_id)))
        || claims["exp"].as_i64().is_none_or(|exp| exp <= now())
        || claims["nbf"].as_i64().is_some_and(|nbf| nbf > now() + 30)
        || claims["sub"].as_str().is_none_or(|s| s.is_empty() || s.len() > 512) {
        return Err("invalid_identity");
    }
    Ok(claims)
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
fn default_siwc_models(account_id: &str) -> Vec<CatalogModel> {
    let snap = crate::cli::model_siwc::siwc_default_connection_snapshot(account_id, 1);
    snap.pointer("/document/catalog/models")
        .and_then(Value::as_array)
        .map(|arr| parse_siwc_catalog_models(arr))
        .unwrap_or_default()
}
fn models(account_id: &str, access: &str) -> Result<Vec<CatalogModel>> {
    if let Some(live) = crate::cli::model_siwc::fetch_siwc_live_models(access) {
        let parsed = parse_siwc_catalog_models(&live);
        if !parsed.is_empty() {
            return Ok(parsed);
        }
    }
    Ok(default_siwc_models(account_id))
}
fn refresh(vault: &Vault, account: &mut Account, client: &reqwest::blocking::Client) -> Result<()> {
    if !account.access.is_empty() && account.expires_at > now() + 60 { return Ok(()); }
    if account.refresh.is_empty() { return Err("chatgpt_plan_reauthorization_required"); }
    let client_id = if account.client_id.is_empty() { OAUTH_CLIENT_ID } else { account.client_id.as_str() };
    let response = client.post(TOKEN).form(&[
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", account.refresh.as_str()),
    ]).send().map_err(|_| "provider_request_failed")?;
    if response.status() == reqwest::StatusCode::BAD_REQUEST || response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return Err("chatgpt_plan_reauthorization_required");
    }
    let val = json_response(response)?;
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
        ("code_verifier", flow.verifier.as_str()),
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
    install_access(&mut account, &tok, false)?;
    account.models = models(&account.subject, &account.access).unwrap_or_else(|_| default_siwc_models(&account.subject));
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
    let srv = Server::http("127.0.0.1:1455")
        .or_else(|_| Server::http("127.0.0.1:0"))
        .map_err(|_| "callback_unavailable")?;
    let port = srv.server_addr().to_ip().ok_or("callback_unavailable")?.port();
    let flow = Flow { id: random()?, state: random()?, nonce: random()?, verifier: random()?,
        redirect: format!("http://localhost:{port}/auth/callback"),
        client: OAUTH_CLIENT_ID.to_owned(),
        subject: account.subject,
    };
    let mut url = Url::parse(AUTHORIZE).map_err(|_| "authorization_unavailable")?;
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(flow.verifier.as_bytes()));
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &flow.client)
            .append_pair("redirect_uri", &flow.redirect)
            .append_pair("scope", SCOPE)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("id_token_add_organizations", "true")
            .append_pair("codex_cli_simplified_flow", "true")
            .append_pair("originator", "codex_cli_rs")
            .append_pair("state", &flow.state);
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
    // Also mark the bridged CLI SIWC session signed-out and clear its vault tokens so
    // `status()` does not immediately re-hydrate `"connected"` via `read_siwc_fallback(store)`.
    let _ = store.set_kv("siwc_account", &json!({"authenticated": false}));
    let main_vault_path = crate::config::resolve_vault_path_for_store(store);
    if main_vault_path.is_file() {
        if let Ok(main_vault) = nola_store::Vault::open(main_vault_path) {
            let _ = main_vault.delete_secret("siwc_access_token");
            let _ = main_vault.delete_secret("siwc_refresh_token");
        }
    }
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
            account.models = models(&account.subject, &account.access)?;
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
            let use_siwc = account.client_id == OAUTH_CLIENT_ID || account.client_id.is_empty();
            let base_url = if use_siwc { SIWC_ENDPOINT } else { RESOURCE };
            let wire_protocol = if use_siwc { "siwc_responses" } else { "responses" };
            for (index, model) in account.models.iter().enumerate() {
                profiles.push(json!({
                    "id":profile_id(&source,&model.slug), "provider":"chatgpt-plan", "connectionId":source,
                    "displayName":model.display_name,"modelName":model.slug,"revision":0,"enabled":true,
                    "selected":false,"priority":50,"order":index,"capabilities":["chat"],"parameters":{},
                    "endpoint":{"id":source,"name":"ChatGPT","baseURL":base_url,"wireProtocol":wire_protocol,"enabled":true,"order":999}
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
            let use_siwc = account.client_id == OAUTH_CLIENT_ID || account.client_id.is_empty();
            let endpoint_url = if use_siwc { SIWC_ENDPOINT } else { RESOURCE };
            let protocol = if use_siwc { ModelProtocol::SiwcResponses } else { ModelProtocol::OpenAiResponses };
            let context_window = crate::model_catalog::resolve_model_context_window(
                None,
                endpoint_url,
                &model,
                false,
            );
            let cache_key = profile_id(source, &model);
            let mut capabilities = ModelCapabilities::default();
            capabilities.reasoning = true;
            return Ok(ModelRouteConfig {
                connection_id:source.to_owned(), endpoint:endpoint_url.into(), protocol,
                model, api_key:account.access, context_window, compact_threshold_tokens:None,
                max_output_tokens:None, temperature:None, top_p:None, top_k:None,
                capabilities, reasoning_effort:None, prompt_cache_key:Some(cache_key), headers: Default::default(),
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
            let mut route = ModelRouteConfig {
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
                headers: Default::default(),
            };
            crate::config::ensure_fresh_route_credentials(store, &mut route);
            return Ok(route);
        }
    }
    Err("chatgpt_plan_reauthorization_required")
}

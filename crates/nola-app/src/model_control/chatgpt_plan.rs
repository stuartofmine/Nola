// SPDX-License-Identifier: AGPL-3.0-only
//! ChatGPT plan authorization for local mobile clients and the Web/Windows Host.
//! Tokens never enter the public model catalog, applied config or gateway.
use super::chatgpt_sign_in::{self as sign_in, random, Result, SignIn, Signed, REAUTHORIZE};
use crate::json_args::JsonValueExt;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use nola_store::{Store, Vault};
use nola_types::{ModelCapabilities, ModelProtocol, ModelRouteConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{path::PathBuf, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, time::Duration};
use nola_mcp::loopback::{Loopback, Visit};
use url::Url;

pub(crate) const SOURCE_PREFIX: &str = "chatgpt-plan:";
const SECRET: &str = "web:chatgpt-plan:v1";
const TTL: Duration = Duration::from_secs(300);

// A single renewable account per Web Host vault. Serialize token rotation,
// sign-out and callback commits within the active Host process.
static SESSION: Mutex<()> = Mutex::new(());
static ATTEMPT: Mutex<Option<Attempt>> = Mutex::new(None);
struct Attempt { vault_path: PathBuf, id: String, pending: bool, error: Option<&'static str>, stop: Arc<AtomicBool> }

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
    /// The name that an earlier session of the same person had, so that saved model choices stay valid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

impl Account {
    fn source(&self) -> String {
        if let Some(source) = &self.source { return source.clone(); }
        format!("{SOURCE_PREFIX}{}", hex::encode(Sha256::digest(
            format!("{}\0{}", self.client_id, self.subject).as_bytes())))
    }
    fn endpoint(&self) -> String { sign_in::endpoint(&self.client_id) }
    fn plan_enabled(&self) -> bool { !self.access.is_empty() || !self.refresh.is_empty() }
    fn signed_in(&self) -> bool { !self.client_id.is_empty() && !self.subject.is_empty() }
}

fn now() -> i64 { nola_types::now_ms() / 1000 }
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
    pub endpoint: String,
    pub label: String,
    pub models: Vec<(String, String)>,
}

struct BridgedSiwcAccount {
    source: String,
    endpoint: String,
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
            let snap = crate::cli::model_siwc::siwc_default_connection_snapshot(&account_id, "", 1);
            snap.pointer("/document/catalog/models")
                .and_then(Value::as_array)
                .map(|arr| parse_siwc_catalog_models(arr))
                .unwrap_or_default()
        });
    Some(BridgedSiwcAccount {
        source,
        endpoint: sign_in::endpoint(&crate::cli::model_siwc::client_of(&main_vault, &account_id)),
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
        endpoint: account.endpoint(),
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
/// A scheduling hint only. Identity and account binding must always come
/// from the verified ID token, never from an unverified access token.
pub(crate) fn access_expiry_hint(token: &str) -> Option<i64> {
    let mut parts = token.trim().split('.');
    let (Some(_), Some(payload), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next()) else { return None };
    if payload.len() > 32_768 { return None; }
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Value = serde_json::from_slice(&bytes).ok()?;
    let exp = claims.get("exp")?;
    exp.as_i64().or_else(|| exp.as_f64().map(|v| v as i64))
}

fn invalid_token_field(field: &'static str) -> &'static str {
    // Never log the response, request URL, or credential values.
    eprintln!("[Nola][ChatGPT] Invalid token response field={field}");
    "invalid_token_response"
}

fn token_field<'a>(value: &'a Value, name: &'static str) -> Result<&'a str> {
    value[name].as_str().filter(|s| !s.is_empty() && s.len() <= 32_768 && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| invalid_token_field(name))
}

fn install_access(account: &mut Account, value: &Value, keep_refresh: bool) -> Result<()> {
    // The ChatGPT exchange can return just the three tokens. If the server
    // specifies a token type it must be compatible with our Bearer transport.
    if let Some(kind) = value.get("token_type").filter(|v| !v.is_null()) {
        if !kind.as_str().is_some_and(|s| s.eq_ignore_ascii_case("bearer")) {
            return Err(invalid_token_field("token_type"));
        }
    }
    let access = token_field(value, "access_token")?;
    let issued = now();
    let declared = value.get("expires_in").filter(|v| !v.is_null()).map(|v| {
        let seconds = v.as_i64().or_else(|| v.as_str()?.parse::<i64>().ok());
        seconds.filter(|n| *n > 0).and_then(|n| issued.checked_add(n))
            .ok_or_else(|| invalid_token_field("expires_in"))
    }).transpose()?;
    // Respect the earlier deadline when both are present. For opaque tokens
    // without a lifetime, schedule a conservative refresh after one hour.
    let expires_at = declared.into_iter().chain(access_expiry_hint(access)).min()
        .unwrap_or_else(|| issued.saturating_add(3600));
    if expires_at <= issued { return Err(invalid_token_field("access_token.exp")); }
    let refresh = match value.get("refresh_token") {
        None | Some(Value::Null) if keep_refresh => account.refresh.as_str(),
        None => "",
        _ => token_field(value, "refresh_token")?,
    };
    account.refresh = refresh.to_owned();
    account.access = access.to_owned();
    account.expires_at = expires_at;
    Ok(())
}
fn model_slug(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
fn default_siwc_models(account_id: &str) -> Vec<CatalogModel> {
    let snap = crate::cli::model_siwc::siwc_default_connection_snapshot(account_id, "", 1);
    snap.pointer("/document/catalog/models")
        .and_then(Value::as_array)
        .map(|arr| parse_siwc_catalog_models(arr))
        .unwrap_or_default()
}
fn models(client: &str, account_id: &str, access: &str) -> Vec<CatalogModel> {
    let live = sign_in::models(client, access).map(|list| parse_siwc_catalog_models(&list)).unwrap_or_default();
    if live.is_empty() { default_siwc_models(account_id) } else { live }
}
fn refresh(vault: &Vault, account: &mut Account) -> Result<()> {
    if !account.access.is_empty() && account.expires_at > now() + 60 { return Ok(()); }
    let tokens = sign_in::renew(&account.client_id, &account.refresh)?;
    install_access(account, &tokens, true)?;
    save(vault, account)
}

/// A reply can take longer than a token is valid.
pub(crate) fn fresh_access(store: &Store, source: &str) -> Option<String> {
    let _guard = SESSION.lock().ok()?;
    let _account = account_lock(store).ok()?;
    let vault = vault(store).ok()?;
    let mut account = read(&vault).ok().filter(|account| account.plan_enabled() && account.source() == source)?;
    refresh(&vault, &mut account).ok()?;
    Some(account.access)
}

fn still_pending(path: &PathBuf, id: &str) -> bool {
    ATTEMPT.lock().is_ok_and(|a| a.as_ref().is_some_and(|a| &a.vault_path == path && a.id == id && a.pending))
}
fn finish(path: &PathBuf, id: &str, result: Result<()>) {
    if let Ok(mut a) = ATTEMPT.lock() {
        if let Some(a) = a.as_mut().filter(|a| &a.vault_path == path && a.id == id && a.pending) {
            a.pending = false;
            a.error = result.err();
            a.stop.store(true, Ordering::SeqCst);
        }
    }
}
fn commit(store: &Store, path: &PathBuf, id: &str, signed: Signed) -> Result<()> {
    let mut account = Account { client_id: signed.client, subject: signed.subject, ..Account::default() };
    account.label = signed.email.unwrap_or_else(|| "ChatGPT".into());
    install_access(&mut account, &signed.tokens, false)?;
    account.models = models(&account.client_id, &account.subject, &account.access);
    let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
    if !still_pending(path, id) { return Err("authorization_cancelled"); }
    let _account = account_lock(store)?;
    let vault = vault(store)?;
    let before = read(&vault)?;
    let same_person = before.label.contains('@') && before.label == account.label;
    if before.signed_in() && same_person && before.source() != account.source() { account.source = Some(before.source()); }
    save(&vault, &account)
}

fn start(store: &Store, body: &Value) -> Result<Value> {
    let _session = SESSION.lock().map_err(|_| "session_unavailable")?;
    let _account = account_lock(store)?;
    if ATTEMPT.lock().map_err(|_| "session_unavailable")?.as_ref().is_some_and(|v| v.pending) {
        return Err("authorization_already_pending");
    }
    let account = read_if_present(store)?;
    let browser = Loopback::open(&[0]).map_err(|_| "callback_unavailable")?;
    let flow = SignIn::new(store, browser.port(), &account.client_id, &account.subject, &account.label)?;
    let back = crate::signin_page::loopback_address(
        body.get("returnUrl").or_else(|| body.get("return_url")).and_then(Value::as_str),
    ).unwrap_or_else(|| "nola-account://chatgpt-complete".into());
    let (path, id, stop) = (plan_vault_path(store), random()?, Arc::new(AtomicBool::new(false)));
    let mut attempt = ATTEMPT.lock().map_err(|_| "session_unavailable")?;
    *attempt = Some(Attempt { vault_path: path.clone(), id: id.clone(), pending: true, error: None, stop: stop.clone() });
    let (answer, owned_store) = (json!({"state":"pending", "attemptId":id, "authorizationUrl":flow.address}), store.clone());
    if std::thread::Builder::new().name("nola-chatgpt-plan".into()).spawn(move || {
        // A declined sign-in has nothing to go back for, except to try again in the same window.
        let result = browser.wait(TTL, &stop, |address| match flow.visit(address, Some(&back), |signed| commit(&owned_store, &path, &id, signed)) {
            Visit::Done(result, page) => { finish(&path, &id, result); Visit::Done((), page) }
            Visit::Other(status) => Visit::Other(status),
        });
        if result.is_none() { finish(&path, &id, Err("authorization_expired")); }
    }).is_err() {
        *attempt = None;
        return Err("callback_unavailable");
    }
    Ok(answer)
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
        a.stop.store(true, Ordering::SeqCst);
    }
    let vault = vault(store)?;
    let account = read(&vault)?;
    let confirmed = sign_in::revoke(&account.client_id, &account.refresh);
    save(&vault, &Account::default())?;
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
    // Soft-delete any materialized `chatgpt-plan:*` profiles in SQLite and reset default chat model if it pointed to one.
    let ts = nola_types::now_ms();
    let _ = store.with_write_tx(|tx| {
        let mut removed = Vec::new();
        for mut row in tx.list_module_records::<Value>("model")? {
            let id = row.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
            let is_plan = id.starts_with(SOURCE_PREFIX)
                || row.get("provider").and_then(Value::as_str).is_some_and(|p| p.eq_ignore_ascii_case("chatgpt-plan") || p.eq_ignore_ascii_case("chatgpt"));
            if is_plan && row.get("deleted_at_ms").is_none_or(Value::is_null) && !id.is_empty() {
                removed.push(id.clone());
                let next_rev = row.get("revision").and_then(Value::as_i64).unwrap_or(1).saturating_add(1);
                row["enabled"] = json!(false);
                row["selected"] = json!(false);
                row["deleted_at_ms"] = json!(ts);
                row["updated_at_ms"] = json!(ts);
                row["revision"] = json!(next_rev);
                tx.put_module_record("model", &id, &row)?;
            }
        }
        if !removed.is_empty() {
            crate::product_settings::reset_removed_chat_default(tx, removed.iter().map(String::as_str), ts)?;
        }
        Ok(())
    });
    Ok(json!({"state":"signed_out","remoteRevoked":confirmed,"models":[]}))
}
pub(crate) fn handle(store: &Store, action: &str, body: &Value) -> (u16, Value) {
    let result = match action {
        "status" => status(store),
        "start" => start(store, body),
        "cancel" => body["attemptId"].as_str().ok_or("invalid_callback").and_then(|id| cancel(store,id)),
        "disconnect" => sign_out(store),
        "refresh-models" => (|| {
            let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
            let _account = account_lock(store)?;
            let vault = vault(store)?;
            let mut account = read(&vault)?;
            if account.plan_enabled() || !account.refresh.is_empty() {
                refresh(&vault, &mut account)?;
                account.models = models(&account.client_id, &account.subject, &account.access);
                save(&vault, &account)?;
            } else if read_siwc_fallback(store).is_none() {
                return Err(REAUTHORIZE);
            }
            drop(_account);
            drop(_guard);
            status(store)
        })(),
        _ => Err("invalid_operation"),
    };
    match result { Ok(result) => (200,result), Err(e) => (400,json!({"error":e})) }
}
fn profile_id(source: &str, model: &str) -> String { format!("{source}/{model}") }

fn plan_capabilities() -> ModelCapabilities {
    ModelCapabilities { reasoning: true, ..ModelCapabilities::default() }
}

struct PlanCatalog {
    source: String,
    models: Vec<CatalogModel>,
    endpoint: String,
}

fn plan_catalog(store: &Store) -> Option<PlanCatalog> {
    let account = read_if_present(store).ok()?;
    if account.plan_enabled() {
        return Some(PlanCatalog { source: account.source(), endpoint: account.endpoint(), models: account.models });
    }
    let siwc = read_siwc_fallback(store)?;
    Some(PlanCatalog { source: siwc.source, models: siwc.models, endpoint: siwc.endpoint })
}

const MODELS_OFF: &str = "chatgpt_plan_models_off";

/// The models of the plan that the person does not want to see in the picker.
fn models_off(store: &Store) -> std::collections::BTreeSet<String> {
    store.get_kv(MODELS_OFF).ok().flatten().and_then(|row| serde_json::from_value(row).ok()).unwrap_or_default()
}

pub(crate) fn is_off(store: &Store, slug: &str) -> bool { models_off(store).contains(slug) }

pub(crate) fn set_models_on(store: &Store, source: &str, models: Option<&[String]>, on: bool) -> std::result::Result<(), (&'static str, String)> {
    let catalog = plan_catalog(store).filter(|catalog| catalog.source == source).ok_or_else(|| ("not_found", source.to_owned()))?;
    let known: Vec<String> = catalog.models.into_iter().map(|model| model.slug).collect();
    let chosen = models.unwrap_or(&known);
    if let Some(name) = chosen.iter().find(|name| !known.contains(name)) { return Err(("not_found", format!("model '{name}' not found"))); }
    store.with_write_tx(|tx| {
        let mut off: std::collections::BTreeSet<String> = tx.get_kv(MODELS_OFF)?.and_then(|row| serde_json::from_value(row).ok()).unwrap_or_default();
        for name in chosen { if on { off.remove(name); } else { off.insert(name.clone()); } }
        tx.set_kv(MODELS_OFF, &json!(off))
    }).map_err(|e| ("storage_error", e.to_string()))
}

/// Check a saved selection against this account without refreshing credentials
/// or materializing the entire Web profile list on each native request.
pub(crate) fn profile_facts(store: &Store, id: &str, source: &str) -> Option<Value> {
    let slug = id.strip_prefix(source)?.strip_prefix('/')?;
    let catalog = plan_catalog(store)?;
    if catalog.source != source || !catalog.models.iter().any(|m| m.slug == slug) {
        return None;
    }
    Some(json!({
        "model": slug,
        "endpoint": catalog.endpoint,
        "wire_protocol": ModelProtocol::SiwcResponses,
        "capabilities": plan_capabilities(),
    }))
}

pub(crate) fn active_default_plan_profile_id(
    store: &Store,
    cfg: &crate::config::AppliedConfig,
) -> Option<String> {
    let catalog = plan_catalog(store)?;
    let match_slug = |candidate: &str| -> Option<String> {
        let trimmed = candidate.trim();
        let slug = trimmed
            .strip_prefix(&catalog.source)
            .and_then(|rest| rest.strip_prefix('/').or_else(|| rest.strip_prefix(':')))
            .unwrap_or(trimmed);
        catalog
            .models
            .iter()
            .find(|m| m.slug == slug || profile_id(&catalog.source, &m.slug) == trimmed)
            .map(|m| profile_id(&catalog.source, &m.slug))
    };
    if let Ok(crate::product_settings::ChatDefaultModelSelection::Profile(pid)) =
        crate::product_settings::chat_default_model(store)
    {
        return if is_plan_reference(&pid) { match_slug(&pid) } else { None };
    }
    let def = cfg.llm.default_model.as_ref()?;
    if !is_plan_reference(def.connection.trim()) && !is_plan_reference(def.model.trim()) {
        return None;
    }
    if def.connection.trim() == catalog.source || is_plan_reference(def.model.trim()) {
        match_slug(&def.model)
    } else {
        None
    }
}

pub(crate) fn add_profiles(store: &Store, payload: &mut Value) {
    let Some(profiles) = payload["profiles"].as_array_mut() else { return; };
    let Some(catalog) = plan_catalog(store) else { return; };
    let cfg = crate::config::load_active_config(store);
    let selected_plan_id = active_default_plan_profile_id(store, &cfg);
    let off = models_off(store);
    if selected_plan_id.is_some() {
        for existing in profiles.iter_mut() {
            if let Some(obj) = existing.as_object_mut() {
                obj.insert("selected".into(), json!(false));
            }
        }
    }
    for (index, model) in catalog.models.iter().enumerate() {
        let pid = profile_id(&catalog.source, &model.slug);
        let is_selected = selected_plan_id.as_deref() == Some(pid.as_str());
        let ctx = crate::model_catalog::resolve_model_context_window(
            None,
            &catalog.endpoint,
            &model.slug,
            false,
        );
        profiles.push(json!({
            "id": pid,
            "provider": "chatgpt-plan",
            "connectionId": catalog.source,
            "displayName": model.display_name,
            "modelName": model.slug,
            "revision": 0,
            "enabled": !off.contains(&model.slug),
            "selected": is_selected && !off.contains(&model.slug),
            "priority": if is_selected { 100 } else { 50 },
            "order": index,
            "reasoning": true,
            "capabilities": ["chat", "vision", "tools", "reasoning"],
            "executionCapabilities": {
                "toolCalls": true,
                "imageInput": true,
                "reasoning": true,
                "samplingParameters": false
            },
            "parameters": {
                "maxContextLength": ctx
            },
            "endpoint": {
                "id": catalog.source,
                "name": "ChatGPT",
                "baseURL": catalog.endpoint,
                "wireProtocol": ModelProtocol::SiwcResponses,
                "enabled": true,
                "order": 999
            }
        }));
    }
}
pub(crate) fn is_loopback_host(host: &str) -> bool {
    !host.is_empty() && !host.bytes().any(|b| b"/?#@\\".contains(&b) || b.is_ascii_whitespace())
        && Url::parse(&format!("http://{host}")).is_ok_and(|url| {
            matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        })
}
pub(crate) fn is_plan_reference(s: &str) -> bool { s.starts_with(SOURCE_PREFIX) }

/// Both native agent turns and auxiliary streams resolve credentials in the
/// owning application. A caller cannot override the URL, key, or headers.
pub(crate) fn native_route(
    store: &Store, obj: &serde_json::Map<String, Value>, endpoint: &str, model: &str,
) -> std::result::Result<ModelRouteConfig, String> {
    let source = if is_plan_reference(endpoint) {
        endpoint
    } else {
        model.split_once('/').map(|(id, _)| id).unwrap_or_default()
    };
    let mut route = route(store, source, model)
        .map_err(|e| format!("chatgpt_plan route unavailable: {e}"))?;
    route.max_output_tokens = obj.u64_any(&["max_output_tokens", "max_completion_tokens"])
        .and_then(|n| usize::try_from(n).ok()).filter(|&n| n > 0);
    route.reasoning_effort = obj.str_non_empty(&["reasoning_effort"]).map(str::to_owned);
    Ok(route)
}

pub(crate) fn route(store: &Store, source: &str, selection: &str) -> Result<ModelRouteConfig> {
    if is_off(store, selection.strip_prefix(source).and_then(|rest| rest.strip_prefix('/')).unwrap_or(selection)) { return Err("model_not_configured"); }
    let data_tier = nola_store::data_tier::connection_tier(store, source).map_err(|_| "storage_error")?;
    if plan_vault_path(store).is_file() {
        let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
        let _account = account_lock(store)?;
        let vault = vault(store)?;
        let mut account = read(&vault)?;
        if account.plan_enabled() && account.source() == source {
            let model = account.models.iter().find(|m| profile_id(source,&m.slug) == selection || m.slug == selection)
                .map(|m| m.slug.clone()).ok_or("chatgpt_model_unavailable")?;
            refresh(&vault, &mut account)?;
            let endpoint = account.endpoint();
            let context_window = crate::model_catalog::resolve_model_context_window(
                None,
                &endpoint,
                &model,
                false,
            );
            let cache_key = profile_id(source, &model);
            let capabilities = plan_capabilities();
            return Ok(ModelRouteConfig {
                connection_id:source.to_owned(), endpoint, protocol: ModelProtocol::SiwcResponses,
                model, api_key:account.access, context_window, compact_threshold_tokens:None,
                max_output_tokens:None, temperature:None, top_p:None, top_k:None,
                capabilities, reasoning_effort:None, prompt_cache_key:Some(cache_key), headers: Default::default(), data_tier, generation: Default::default(),
            });
        }
    }
    if let Some(siwc) = read_siwc_fallback(store) {
        if siwc.source == source && !siwc.access.is_empty() {
            let model = siwc.models.iter().find(|m| profile_id(source, &m.slug) == selection || m.slug == selection)
                .map(|m| m.slug.clone()).ok_or("chatgpt_model_unavailable")?;
            let context_window = crate::model_catalog::resolve_model_context_window(
                None,
                &siwc.endpoint,
                &model,
                false,
            );
            let cache_key = profile_id(source, &model);
            let capabilities = plan_capabilities();
            let mut route = ModelRouteConfig {
                connection_id: source.to_owned(),
                endpoint: siwc.endpoint,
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
                data_tier, generation: Default::default(),
            };
            crate::config::ensure_fresh_route_credentials(store, &mut route);
            return Ok(route);
        }
    }
    Err(REAUTHORIZE)
}

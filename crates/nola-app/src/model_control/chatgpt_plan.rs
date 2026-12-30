// SPDX-License-Identifier: AGPL-3.0-only
//! ChatGPT plan authorization for local mobile clients and the Web/Windows Host.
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
use tiny_http::{Method, Server, StatusCode};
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
    fn target(&self) -> (&'static str, ModelProtocol) {
        if self.client_id == OAUTH_CLIENT_ID || self.client_id.is_empty() {
            (SIWC_ENDPOINT, ModelProtocol::SiwcResponses)
        } else {
            (RESOURCE, ModelProtocol::OpenAiResponses)
        }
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
fn refresh(vault: &Vault, account: &mut Account) -> Result<()> {
    if !account.access.is_empty() && account.expires_at > now() + 60 { return Ok(()); }
    if account.refresh.is_empty() { return Err("chatgpt_plan_reauthorization_required"); }
    let client_id = if account.client_id.is_empty() { OAUTH_CLIENT_ID } else { account.client_id.as_str() };
    let response = http()?.post(TOKEN).form(&[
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
pub(crate) fn sanitize_loopback_return_url(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() || raw.len() > 512 { return None; }
    let parsed = Url::parse(raw).ok()?;
    if parsed.scheme() != "http"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
    {
        return None;
    }
    Some(parsed.into())
}

fn html_escape_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn render_oauth_callback_html(
    ok: bool,
    return_url: Option<&str>,
    deep_link: Option<&str>,
) -> (String, String) {
    let nonce = nola_types::new_id().replace('-', "");
    let safe_return = sanitize_loopback_return_url(return_url);
    let action_href = safe_return
        .as_deref()
        .or(deep_link)
        .unwrap_or("nola-account://chatgpt-complete");
    let ret_json = serde_json::to_string(&safe_return).unwrap_or_else(|_| "null".into());
    let deep_json = serde_json::to_string(&deep_link).unwrap_or_else(|_| "null".into());
    let ok_lit = if ok { "true" } else { "false" };
    let badge_color = if ok { "#198754" } else { "#c94a38" };
    let badge_icon = if ok { "✓" } else { "!" };
    let html = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Nola</title><style>
:root{{color-scheme:light dark;--bg:#f6f7f9;--card:#ffffff;--fg:#171a1f;--sub:#586170;--edge:#e1e5ec;--btn:#171a1f;--btn-fg:#ffffff}}
@media(prefers-color-scheme:dark){{:root{{--bg:#0f1114;--card:#181b20;--fg:#f2f4f8;--sub:#a6b0bf;--edge:#2d323b;--btn:#f2f4f8;--btn-fg:#111317}}}}
*{{box-sizing:border-box}}body{{margin:0;min-height:100dvh;display:grid;place-items:center;padding:20px;background:var(--bg);color:var(--fg);font:15px/1.55 -apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif}}
main{{width:min(100%,420px);padding:28px 26px;background:var(--card);border:1px solid var(--edge);border-radius:20px;box-shadow:0 12px 36px rgba(0,0,0,.08);text-align:center}}
.badge{{width:44px;height:44px;margin:0 auto 14px;border-radius:50%;display:grid;place-items:center;background:{badge_color};color:#fff;font-weight:700;font-size:20px}}
h1{{margin:0 0 8px;font-size:20px;font-weight:650;letter-spacing:-.01em}}p{{margin:0 0 20px;color:var(--sub);font-size:14px}}
a.btn{{display:inline-flex;align-items:center;justify-content:center;min-height:42px;padding:0 20px;border-radius:11px;background:var(--btn);color:var(--btn-fg);text-decoration:none;font-weight:600;font-size:14px}}
</style></head><body><main><div class="badge" aria-hidden="true">{badge_icon}</div><h1 id="t">ChatGPT sign-in finished</h1><p id="d">Returning to Nola automatically. If Nola does not come to the front, click below.</p><a id="b" class="btn" href="{action}">Return to Nola</a></main><script nonce="{nonce}">
(function(){{
  var ok={ok_lit},ret={ret_json},deep={deep_json};
  var copy={{
    "zh-Hans":ok?["ChatGPT 登录已完成","正在自动切回 Nola；若窗口未自动弹出，请点击下方按钮或直接关闭此页。","返回 Nola"]:["ChatGPT 授权未完成","请返回 Nola 查看详情或重新发起登录。","返回 Nola"],
    "zh-Hant":ok?["ChatGPT 登入已完成","正在自動返回 Nola；若視窗未自動彈出，請點擊下方按鈕或關閉此頁。","返回 Nola"]:["ChatGPT 授權未完成","請返回 Nola 查看詳情或重新發起登入。","返回 Nola"],
    "ja":ok?["ChatGPT ログイン完了","自動的に Nola に戻ります。切り替わらない場合は下のボタンを押してください。","Nola に戻る"]:["ChatGPT 認証が未完了です","Nola に戻って詳細を確認してください。","Nola に戻る"],
    "ko":ok?["ChatGPT 로그인 완료","자동으로 Nola로 돌아갑니다. 전환되지 않으면 아래 버튼을 누르세요.","Nola로 돌아가기"]:["ChatGPT 인증 미완료","Nola로 돌아가 다시 시도해 주세요.","Nola로 돌아가기"],
    "de":ok?["ChatGPT-Anmeldung abgeschlossen","Rückkehr zu Nola erfolgt automatisch. Falls nicht, unten klicken.","Zurück zu Nola"]:["ChatGPT-Anmeldung nicht abgeschlossen","Bitte kehren Sie zu Nola zurück und versuchen Sie es erneut.","Zurück zu Nola"],
    "es":ok?["Inicio de sesión en ChatGPT completado","Volviendo a Nola automáticamente. Si no cambia, pulsa abajo.","Volver a Nola"]:["Autorización de ChatGPT incompleta","Vuelve a Nola para revisar o reintentar.","Volver a Nola"],
    "fr":ok?["Connexion ChatGPT terminée","Retour automatique vers Nola. Sinon, cliquez ci-dessous.","Retourner à Nola"]:["Autorisation ChatGPT incomplète","Revenez dans Nola pour réessayer.","Retourner à Nola"],
    "ru":ok?["Вход в ChatGPT завершён","Автоматический возврат в Nola. Если окно не открылось, нажмите ниже.","Вернуться в Nola"]:["Авторизация ChatGPT не завершена","Вернитесь в Nola и попробуйте снова.","Вернуться в Nola"],
    "pt-BR":ok?["Login no ChatGPT concluído","Voltando para o Nola automaticamente. Se não abrir, clique abaixo.","Voltar ao Nola"]:["Login no ChatGPT incompleto","Volte ao Nola para revisar ou tentar novamente.","Voltar ao Nola"],
    "ar":ok?["اكتمل تسجيل الدخول إلى ChatGPT","جارٍ العودة إلى Nola تلقائيًا. إذا لم يُفتح Nola، فانقر أدناه.","العودة إلى Nola"]:["تسجيل الدخول إلى ChatGPT غير مكتمل","عُد إلى Nola للمراجعة أو المحاولة مرة أخرى.","العودة إلى Nola"],
    "it":ok?["Accesso a ChatGPT completato","Ritorno automatico a Nola. Se non si apre, fai clic qui sotto.","Torna a Nola"]:["Accesso a ChatGPT incompleto","Torna a Nola per controllare o riprovare.","Torna a Nola"],
    "hi":ok?["ChatGPT साइन-इन पूरा हुआ","स्वतः Nola पर वापस जा रहे हैं। यदि Nola नहीं खुलता है, तो नीचे क्लिक करें।","Nola पर लौटें"]:["ChatGPT साइन-इन अधूरा है","जांचने या फिर से प्रयास करने के लिए Nola पर लौटें।","Nola पर लौटें"],
    "id":ok?["Masuk ChatGPT selesai","Kembali ke Nola secara otomatis. Jika Nola tidak terbuka, klik di bawah.","Kembali ke Nola"]:["Masuk ChatGPT belum selesai","Kembali ke Nola untuk meninjau atau mencoba lagi.","Kembali ke Nola"],
    "en":ok?["ChatGPT sign-in complete","Returning to Nola automatically. If Nola does not open, click below.","Return to Nola"]:["ChatGPT sign-in incomplete","Return to Nola to review or try again.","Return to Nola"]
  }};
  var lang=(navigator.language||"en").toLowerCase();
  var base=lang.split("-")[0];
  var key=lang.indexOf("zh")===0?(/hant|tw|hk|mo/.test(lang)?"zh-Hant":"zh-Hans"):(base==="pt"?"pt-BR":(base==="in"?"id":(copy[base]?base:"en")));
  var c=copy[key]||copy.en;
  document.documentElement.lang=key;
  document.documentElement.dir=key==="ar"?"rtl":"ltr";
  document.getElementById("t").textContent=c[0];
  document.getElementById("d").textContent=c[1];
  var btn=document.getElementById("b");
  btn.textContent=c[2];
  btn.addEventListener("click",function(ev){{
    try{{if(window.opener&&!window.opener.closed){{window.opener.focus();window.close();ev.preventDefault();return;}}}}catch(_){{}}
    if(!ret&&!deep){{window.close();}}
  }});
  try{{if(window.opener&&!window.opener.closed){{window.opener.postMessage({{type:"nola:chatgpt-oauth-complete",ok:ok}},"*");window.opener.focus();}}}}catch(_){{}}
  if(deep&&!ret){{
    try{{var f=document.createElement("iframe");f.style.display="none";f.src=deep;document.body.appendChild(f);}}catch(_){{}}
  }}
  setTimeout(function(){{
    try{{window.close();}}catch(_){{}}
    if(ret){{setTimeout(function(){{if(!document.hidden){{window.location.replace(ret);}}}},220);}}
  }},120);
}})();
</script></body></html>"#,
        badge_color = badge_color,
        badge_icon = badge_icon,
        action = html_escape_text(action_href),
        nonce = nonce,
        ok_lit = ok_lit,
        ret_json = ret_json,
        deep_json = deep_json,
    );
    (nonce, html)
}

fn callback_html_page(
    request: tiny_http::Request,
    status: u16,
    ok: bool,
    return_url: Option<&str>,
    deep_link: Option<&str>,
) {
    use std::io::Write;
    let head = request.method() == &Method::Head;
    let (nonce, html) = render_oauth_callback_html(ok, return_url, deep_link);
    let mut writer = request.into_writer();
    let _ = write!(
        writer,
        "HTTP/1.1 {status} {}\r\n\
        Connection: close\r\n\
        Content-Type: text/html; charset=utf-8\r\n\
        Content-Length: {}\r\n\
        Cache-Control: no-store\r\n\
        Referrer-Policy: no-referrer\r\n\
        Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'nonce-{nonce}'; frame-src nola-account:\r\n\r\n{}",
        StatusCode(status).default_reason_phrase(),
        html.len(),
        if head { "" } else { html.as_str() }
    );
    let _ = writer.flush();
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
    return_url: Option<String>,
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
            callback_html_page(request, 404, false, flow.return_url.as_deref(), None);
            continue;
        };
        if request.method() != &Method::Get || params.get("state") != Some(&flow.state) {
            callback_html_page(request, 400, false, flow.return_url.as_deref(), None);
            continue;
        }
        let result = exchange(&store, &path, &flow, &params);
        let ok = result.is_ok();
        finish(&path, &flow.id, result);
        let deep_link = flow.return_url.is_none().then_some("nola-account://chatgpt-complete");
        callback_html_page(request, 200, ok, flow.return_url.as_deref(), deep_link);
        drop(server);
        return;
    }
    finish(&path, &flow.id, Err("authorization_expired"));
}
fn callback_server() -> Result<Server> {
    // The OAuth client has two registered loopback redirects. An ephemeral
    // port can bind successfully but is not a valid redirect for this client.
    let bind = || Server::http("127.0.0.1:1455").or_else(|_| Server::http("127.0.0.1:1457"));
    match bind() {
        Ok(server) => Ok(server),
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::AddrInUse) => {
            // A cancelled listener can still be inside its 200 ms receive.
            std::thread::sleep(Duration::from_millis(250));
            bind().map_err(|_| "callback_unavailable")
        }
        Err(_) => Err("callback_unavailable"),
    }
}

fn start(store: &Store, body: &Value) -> Result<Value> {
    let _session = SESSION.lock().map_err(|_| "session_unavailable")?;
    let _account = account_lock(store)?;
    // SESSION serializes sign-in actions. Release ATTEMPT while binding so a
    // cancelled listener can observe cancellation and release its port.
    if ATTEMPT.lock().map_err(|_| "session_unavailable")?.as_ref().is_some_and(|v| v.pending) {
        return Err("authorization_already_pending");
    }
    let account = read_if_present(store)?;
    let srv = callback_server()?;
    let port = srv.server_addr().to_ip().ok_or("callback_unavailable")?.port();
    let return_url = sanitize_loopback_return_url(
        body.get("returnUrl").or_else(|| body.get("return_url")).and_then(Value::as_str),
    );
    let flow = Flow { id: random()?, state: random()?, nonce: random()?, verifier: random()?,
        redirect: format!("http://localhost:{port}/auth/callback"),
        client: OAUTH_CLIENT_ID.to_owned(),
        subject: account.subject,
        return_url,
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
    let mut attempt = ATTEMPT.lock().map_err(|_| "session_unavailable")?;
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
                account.models = models(&account.subject, &account.access)?;
                save(&vault, &account)?;
            } else if read_siwc_fallback(store).is_none() {
                return Err("chatgpt_plan_reauthorization_required");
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
    endpoint: &'static str,
    protocol: ModelProtocol,
}

fn plan_catalog(store: &Store) -> Option<PlanCatalog> {
    let account = read_if_present(store).ok()?;
    if account.plan_enabled() {
        let (endpoint, protocol) = account.target();
        return Some(PlanCatalog { source: account.source(), models: account.models, endpoint, protocol });
    }
    let siwc = read_siwc_fallback(store)?;
    Some(PlanCatalog {
        source: siwc.source, models: siwc.models,
        endpoint: SIWC_ENDPOINT, protocol: ModelProtocol::SiwcResponses,
    })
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
        "wire_protocol": catalog.protocol,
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
            catalog.endpoint,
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
            "enabled": true,
            "selected": is_selected,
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
                "wireProtocol": catalog.protocol,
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
    let data_tier = nola_store::data_tier::connection_tier(store, source).map_err(|_| "storage_error")?;
    let _guard = SESSION.lock().map_err(|_| "session_unavailable")?;
    if plan_vault_path(store).is_file() {
        let _account = account_lock(store)?;
        let vault = vault(store)?;
        let mut account = read(&vault)?;
        if account.plan_enabled() && account.source() == source {
            let model = account.models.iter().find(|m| profile_id(source,&m.slug) == selection || m.slug == selection)
                .map(|m| m.slug.clone()).ok_or("chatgpt_model_unavailable")?;
            refresh(&vault, &mut account)?;
            let (endpoint_url, protocol) = account.target();
            let context_window = crate::model_catalog::resolve_model_context_window(
                None,
                endpoint_url,
                &model,
                false,
            );
            let cache_key = profile_id(source, &model);
            let capabilities = plan_capabilities();
            return Ok(ModelRouteConfig {
                connection_id:source.to_owned(), endpoint:endpoint_url.into(), protocol,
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
                SIWC_ENDPOINT,
                &model,
                false,
            );
            let cache_key = profile_id(source, &model);
            let capabilities = plan_capabilities();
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
                data_tier, generation: Default::default(),
            };
            crate::config::ensure_fresh_route_credentials(store, &mut route);
            return Ok(route);
        }
    }
    Err("chatgpt_plan_reauthorization_required")
}

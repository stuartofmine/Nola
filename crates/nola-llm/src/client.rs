// SPDX-License-Identifier: AGPL-3.0-only
//! Blocking HTTP client with retries, multi-endpoint fallback routing,
//! interruptible cancellation, 1-shot transactional `REPETITIVE_REASONING`
//! resample, streaming SSE, and optional audit request logging.

use std::collections::VecDeque;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use zeroize::Zeroize;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use nola_types::{
    ChatTokenLimit, GenerationParams, ModelProtocol, ModelRouteConfig, ModelStreamDelta,
    NormalizedModelResponse, StructuredModelRequest,
};
use reqwest::blocking::Client;
use serde_json::Value;
use url::Url;

use crate::adapter::{adapter_for, LlmError};
use crate::privacy::PrivacyRedactor;
use crate::transport::{self, ResponseReader, WaitError};

static AUDIT_SEQ: AtomicU64 = AtomicU64::new(1);

const CANCEL_POLL_INTERVAL: Duration = Duration::from_millis(50);

/// Returns true when the target URL's host is a loopback address (`localhost`, `127.0.0.1`, `::1`, etc.).
pub fn is_loopback_url(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return true;
    }
    let clean = lower.trim_start_matches('[').trim_end_matches(']');
    clean
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// OpenCode Go (`/zen/go/v1`, `opencode.ai`) enforces a stable `x-opencode-session` header
/// (and a non-empty `User-Agent`) on every request for backend routing & prompt caching;
/// omitting it triggers `400 MissingSessionID`.
fn inject_opencode_routing_headers(
    raw_url: &str,
    route: &ModelRouteConfig,
    headers: &mut std::collections::BTreeMap<String, String>,
) {
    let is_opencode = Url::parse(raw_url)
        .ok()
        .is_some_and(|u| {
            let host = u.host_str().unwrap_or("").trim_end_matches('.').to_ascii_lowercase();
            let path = u.path().to_ascii_lowercase();
            host == "opencode.ai" || host.ends_with(".opencode.ai") || path.contains("/zen/go")
        })
        || route.connection_id.to_ascii_lowercase().contains("opencode");
    if !is_opencode {
        return;
    }
    let has_session = headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case("x-opencode-session"));
    if !has_session {
        let session_id = route
            .prompt_cache_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw| {
                let clean: String = raw
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .take(64)
                    .collect();
                if clean.is_empty() {
                    default_opencode_session_id().to_string()
                } else if clean.starts_with("ses_") {
                    clean
                } else {
                    format!("ses_{clean}")
                }
            })
            .unwrap_or_else(|| default_opencode_session_id().to_string());
        headers.insert("x-opencode-session".to_string(), session_id);
    }
    let has_ua = headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case("user-agent"));
    if !has_ua {
        headers.insert("User-Agent".to_string(), "Nola/2.0".to_string());
    }
}

fn default_opencode_session_id() -> &'static str {
    static DEFAULT_SID: OnceLock<String> = OnceLock::new();
    DEFAULT_SID.get_or_init(|| format!("ses_{}", nola_types::new_id().replace('-', "")))
}

/// Notification emitted immediately before a retry sleep (e.g. HTTP 429 / 5xx backoff)
/// or fallback route switch so CLI/TUI/Web surfaces never sit silent during waits.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RetryNotice {
    pub status: Option<u16>,
    /// 0 when it is not known, as with some agents.
    pub delay_ms: u64,
    pub attempt: usize,
    /// 0 when it is not known as well.
    pub max_retries: usize,
    pub model: String,
    pub fallback_from: Option<String>,
}

impl RetryNotice {
    /// What every host sends to its clients. They show the message until the reply goes on.
    pub fn to_event(&self, locale: &str) -> serde_json::Value {
        serde_json::json!({
            "type": "status_notice", "message": self.display_message(locale), "status": self.status,
            "delay_ms": self.delay_ms, "attempt": self.attempt, "max_retries": self.max_retries,
        })
    }

    pub fn display_message(&self, locale: &str) -> String {
        let model = &self.model;
        let status = self.status.map(|code| format!(" (HTTP {code})")).unwrap_or_default();
        if let Some(from) = &self.fallback_from {
            let label = match locale {
                "zh-Hans" => "无法使用，正在切换到备用模型",
                "zh-Hant" => "無法使用，正在切換到備用模型",
                "ja" => "を利用できないため、次のモデルに切り替えます",
                "ko" => "사용 불가. 다음 대체 모델로 전환 중",
                "de" => "ist nicht verfügbar. Wechsel zum Ersatzmodell",
                "es" => "no está disponible. Cambiando al modelo alternativo",
                "fr" => "est indisponible. Passage au modèle de secours",
                "ru" => "недоступна. Переход на резервную модель",
                "pt-BR" => "está indisponível. Alternando para o modelo alternativo",
                "ar" => "غير متوفر. جارٍ التبديل إلى النموذج البديل",
                "it" => "non è disponibile. Passaggio al modello alternativo",
                "hi" => "उपलब्ध नहीं है। बैकअप मॉडल पर स्विच किया जा रहा है",
                "id" => "tidak tersedia. Beralih ke model cadangan",
                _ => "is unavailable. Switching to fallback model",
            };
            return format!("{from}{status} {label} {model}");
        }
        let delay = format!("{} s", (self.delay_ms as f64 / 100.0).round() / 10.0);
        let label = match locale {
            "zh-Hans" if self.delay_ms == 0 => "正在重新连接".into(),
            "zh-Hant" if self.delay_ms == 0 => "正在重新連線".into(),
            "ja" if self.delay_ms == 0 => "再接続しています".into(),
            "ko" if self.delay_ms == 0 => "다시 연결하는 중".into(),
            "de" if self.delay_ms == 0 => "Verbindung wird wiederhergestellt".into(),
            "es" if self.delay_ms == 0 => "Reconectando".into(),
            "fr" if self.delay_ms == 0 => "Reconnexion".into(),
            "ru" if self.delay_ms == 0 => "Повторное подключение".into(),
            "pt-BR" if self.delay_ms == 0 => "Reconectando".into(),
            "ar" if self.delay_ms == 0 => "جارٍ إعادة الاتصال".into(),
            "it" if self.delay_ms == 0 => "Riconnessione in corso".into(),
            "hi" if self.delay_ms == 0 => "पुनः कनेक्ट हो रहा है".into(),
            "id" if self.delay_ms == 0 => "Menyambungkan ulang".into(),
            _ if self.delay_ms == 0 => "Reconnecting".into(),
            "zh-Hans" => format!("{delay} 后重试"),
            "zh-Hant" => format!("{delay} 後重試"),
            "ja" => format!("{delay} 後に再試行"),
            "ko" => format!("{delay} 후 재시도"),
            "de" => format!("Neuer Versuch in {delay}"),
            "es" => format!("Nuevo intento en {delay}"),
            "fr" => format!("Nouvel essai dans {delay}"),
            "ru" => format!("Повтор через {delay}"),
            "pt-BR" => format!("Nova tentativa em {delay}"),
            "ar" => format!("إعادة المحاولة خلال {delay}"),
            "it" => format!("Nuovo tentativo tra {delay}"),
            "hi" => format!("{delay} में पुनः प्रयास"),
            "id" => format!("Mencoba lagi dalam {delay}"),
            _ => format!("Retrying in {delay}"),
        };
        // What matters comes first: a narrow header may cut the rest.
        let of = if self.max_retries == 0 { String::new() } else { format!("/{}", self.max_retries) };
        format!("{label} ({}{of}) · {model}{status}", self.attempt)
    }
}

/// Per-call execution parameters for `LlmClient::complete_with_call_params`.
#[derive(Clone, Default)]
pub struct CallParams {
    pub generation: GenerationParams,
    /// Recheck mutable access and refresh candidate route trust tier before each physical attempt, including fallback routes.
    pub before_send: Option<Arc<dyn Fn(&mut ModelRouteConfig, &mut StructuredModelRequest) -> Result<(), LlmError> + Send + Sync>>,
    /// Ordered fallback routes tried when the primary route fails with a
    /// retryable/exhausted status (408/429/5xx/529) or transport/timeout error.
    /// Never used when primary protocol is `ModelProtocol::SiwcResponses`.
    pub fallbacks: Vec<ModelRouteConfig>,
    /// Cancellation checked during connection setup, HTTP reads and retry waits.
    pub cancel: Option<Arc<AtomicBool>>,
    /// A new attempt replaces everything this call sent so far. Without it, an
    /// answer that broke off after its first words is not asked for again.
    pub on_stream_reset: Option<Arc<dyn Fn() + Send + Sync>>,
    /// Optional hook invoked immediately before a retry backoff sleep or fallback switch.
    pub on_retry: Option<Arc<dyn Fn(RetryNotice) + Send + Sync>>,
}

impl fmt::Debug for CallParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallParams")
            .field("generation", &self.generation)
            .field("fallbacks", &self.fallbacks)
            .field(
                "cancel",
                &self.cancel.as_ref().map(|c| c.load(Ordering::Relaxed)),
            )
            .field("has_on_stream_reset", &self.on_stream_reset.is_some())
            .field("has_on_retry", &self.on_retry.is_some())
            .finish()
    }
}

impl CallParams {
    pub fn with_generation(mut self, generation: GenerationParams) -> Self {
        self.generation = generation;
        self
    }

    pub fn with_fallbacks(mut self, fallbacks: Vec<ModelRouteConfig>) -> Self {
        self.fallbacks = fallbacks;
        self
    }

    pub fn with_cancel(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    pub fn with_retry_notice<F>(mut self, on_retry: F) -> Self
    where
        F: Fn(RetryNotice) + Send + Sync + 'static,
    {
        self.on_retry = Some(Arc::new(on_retry));
        self
    }
}

fn check_cancelled(cancel: Option<&Arc<AtomicBool>>) -> Result<(), LlmError> {
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return Err(LlmError::Cancelled);
    }
    Ok(())
}

fn sleep_interruptible(duration: Duration, cancel: Option<&Arc<AtomicBool>>) -> Result<(), LlmError> {
    check_cancelled(cancel)?;
    if duration.is_zero() {
        return Ok(());
    }
    let deadline = Instant::now() + duration;
    loop {
        check_cancelled(cancel)?;
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        let step = (deadline - now).min(CANCEL_POLL_INTERVAL);
        std::thread::sleep(step);
    }
}

/// The longest wait a provider can ask for before the next attempt.
const MAX_REQUESTED_DELAY_MS: u64 = 60_000;

fn retry_backoff_ms(attempt: usize) -> u64 {
    250u64.saturating_mul(1u64 << attempt.min(4))
}

fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// The stream ended early or carried an event that cannot be read.
fn is_broken_stream(err: &LlmError) -> bool {
    matches!(err, LlmError::Json(_))
        || matches!(err, LlmError::Wire(msg) if msg.contains("SSE stream ended prematurely") || msg.contains("SSE stream ended empty"))
}

/// What the reader has of this answer, across retries and fallback routes. An attempt
/// that takes over stays hidden until it has as much to show, so a retry that also
/// breaks off or is stopped never costs the reader what is already there.
struct Output<'a> {
    params: &'a CallParams,
    emit: &'a mut dyn FnMut(ModelStreamDelta),
    /// Bytes of text, reasoning, and tool-call args that this attempt brought.
    text: usize,
    reasoning: usize,
    tool_bytes: usize,
    hosted_tool: bool,
    /// Whether the reader has anything that a new attempt would have to replace.
    shown: bool,
    hidden: Option<Hidden>,
}

struct Hidden {
    until_text: usize,
    until_reasoning: usize,
    until_tool_bytes: usize,
    deltas: Vec<ModelStreamDelta>,
}

impl<'a> Output<'a> {
    fn new(params: &'a CallParams, emit: &'a mut dyn FnMut(ModelStreamDelta)) -> Self {
        Self { params, emit, text: 0, reasoning: 0, tool_bytes: 0, hosted_tool: false, shown: false, hidden: None }
    }

    fn push(&mut self, delta: ModelStreamDelta) {
        let is_reasoning = matches!(delta, ModelStreamDelta::Reasoning(_));
        let is_tool_delta = matches!(delta, ModelStreamDelta::ToolCallStart { .. } | ModelStreamDelta::ToolCallArgsDelta { .. });
        match &delta {
            ModelStreamDelta::Text(t) | ModelStreamDelta::Reasoning(t) if t.is_empty() => return,
            ModelStreamDelta::Text(t) => self.text += t.len(),
            ModelStreamDelta::Reasoning(r) => self.reasoning += r.len(),
            ModelStreamDelta::HostedToolStarted { .. } => self.hosted_tool = true,
            ModelStreamDelta::ToolCallStart { name, .. } => self.tool_bytes += name.len().max(1),
            ModelStreamDelta::ToolCallArgsDelta { delta, .. } => self.tool_bytes += delta.len(),
        }
        let Some(hidden) = &mut self.hidden else {
            self.shown = true;
            return (self.emit)(delta);
        };
        match (hidden.deltas.last_mut(), delta) {
            (Some(ModelStreamDelta::Text(all)), ModelStreamDelta::Text(more))
            | (Some(ModelStreamDelta::Reasoning(all)), ModelStreamDelta::Reasoning(more)) => all.push_str(&more),
            (_, delta) => hidden.deltas.push(delta),
        }
        // Never reveal prematurely on tool-call deltas (wait for full turn or matched progress),
        // and never wipe substantial visible reasoning with a single byte of text.
        let enough_total = self.text + self.reasoning >= hidden.until_text + hidden.until_reasoning;
        let ready = if is_tool_delta {
            false
        } else if is_reasoning {
            self.text >= hidden.until_text && self.reasoning >= hidden.until_reasoning
        } else {
            self.text >= hidden.until_text && (hidden.until_text > 0 || enough_total)
        };
        if ready && self.tool_bytes >= hidden.until_tool_bytes {
            self.reveal();
        }
    }

    /// The attempt that took over replaces what the reader has.
    fn reveal(&mut self) {
        let Some(hidden) = self.hidden.take() else { return };
        if let Some(reset) = &self.params.on_stream_reset { reset(); }
        for delta in hidden.deltas { (self.emit)(delta); }
    }

    /// A tool that ran at the provider would run again, and a caller that cannot
    /// take text back must not get a second answer behind the first.
    fn can_restart(&self) -> bool {
        !self.hosted_tool && (!self.shown || self.params.on_stream_reset.is_some())
    }

    /// `keep`: leave what is shown until the next attempt has as much. Otherwise its
    /// first sign of life replaces it.
    fn restart(&mut self, keep: bool) {
        let (until_text, until_reasoning, until_tool_bytes) = match self.hidden.take() {
            _ if !keep => (0, 0, 0),
            Some(hidden) => (hidden.until_text, hidden.until_reasoning, hidden.until_tool_bytes),
            None => (self.text, self.reasoning, self.tool_bytes),
        };
        self.hidden = self.shown.then(|| Hidden { until_text, until_reasoning, until_tool_bytes, deltas: Vec::new() });
        (self.text, self.reasoning, self.tool_bytes) = (0, 0, 0);
    }
}

/// A spent quota does not come back within a turn.
fn is_quota_exhausted(status: u16, body: &str) -> bool {
    status == 429 && ["insufficient_quota", "billing_hard_limit_reached"].iter().any(|code| body.contains(code))
}

/// Parse an RFC 9110 IMF-fixdate (`Wed, 21 Oct 2015 07:28:00 GMT`) into Unix epoch milliseconds.
fn parse_imf_fixdate_ms(raw: &str) -> Option<u64> {
    let body = raw.trim().split_once(',')?.1.trim();
    let mut parts = body.split_whitespace();
    let day: u64 = parts.next()?.parse().ok()?;
    let month: u64 = match parts.next()? {
        "Jan" => 1, "Feb" => 2, "Mar" => 3, "Apr" => 4, "May" => 5, "Jun" => 6,
        "Jul" => 7, "Aug" => 8, "Sep" => 9, "Oct" => 10, "Nov" => 11, "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts.next()?.parse().ok()?;
    let mut hms = parts.next()?.split(':');
    let hour: u64 = hms.next()?.parse().ok()?;
    let min: u64 = hms.next()?.parse().ok()?;
    let sec: u64 = hms.next()?.parse().ok()?;
    if parts.next()? != "GMT" || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 || year < 1970 {
        return None;
    }
    // Howard Hinnant civil-from-days inverse (days since 1970-01-01).
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    if days < 0 { return None; }
    let total_secs = (days as u64).checked_mul(86_400)?.checked_add(hour * 3600 + min * 60 + sec.min(59))?;
    total_secs.checked_mul(1000)
}

/// How long the provider asks to wait, from its headers or the text of a rate limit.
fn requested_delay_ms(headers: &reqwest::header::HeaderMap, body: &str) -> Option<u64> {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.trim().parse::<f64>().ok();
    let http_date = || {
        let raw = headers.get("retry-after")?.to_str().ok()?;
        let target_ms = parse_imf_fixdate_ms(raw)?;
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as u64;
        Some(target_ms.saturating_sub(now_ms) as f64)
    };
    let spoken = || {
        let lower = body.to_ascii_lowercase();
        let rest = lower.split_once("try again in ")?.1;
        let digits = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        let value: f64 = rest[..digits].trim_end_matches('.').parse().ok()?;
        let unit = rest[digits..].trim_start();
        if unit.starts_with("ms") || unit.starts_with("milli") { Some(value) } else if unit.starts_with('s') { Some(value * 1000.0) } else { None }
    };
    number("retry-after-ms")
        .or_else(|| number("retry-after").map(|s| s * 1000.0))
        .or_else(http_date)
        .or_else(spoken)
        .filter(|ms| ms.is_finite() && *ms >= 0.0)
        .map(|ms| (ms as u64).min(MAX_REQUESTED_DELAY_MS))
}

fn should_try_fallback(err: &LlmError) -> bool {
    match err {
        LlmError::Status { status, .. } => is_retryable_status(*status),
        LlmError::Http(_) | LlmError::Io(_) => true,
        err if is_broken_stream(err) => true,
        LlmError::Cancelled
        | LlmError::RepetitiveReasoning
        | LlmError::Media(_)
        | LlmError::Wire(_)
        | LlmError::Agent(_)
        | LlmError::Json(_) => false,
    }
}

// Only auto-selected Chat routes can negotiate a field. A gateway can serve
// different contracts on different paths, including under one connection id.
#[derive(Clone, PartialEq, Eq)]
struct ChatLimitRoute {
    connection: String,
    model: String,
    scope: Option<u64>,
    endpoint: u64,
    data_tier: Option<nola_types::DataTrustTier>,
}

impl ChatLimitRoute {
    fn automatic(client: &LlmClient, route: &ModelRouteConfig, generation: &GenerationParams) -> Option<Self> {
        if route.protocol != ModelProtocol::OpenAiChat
            || generation.chat_output_token_field.is_some()
            || route.capabilities.chat_output_token_field.is_some()
        {
            return None;
        }
        Some(Self {
            connection: route.connection_id.clone(),
            model: route.model.clone(),
            scope: client.chat_limit_scope,
            // Use a client-local hash over the actual account and gateway
            // configuration. Retain neither credentials nor custom headers.
            endpoint: client.chat_limit_keys.hash_one((&route.endpoint, &route.api_key, &route.headers)),
            data_tier: route.data_tier,
        })
    }
}

/// Only successful switches to max_completion_tokens are remembered. Shared
/// by clones of one client, never persisted or refreshed just by a cache hit.
#[derive(Default)]
struct ChatLimits(Mutex<VecDeque<(ChatLimitRoute, Instant)>>);

impl ChatLimits {
    fn confirmed(&self, key: &ChatLimitRoute) -> bool {
        const TTL: Duration = Duration::from_secs(30 * 60);
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        while entries.front().is_some_and(|(_, at)| at.elapsed() >= TTL) {
            entries.pop_front();
        }
        entries.iter().any(|(route, _)| route == key)
    }

    fn update(&self, key: ChatLimitRoute, confirmed: bool) {
        const CAPACITY: usize = 64;
        let mut entries = self.0.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|(route, _)| route != &key);
        if confirmed {
            if entries.len() >= CAPACITY {
                entries.pop_front();
            }
            entries.push_back((key, Instant::now()));
        }
    }
}

/// Concrete HTTP transport client for executing `StructuredModelRequest`s.
#[derive(Clone)]
pub struct LlmClient {
    http: Arc<OnceLock<Client>>,
    http_loopback: Arc<OnceLock<Client>>,
    transport: reqwest::Client,
    transport_loopback: reqwest::Client,
    chat_limits: Arc<ChatLimits>,
    chat_limit_keys: RandomState,
    chat_limit_scope: Option<u64>,
    connect_timeout: Duration,
    request_timeout: Duration,
    max_retries: usize,
    max_timeout_retries: usize,
    pub(crate) privacy_redaction: bool,
    audit_dir: Option<PathBuf>,
    default_fallbacks: Vec<ModelRouteConfig>,
}

const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 20;
const LONG_TIMEOUT_NO_RETRY_THRESHOLD: Duration = Duration::from_secs(30);

fn is_io_timeout(err: &std::io::Error) -> bool {
    if err.kind() == std::io::ErrorKind::TimedOut {
        return true;
    }
    if let Some(wait_err) = err.get_ref().and_then(|e| e.downcast_ref::<WaitError>()) {
        return matches!(wait_err, WaitError::Timeout)
            || matches!(wait_err, WaitError::Http(e) if e.is_timeout());
    }
    false
}

fn is_io_cancelled(err: &std::io::Error) -> bool {
    err.get_ref()
        .and_then(|e| e.downcast_ref::<WaitError>())
        .is_some_and(|w| matches!(w, WaitError::Cancelled))
}

enum RouteAccess<'a> {
    Shared(&'a ModelRouteConfig),
    Once(&'a mut ModelRouteConfig),
}

impl RouteAccess<'_> {
    fn get(&self) -> &ModelRouteConfig {
        match self {
            Self::Shared(route) => route,
            Self::Once(route) => route,
        }
    }

    fn wipe_once(&mut self) {
        if let Self::Once(route) = self {
            route.api_key.zeroize();
        }
    }
}

// HTTP header clones share this allocation. Wipe it when the transport releases its last copy.
struct SensitiveHeader(Vec<u8>);

impl AsRef<[u8]> for SensitiveHeader {
    fn as_ref(&self) -> &[u8] { &self.0 }
}

impl Drop for SensitiveHeader {
    fn drop(&mut self) { self.0.zeroize(); }
}

impl LlmClient {
    pub fn new(timeout_secs: u64) -> Result<Self, LlmError> {
        let request_timeout = Duration::from_secs(timeout_secs.max(10));
        let connect_timeout = Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS).min(request_timeout);
        Self::new_with_timeouts(connect_timeout, request_timeout)
    }

    /// The request timeout bounds response headers and non-streaming requests. For
    /// streaming bodies it limits idle time between chunks, including heartbeats.
    pub fn new_with_timeouts(
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Result<Self, LlmError> {
        Self::build(connect_timeout, request_timeout, None)
    }

    /// Pin a validated endpoint for a single model probe, including loopback.
    pub fn new_pinned(timeout_secs: u64, host: &str, addrs: &[std::net::SocketAddr]) -> Result<Self, LlmError> {
        let timeout = Duration::from_secs(timeout_secs.max(10));
        Self::build(Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS), timeout, Some((host, addrs)))
    }

    fn build(connect_timeout: Duration, request_timeout: Duration, pin: Option<(&str, &[std::net::SocketAddr])>) -> Result<Self, LlmError> {
        let request_timeout = request_timeout.max(Duration::from_millis(100));
        let connect_timeout = connect_timeout
            .max(Duration::from_millis(50))
            .min(request_timeout);
        // A redirect may replay the inference body to an endpoint outside its authorized route.
        // All model retries and route changes must pass through the per-attempt disclosure guard.
        let builder = || {
            let client = reqwest::Client::builder()
                .connect_timeout(connect_timeout)
                .redirect(reqwest::redirect::Policy::none());
            match pin {
                Some((host, addrs)) => client.resolve_to_addrs(host, addrs),
                None => client,
            }
        };
        let transport = builder()
            .build()
            .map_err(|e| LlmError::Http(e.to_string()))?;
        let transport_loopback = builder()
            .no_proxy()
            .build()
            .map_err(|e| LlmError::Http(e.to_string()))?;
        let audit_dir = std::env::var("NOLA_EVAL_REQUEST_AUDIT_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);
        Ok(Self {
            http: Arc::new(OnceLock::new()),
            http_loopback: Arc::new(OnceLock::new()),
            transport,
            transport_loopback,
            chat_limits: Arc::default(),
            chat_limit_keys: RandomState::new(),
            chat_limit_scope: None,
            connect_timeout,
            request_timeout,
            max_retries: 5,
            max_timeout_retries: 1,
            privacy_redaction: true,
            audit_dir,
            default_fallbacks: Vec::new(),
        })
    }

    pub fn connect_timeout(&self) -> Duration {
        self.connect_timeout
    }

    pub fn request_timeout(&self) -> Duration {
        self.request_timeout
    }

    /// Partition learned Chat fields by the owning application store. This
    /// scopes just this clone, leaving the shared client template untouched.
    pub fn with_chat_limit_scope(mut self, scope: u64) -> Self {
        self.chat_limit_scope = Some(scope);
        self
    }

    /// Select the proxy-bypassing client for loopback URLs (`127.0.0.1`, `localhost`, `::1`),
    /// and the standard system-proxy client for remote URLs.
    pub fn client_for_url(&self, url: &str) -> &Client {
        let loopback = is_loopback_url(url);
        let slot = if loopback { &self.http_loopback } else { &self.http };
        slot.get_or_init(|| {
            let mut b = Client::builder()
                .connect_timeout(self.connect_timeout)
                .timeout(self.request_timeout)
                .redirect(reqwest::redirect::Policy::none());
            if loopback {
                b = b.no_proxy();
            }
            b.build().expect("failed to build blocking HTTP client")
        })
    }

    pub fn with_max_retries(mut self, max_retries: usize) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub fn with_max_timeout_retries(mut self, max_timeout_retries: usize) -> Self {
        self.max_timeout_retries = max_timeout_retries;
        self
    }

    pub fn with_fallbacks(mut self, fallbacks: Vec<ModelRouteConfig>) -> Self {
        self.default_fallbacks = fallbacks;
        self
    }

    /// Execute a model request (streaming SSE when `stream == true`) with automatic retry
    /// on transient HTTP 429 / 5xx status codes.
    pub fn complete(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.complete_with_params(route, req, &GenerationParams::default(), stream, on_delta)
    }

    /// Execute a model request with optional advanced `GenerationParams` (`seed`, `stop`, `top_k`, etc.).
    pub fn complete_with_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &GenerationParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let call_params = CallParams {
            generation: params.clone(),
            ..Default::default()
        };
        self.complete_with_call_params(route, req, &call_params, stream, on_delta)
    }

    /// Execute a model request with cooperative cancellation support.
    pub fn complete_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &GenerationParams,
        cancel: Option<Arc<AtomicBool>>,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let call_params = CallParams {
            generation: params.clone(),
            cancel,
            ..Default::default()
        };
        self.complete_with_call_params(route, req, &call_params, stream, on_delta)
    }

    /// Execute a model request with full `CallParams`: generation params, ordered
    /// multi-endpoint fallbacks (skipped for `SiwcResponses`), cooperative cancellation,
    /// and 1-shot transactional `REPETITIVE_REASONING` resampling.
    pub fn complete_with_call_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        call_params: &CallParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let cancel = call_params.cancel.as_ref();
        check_cancelled(cancel)?;

        let mut routes: Vec<&ModelRouteConfig> = vec![route];
        // Preserve SIWC / Antigravity ACP no-fallback invariant.
        if !matches!(route.protocol, ModelProtocol::SiwcResponses | ModelProtocol::AntigravityAcp) {
            let fallbacks = if !call_params.fallbacks.is_empty() {
                &call_params.fallbacks
            } else {
                &self.default_fallbacks
            };
            for fb in fallbacks {
                let duplicate = routes.iter().any(|existing| {
                    existing.protocol == fb.protocol
                        && existing.endpoint == fb.endpoint
                        && existing.model == fb.model
                });
                if !duplicate {
                    routes.push(fb);
                }
            }
        }

        let mut last_err: Option<LlmError> = None;
        let mut output = Output::new(call_params, on_delta);
        for (route_idx, candidate) in routes.iter().enumerate() {
            check_cancelled(cancel)?;
            match self.complete_single_route(
                RouteAccess::Shared(candidate),
                req,
                call_params,
                stream,
                &mut output,
            ) {
                Ok(resp) => {
                    output.reveal();
                    return Ok(resp);
                }
                Err(err) => {
                    let has_more_routes = route_idx + 1 < routes.len();
                    if has_more_routes && output.can_restart() && should_try_fallback(&err) {
                        output.restart(true);
                        if let Some(retry_cb) = &call_params.on_retry {
                            let next_route = routes[route_idx + 1];
                            let status = match &err {
                                LlmError::Status { status, .. } => Some(*status),
                                _ => None,
                            };
                            retry_cb(RetryNotice {
                                status,
                                delay_ms: 0,
                                attempt: route_idx + 1,
                                max_retries: routes.len().saturating_sub(1),
                                model: next_route.model.clone(),
                                fallback_from: Some(candidate.model.clone()),
                            });
                        }
                        last_err = Some(err);
                        continue;
                    }
                    return Err(err);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| LlmError::Http("unknown llm request failure".into())))
    }

    /// A single HTTP request without retries or fallback. Wipe the caller's key
    /// as soon as the provider adapter has constructed the authorization headers.
    pub fn complete_once_with_ephemeral_key(
        &self,
        route: &mut ModelRouteConfig,
        req: &StructuredModelRequest,
    ) -> Result<NormalizedModelResponse, LlmError> {
        if self.max_retries != 0 || self.max_timeout_retries != 0 ||
            matches!(route.protocol, ModelProtocol::SiwcResponses | ModelProtocol::AntigravityAcp)
        {
            route.api_key.zeroize();
            return Err(LlmError::Wire("Ephemeral credentials require a single HTTP attempt".into()));
        }
        let params = CallParams::default();
        let result = self.complete_single_route(RouteAccess::Once(route), req, &params, false, &mut Output::new(&params, &mut |_| {}));
        route.api_key.zeroize();
        result
    }

    fn complete_single_route(
        &self,
        mut access: RouteAccess<'_>,
        req: &StructuredModelRequest,
        call_params: &CallParams,
        stream: bool,
        output: &mut Output<'_>,
    ) -> Result<NormalizedModelResponse, LlmError> {
        let cancel = call_params.cancel.as_ref();
        check_cancelled(cancel)?;

        let route = access.get();
        let plan = route.connection_id.starts_with("chatgpt-plan:");
        if plan && !matches!(route.protocol, ModelProtocol::OpenAiResponses | ModelProtocol::SiwcResponses) {
            return Err(LlmError::Wire("Invalid ChatGPT plan protocol".into()));
        }
        let stream = stream || plan;
        let adapter = adapter_for(route.protocol);
        let runtime = transport::runtime()?;
        let mut last_err = None;
        let mut did_repetitive_resample = false;
        let mut did_compat_downgrade = false;
        let mut compat_strips: Vec<&'static str> = Vec::new();
        let mut retry_limit: Option<(ChatLimitRoute, ChatTokenLimit)> = None;
        let mut timeout_retries_used = 0usize;
        for attempt in 0..=self.max_retries {
            check_cancelled(cancel)?;
            let mut tracked_delta = |delta: ModelStreamDelta| output.push(delta);
            let mut active_route = access.get().clone();
            let mut checked;
            let req = if let Some(check) = &call_params.before_send {
                checked = req.clone();
                check(&mut active_route, &mut checked)?;
                &checked
            } else {
                req
            };
            let route = &active_route;
            let mut sanitized = if self.privacy_redaction {
                PrivacyRedactor::request_for_route(route, req)
            } else {
                req.clone()
            };
            crate::media_input::project_request_media(&mut sanitized, route);
            if route.protocol == ModelProtocol::AntigravityAcp {
                return crate::antigravity_acp::complete_antigravity_acp(
                    route,
                    &sanitized,
                    cancel,
                    &mut tracked_delta,
                );
            }
            let mut generation = call_params.generation.for_route(route);
            let limit_route = ChatLimitRoute::automatic(self, route, &generation);
            let retry_field = retry_limit
                .as_ref()
                .filter(|(key, _)| Some(key) == limit_route.as_ref())
                .map(|(_, field)| *field);
            let learned = retry_field.is_none()
                && limit_route.as_ref().is_some_and(|key| self.chat_limits.confirmed(key));
            if learned {
                generation.chat_output_token_field = Some(ChatTokenLimit::MaxCompletionTokens);
            } else if retry_field.is_some() {
                generation.chat_output_token_field = retry_field;
            }
            let mut built = adapter.build_request_with_params(route, &sanitized, &generation, stream)?;
            if let Some(obj) = built.body.as_object_mut() {
                for key in &compat_strips {
                    obj.remove(*key);
                    if *key == "thinkingConfig" {
                        if let Some(gc) = obj.get_mut("generationConfig").and_then(Value::as_object_mut) {
                            gc.remove("thinkingConfig");
                        }
                    } else if *key == "cache_control" {
                        strip_cache_control_recursive(obj);
                    }
                }
            }
            if !route.headers.is_empty() {
                for (k, v) in &route.headers {
                    let key_lc = k.trim().to_ascii_lowercase();
                    if key_lc.is_empty()
                        || key_lc == "content-type"
                        || key_lc == "host"
                        || key_lc == "content-length"
                        || key_lc == "transfer-encoding"
                        || k.contains('\r')
                        || k.contains('\n')
                        || v.contains('\r')
                        || v.contains('\n')
                    {
                        continue;
                    }
                    // Allow explicit user auth headers (`Authorization`, `x-api-key`, `x-goog-api-key`)
                    // to override default adapter auth (e.g. Anthropic Bearer gateways or Vertex proxies).
                    if matches!(key_lc.as_str(), "authorization" | "x-api-key" | "x-goog-api-key") {
                        built.headers.retain(|existing_k, _| {
                            !matches!(
                                existing_k.to_ascii_lowercase().as_str(),
                                "authorization" | "x-api-key" | "x-goog-api-key"
                            )
                        });
                        built.headers.insert(k.trim().to_string(), v.trim().to_string());
                    } else {
                        built
                            .headers
                            .entry(k.trim().to_string())
                            .or_insert_with(|| v.trim().to_string());
                    }
                }
            }
            inject_opencode_routing_headers(&built.url, route, &mut built.headers);
            access.wipe_once();
            // Keep `route` bound to `&active_route` so `before_send` mutations remain intact; wipe only the secret key.
            active_route.api_key.zeroize();
            let route = &active_route;
            self.write_audit_snapshot(&built.url, &built.body);

            let http = if is_loopback_url(&built.url) {
                &self.transport_loopback
            } else {
                &self.transport
            };
            let has_tools = !req.prefix_stable_tools.is_empty();

            let body_bytes = serde_json::to_vec(&built.body)?;
            let mut header_map = reqwest::header::HeaderMap::new();
            header_map.insert(
                reqwest::header::CONTENT_TYPE,
                reqwest::header::HeaderValue::from_static("application/json"),
            );
            for (k, v) in std::mem::take(&mut built.headers) {
                let name = reqwest::header::HeaderName::from_bytes(k.as_bytes())
                    .map_err(|e| LlmError::Http(format!("invalid header name '{k}': {e}")))?;
                let sensitive = matches!(name.as_str(), "authorization" | "x-api-key" | "x-goog-api-key");
                let mut value = if sensitive {
                    let bytes = bytes::Bytes::from_owner(SensitiveHeader(v.into_bytes()));
                    reqwest::header::HeaderValue::from_maybe_shared(bytes)
                } else {
                    reqwest::header::HeaderValue::from_str(&v)
                }
                    .map_err(|e| LlmError::Http(format!("invalid header value for '{k}': {e}")))?;
                value.set_sensitive(sensitive);
                header_map.insert(name, value);
            }

            let attempt_started = Instant::now();
            let expects_stream = stream || route.protocol == ModelProtocol::SiwcResponses;
            let rb = http
                .post(&built.url)
                .headers(header_map)
                .body(body_bytes);
            let rb = if expects_stream {
                rb
            } else {
                rb.timeout(self.request_timeout)
            };
            match transport::wait(runtime, self.request_timeout, cancel, async {
                rb.send().await
            }) {
                Ok(resp) => {
                    check_cancelled(cancel)?;
                    let status = resp.status().as_u16();
                    if (200..300).contains(&status) {
                        // A 2xx alone can still carry an error or a truncated stream.
                        let confirm_limit = |_: &NormalizedModelResponse| {
                            if retry_field == Some(ChatTokenLimit::MaxCompletionTokens) {
                                if let Some(key) = limit_route {
                                    self.chat_limits.update(key, true);
                                }
                            }
                        };
                        let is_sse = resp
                            .headers()
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .map(|ct| ct.to_ascii_lowercase().contains("text/event-stream"))
                            .unwrap_or(expects_stream);
                        if is_sse {
                            let mut reader =
                                ResponseReader::new(runtime, resp, self.request_timeout, cancel);
                            let parsed = adapter.parse_sse_stream_cancellable(
                                route,
                                &mut reader,
                                call_params.cancel.clone(),
                                &mut tracked_delta,
                            );
                            check_cancelled(cancel)?;
                            match parsed.inspect(confirm_limit) {
                                Ok(parsed) => return Ok(parsed),
                                Err(LlmError::RepetitiveReasoning)
                                    if output.text == 0
                                        && output.can_restart()
                                        && call_params.on_stream_reset.is_some()
                                        && has_tools
                                        && attempt == 0
                                        && !did_repetitive_resample
                                        && self.max_retries > 0 =>
                                {
                                    did_repetitive_resample = true;
                                    output.restart(false);
                                    sleep_interruptible(Duration::from_millis(500), cancel)?;
                                    continue;
                                }
                                Err(err)
                                    if output.can_restart()
                                        && attempt < self.max_retries
                                        && match &err {
                                            LlmError::Io(io_err) => {
                                                if is_io_cancelled(io_err) {
                                                    false
                                                } else if is_io_timeout(io_err) {
                                                    timeout_retries_used < self.max_timeout_retries
                                                        && (output.shown
                                                            || attempt_started.elapsed()
                                                                < LONG_TIMEOUT_NO_RETRY_THRESHOLD)
                                                } else {
                                                    true
                                                }
                                            }
                                            LlmError::Status { status, body } => {
                                                is_retryable_status(*status) && !is_quota_exhausted(*status, body)
                                            }
                                            other => is_broken_stream(other),
                                        } =>
                                {
                                    if matches!(&err, LlmError::Io(io_err) if is_io_timeout(io_err))
                                    {
                                        timeout_retries_used += 1;
                                    }
                                    let (status, asked) = match &err {
                                        LlmError::Status { status, body } => (Some(*status), requested_delay_ms(&Default::default(), body)),
                                        _ => (None, None),
                                    };
                                    let delay_ms = asked.unwrap_or_else(|| retry_backoff_ms(attempt));
                                    last_err = Some(err);
                                    output.restart(true);
                                    self.notify_and_sleep_retry(call_params, route, attempt, status, delay_ms)?;
                                    continue;
                                }
                                Err(err) => return Err(err),
                            }
                        }
                        let result =
                            transport::wait(runtime, self.request_timeout, cancel, resp.json());
                        check_cancelled(cancel)?;
                        let body: Value = result.map_err(|e| {
                            LlmError::Http(format!("response json decode failed: {e}"))
                        })?;
                        return adapter.decode_response(route, &body).inspect(confirm_limit);
                    }
                    let headers = resp.headers().clone();
                    let body = transport::wait(runtime, self.request_timeout, cancel, resp.text())
                        .unwrap_or_default();
                    check_cancelled(cancel)?;
                    if !did_compat_downgrade && matches!(status, 400 | 422) {
                        if let Some(key) = limit_route {
                            if learned && rejects_chat_limit(&body, "max_completion_tokens") {
                                // A gateway may change its backend during the TTL.
                                self.chat_limits.update(key.clone(), false);
                                if body.contains("max_tokens") {
                                    retry_limit = Some((key, ChatTokenLimit::MaxTokens));
                                }
                            } else if built.body.get("max_tokens").is_some()
                                && rejects_chat_limit(&body, "max_tokens")
                                && body.contains("max_completion_tokens")
                            {
                                retry_limit = Some((key, ChatTokenLimit::MaxCompletionTokens));
                            }
                        }
                        if attempt < self.max_retries
                            && (retry_limit.is_some() || detect_compat_downgrade(&body, &mut compat_strips))
                        {
                            did_compat_downgrade = true;
                            last_err = Some(LlmError::Status { status, body });
                            continue;
                        }
                    }
                    let retryable = is_retryable_status(status) && !is_quota_exhausted(status, &body);
                    let requested_delay = requested_delay_ms(&headers, &body);
                    last_err = Some(LlmError::Status { status, body });
                    if !retryable || attempt == self.max_retries {
                        break;
                    }
                    let delay_ms = requested_delay.unwrap_or_else(|| retry_backoff_ms(attempt));
                    self.notify_and_sleep_retry(call_params, route, attempt, Some(status), delay_ms)?;
                    continue;
                }
                Err(err) => {
                    check_cancelled(cancel)?;
                    let elapsed = attempt_started.elapsed();
                    let is_timeout = matches!(&err, WaitError::Timeout)
                        || matches!(&err, WaitError::Http(e) if e.is_timeout());
                    let is_connect = matches!(&err, WaitError::Http(e) if e.is_connect());
                    last_err = Some(LlmError::Http(err.to_string()));
                    if attempt == self.max_retries {
                        break;
                    }
                    if is_connect && !is_timeout {
                        // Fast connect error: allowed to retry up to max_retries.
                    } else if is_timeout {
                        // Never blindly repeat long read timeouts 4x in a row; cap retries and
                        // refuse to retry if a single request already stalled past threshold.
                        if elapsed >= LONG_TIMEOUT_NO_RETRY_THRESHOLD
                            || timeout_retries_used >= self.max_timeout_retries
                        {
                            break;
                        }
                        timeout_retries_used += 1;
                    } else {
                        break;
                    }
                }
            }
            let backoff_ms = retry_backoff_ms(attempt);
            self.notify_and_sleep_retry(call_params, route, attempt, None, backoff_ms)?;
        }
        Err(last_err.unwrap_or_else(|| LlmError::Http("unknown llm request failure".into())))
    }

    fn notify_and_sleep_retry(
        &self,
        call_params: &CallParams,
        route: &ModelRouteConfig,
        attempt: usize,
        status: Option<u16>,
        delay_ms: u64,
    ) -> Result<(), LlmError> {
        if let Some(retry_cb) = &call_params.on_retry {
            retry_cb(RetryNotice {
                status,
                delay_ms,
                attempt: attempt + 1,
                max_retries: self.max_retries,
                model: route.model.clone(),
                fallback_from: None,
            });
        }
        sleep_interruptible(Duration::from_millis(delay_ms), call_params.cancel.as_ref())
    }

    fn write_audit_snapshot(&self, url: &str, body: &Value) {
        let Some(dir) = &self.audit_dir else {
            return;
        };
        if std::fs::create_dir_all(dir).is_err() {
            return;
        }
        let seq = AUDIT_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("request-{seq:04}.json"));
        let doc = serde_json::json!({
            "seq": seq,
            "url": url,
            "body": body,
        });
        if let Ok(bytes) = serde_json::to_vec_pretty(&doc) {
            let _ = std::fs::write(path, bytes);
        }
    }
}

fn strip_cache_control_recursive(obj: &mut serde_json::Map<String, Value>) {
    obj.remove("cache_control");
    for v in obj.values_mut() {
        match v {
            Value::Object(m) => strip_cache_control_recursive(m),
            Value::Array(arr) => {
                for item in arr {
                    if let Value::Object(m) = item {
                        strip_cache_control_recursive(m);
                    }
                }
            }
            _ => {}
        }
    }
}

fn mentions_rejection(lower: &str) -> bool {
    lower.contains("unsupported")
        || lower.contains("not supported")
        || lower.contains("not permitted")
        || lower.contains("unknown parameter")
        || lower.contains("unknown field")
        || lower.contains("unknown name")
        || lower.contains("unexpected field")
        || lower.contains("extra inputs")
        || lower.contains("unrecognized")
        || lower.contains("invalid parameter")
        || lower.contains("not allowed")
}

fn rejects_chat_limit(body: &str, field: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    if !lower.contains(field) || !mentions_rejection(&lower) {
        return false;
    }
    let parsed = serde_json::from_str::<Value>(body).ok();
    parsed.as_ref().and_then(|v| v.pointer("/error/param")).and_then(Value::as_str)
        .is_none_or(|param| param == field)
}

fn detect_compat_downgrade(error_body: &str, compat_strips: &mut Vec<&'static str>) -> bool {
    let lower = error_body.to_ascii_lowercase();
    if !mentions_rejection(&lower) {
        return false;
    }
    let mut changed = false;
    for (needle, key) in [
        ("stream_options", "stream_options"),
        ("reasoning_effort", "reasoning_effort"),
        ("enable_thinking", "enable_thinking"),
        ("output_config", "output_config"),
        ("prompt_cache_key", "prompt_cache_key"),
        ("cache_control", "cache_control"),
        ("thinkinglevel", "thinkingConfig"),
        ("thinkingconfig", "thinkingConfig"),
        ("thinking", "thinking"),
    ] {
        if lower.contains(needle) && !compat_strips.contains(&key) {
            compat_strips.push(key);
            changed = true;
        }
    }
    changed
}

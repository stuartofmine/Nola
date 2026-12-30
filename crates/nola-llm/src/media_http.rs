// SPDX-License-Identifier: AGPL-3.0-only
//! What the makers of pictures and videos have in common: long requests that can be given up,
//! jobs that are asked about until they are done, and files that lie at an address.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use nola_types::ModelRouteConfig;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE, LOCATION};
use reqwest::Url;
use serde_json::Value;

use crate::adapter::{extract_provider_error_message, LlmError};
use crate::client::LlmClient;
use crate::privacy::is_local_or_lan_endpoint;

const MAX_API_RESPONSE_BYTES: u64 = 384 * 1024 * 1024;
const MAX_JOB_DURATION: Duration = Duration::from_secs(20 * 60);
const MAX_POLL_INTERVAL: Duration = Duration::from_secs(8);
/// So many answers in a row may be lost before a job is given up.
const MAX_LOST_ANSWERS: usize = 12;

pub(crate) type Cancel = Arc<AtomicBool>;

fn is_cancelled(cancel: Option<&Cancel>) -> bool { cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) }

/// The provider or the way to it had a moment of weakness.
fn may_pass(error: &LlmError) -> bool {
    match error { LlmError::Http(_) => true, LlmError::Status { status, .. } => matches!(status, 408 | 425 | 429 | 500..=599), _ => false }
}

fn wait(cancel: Option<&Cancel>, time: Duration) -> Result<(), LlmError> {
    let end = Instant::now() + time;
    loop {
        if is_cancelled(cancel) { return Err(LlmError::Cancelled); }
        let rest = end.saturating_duration_since(Instant::now());
        if rest.is_zero() { return Ok(()); }
        std::thread::sleep(rest.min(Duration::from_millis(100)));
    }
}

/// Such a request can take minutes. Who stops the turn does not wait for it.
fn unless_cancelled<T: Send + 'static>(cancel: Option<&Cancel>, work: impl FnOnce() -> Result<T, LlmError> + Send + 'static) -> Result<T, LlmError> {
    if cancel.is_none() { return work(); }
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || { let _ = done.send(work()); });
    loop {
        if is_cancelled(cancel) { return Err(LlmError::Cancelled); }
        match result.recv_timeout(Duration::from_millis(100)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err(LlmError::Http("the request broke off".into())),
        }
    }
}

fn read_up_to(response: reqwest::blocking::Response, most: u64) -> Result<Vec<u8>, LlmError> {
    let mut bytes = Vec::new();
    response.take(most + 1).read_to_end(&mut bytes).map_err(|e| LlmError::Http(format!("the answer broke off: {e}")))?;
    if bytes.len() as u64 > most { return Err(LlmError::Wire(format!("the answer exceeds {} MiB", most / 1024 / 1024))); }
    Ok(bytes)
}

fn same_origin(a: &Url, b: &Url) -> bool {
    (a.scheme(), a.host_str(), a.port_or_known_default()) == (b.scheme(), b.host_str(), b.port_or_known_default())
}

impl LlmClient {
    /// Status and text of an answer. Without a body the request is a GET.
    pub(crate) fn media_api(&self, url: &str, headers: HeaderMap, body: Option<Vec<u8>>, cancel: Option<&Cancel>) -> Result<(u16, String), LlmError> {
        let client = self.client_for_url(url);
        let request = match body { Some(body) => client.post(url).body(body), None => client.get(url) }.headers(headers);
        unless_cancelled(cancel, move || {
            let response = request.send().map_err(|e| LlmError::Http(e.without_url().to_string()))?;
            let status = response.status().as_u16();
            Ok((status, String::from_utf8_lossy(&read_up_to(response, MAX_API_RESPONSE_BYTES)?).into_owned()))
        })
    }

    pub(crate) fn media_json(&self, url: &str, headers: &HeaderMap, body: Option<&Value>, cancel: Option<&Cancel>) -> Result<Value, LlmError> {
        let (status, text) = self.media_api(url, headers.clone(), body.map(serde_json::to_vec).transpose()?, cancel)?;
        if !(200..300).contains(&status) { return Err(LlmError::Status { status, body: extract_provider_error_message(&text) }); }
        serde_json::from_str(&text).map_err(|e| LlmError::Wire(format!("the answer is not JSON: {e}")))
    }

    /// Ask about a job until `read` finds its result or its failure. The job is paid for and goes on
    /// without us, so a lost answer is no reason to give it up.
    pub(crate) fn media_job<T>(
        &self, url: &str, headers: &HeaderMap, cancel: Option<&Cancel>, mut read: impl FnMut(&Value) -> Result<Option<T>, LlmError>,
    ) -> Result<T, LlmError> {
        let (start, mut lost, mut pause) = (Instant::now(), 0, Duration::from_secs(1));
        loop {
            match self.media_json(url, headers, None, cancel) {
                Ok(answer) => { lost = 0; if let Some(result) = read(&answer)? { return Ok(result); } }
                Err(error) if may_pass(&error) && lost < MAX_LOST_ANSWERS => lost += 1,
                Err(error) => return Err(error),
            }
            if start.elapsed() > MAX_JOB_DURATION { return Err(LlmError::Wire("the provider did not finish in time".into())); }
            wait(cancel, pause)?;
            pause = (pause + Duration::from_secs(1)).min(MAX_POLL_INTERVAL);
        }
    }

    /// Fetch a finished file, and the type its server gives. The address comes from the provider: it
    /// may not lead into the local network unless the model runs there, and only the provider itself
    /// is shown the key.
    pub(crate) fn download_media(
        &self, route: &ModelRouteConfig, address: &str, auth: Option<(&'static str, String)>, most: u64, cancel: Option<&Cancel>,
    ) -> Result<(Vec<u8>, Option<String>), LlmError> {
        let mut tries = 0;
        loop {
            match self.download_media_once(route, address, auth.as_ref(), most, cancel) {
                Err(error) if may_pass(&error) && tries < 3 => { tries += 1; wait(cancel, Duration::from_secs(tries))?; }
                result => return result,
            }
        }
    }

    fn download_media_once(
        &self, route: &ModelRouteConfig, address: &str, auth: Option<&(&'static str, String)>, most: u64, cancel: Option<&Cancel>,
    ) -> Result<(Vec<u8>, Option<String>), LlmError> {
        const MAX_REDIRECTS: usize = 5;
        let provider = Url::parse(&route.endpoint).ok();
        let mut url = Url::parse(address).map_err(|e| LlmError::Wire(format!("invalid address of the generated file: {e}")))?;
        for _ in 0..=MAX_REDIRECTS {
            if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
                return Err(LlmError::Wire("refusing the address of the generated file".into()));
            }
            let client = if is_local_or_lan_endpoint(&route.endpoint) { self.client_for_url(url.as_str()).clone() } else {
                let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']).to_owned();
                let addresses = nola_types::net::public_addresses(&host, url.port_or_known_default().unwrap_or(443)).map_err(LlmError::Wire)?;
                reqwest::blocking::Client::builder().connect_timeout(Duration::from_secs(20)).timeout(Duration::from_secs(300))
                    .redirect(reqwest::redirect::Policy::none()).resolve_to_addrs(&host, &addresses).build()
                    .map_err(|e| LlmError::Http(e.to_string()))?
            };
            let mut request = client.get(url.clone());
            if let Some((name, value)) = auth.filter(|_| provider.as_ref().is_some_and(|provider| same_origin(provider, &url))) { request = request.header(*name, value); }
            let (status, next, mime, bytes) = unless_cancelled(cancel, move || {
                let response = request.send().map_err(|e| LlmError::Http(e.without_url().to_string()))?;
                let word = |name| response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::to_owned);
                let (status, next, mime) = (response.status(), word(LOCATION), word(CONTENT_TYPE));
                let bytes = if status.is_success() { read_up_to(response, most)? } else { Vec::new() };
                Ok((status, next, mime, bytes))
            })?;
            if status.is_redirection() {
                url = next.and_then(|next| url.join(&next).ok()).ok_or_else(|| LlmError::Wire("the generated file moved to an unknown place".into()))?;
                continue;
            }
            if !status.is_success() { return Err(LlmError::Status { status: status.as_u16(), body: "the generated file could not be fetched".into() }); }
            if bytes.is_empty() { return Err(LlmError::Wire("the generated file is empty".into())); }
            let mime = mime.map(|mime| mime.split(';').next().unwrap_or_default().trim().to_ascii_lowercase()).filter(|mime| !mime.is_empty());
            return Ok((bytes, mime));
        }
        Err(LlmError::Wire("the address of the generated file leads in circles".into()))
    }
}

pub(crate) fn bearer_value(api_key: &str) -> String {
    let key = api_key.trim();
    if key.is_empty() { String::new() } else { format!("Bearer {key}") }
}

pub(crate) fn build_headers(
    route: &ModelRouteConfig,
    auth: Option<(&str, String)>,
    content_type: &str,
) -> Result<HeaderMap, LlmError> {
    let mut map = HeaderMap::new();
    let ct = HeaderValue::from_str(content_type)
        .map_err(|e| LlmError::Http(format!("invalid content-type header: {e}")))?;
    map.insert(CONTENT_TYPE, ct);

    if let Some((k, v)) = auth {
        if !v.is_empty() {
            let name = if k.eq_ignore_ascii_case("authorization") {
                AUTHORIZATION
            } else {
                HeaderName::from_bytes(k.as_bytes())
                    .map_err(|e| LlmError::Http(format!("invalid header name '{k}': {e}")))?
            };
            let val = HeaderValue::from_str(&v)
                .map_err(|e| LlmError::Http(format!("invalid auth header value: {e}")))?;
            map.insert(name, val);
        }
    }

    for (k, v) in &route.headers {
        let key_lc = k.trim().to_ascii_lowercase();
        if key_lc.is_empty()
            || key_lc == "content-type"
            || key_lc == "authorization"
            || key_lc == "x-api-key"
            || key_lc == "x-goog-api-key"
            || k.contains('\r')
            || k.contains('\n')
            || v.contains('\r')
            || v.contains('\n')
        {
            continue;
        }
        let name = HeaderName::from_bytes(k.trim().as_bytes())
            .map_err(|e| LlmError::Http(format!("invalid header name '{k}': {e}")))?;
        let val = HeaderValue::from_str(v.trim())
            .map_err(|e| LlmError::Http(format!("invalid header value for '{k}': {e}")))?;
        map.entry(name).or_insert(val);
    }

    Ok(map)
}

pub(crate) fn base64_encode(bytes: &[u8]) -> String { base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes) }

/// Providers differ in line breaks, padding and the two last letters of the alphabet.
pub(crate) fn base64_decode(text: &str, most: u64) -> Result<Vec<u8>, String> {
    use base64::engine::{general_purpose::STANDARD_NO_PAD, Engine};
    if text.len() as u64 / 4 * 3 > most + 3 { return Err(format!("the file exceeds {} MiB", most / 1024 / 1024)); }
    let text: String = text.trim_end_matches(|ch: char| ch == '=' || ch.is_ascii_whitespace()).chars().filter(|ch| !ch.is_ascii_whitespace())
        .map(|ch| match ch { '-' => '+', '_' => '/', ch => ch }).collect();
    STANDARD_NO_PAD.decode(text).map_err(|e| format!("invalid base64: {e}"))
}

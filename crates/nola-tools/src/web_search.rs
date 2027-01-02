// SPDX-License-Identifier: AGPL-3.0-only
//! Public web search using configured SearXNG or Brave, then keyless DuckDuckGo and Bing RSS.
//! Pictures come from the same configured services, then from the free collections of Wikimedia Commons and Openverse.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use serde::Deserialize;

use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use scraper::{Html, Selector};
use serde_json::{json, Value};

use crate::{ToolContext, ToolHandler};

pub struct WebSearchTool;

impl ToolHandler for WebSearchTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "web_search".into(),
                description: "Search the public web for ranked titles, URLs, and snippets. For time-sensitive questions, use the requested period and verify the source date. Link specific claims to supporting pages; a search result or a successful HTTP response alone does not verify the claim. With `kind` \"images\" it finds pictures: show one with its `image` address, name what it shows, and give the `credit` when there is one."
                    .into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "kind": { "type": "string", "enum": ["pages", "images"], "description": "Default pages" },
                        "max_results": { "type": "integer", "description": "Default 8, max 20" },
                        "description": { "type": "string", "description": "Short natural-language summary of what you are searching for (shown to the user)" }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Network,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        const ALLOWED_KEYS: &[&str] = &["query", "kind", "max_results", "description"];
        let Some(obj) = args.as_object() else {
            return ToolExecutionResult::err_structured(
                "invalid_params",
                "web_search arguments must be a JSON object",
                None,
            );
        };
        let extra: Vec<&str> = obj
            .keys()
            .map(String::as_str)
            .filter(|k| !ALLOWED_KEYS.contains(k))
            .collect();
        if !extra.is_empty() {
            return ToolExecutionResult::err_structured(
                "undeclared_parameter_rejected",
                format!(
                    "security error: undeclared parameter(s) are forbidden in web_search: {}",
                    extra.join(", ")
                ),
                Some(json!({"rejected_keys": extra})),
            );
        }
        if !ctx.network_allowed {
            return ToolExecutionResult::err_structured(
                "network_denied",
                "web_search blocked by network policy",
                None,
            );
        }
        let Some(query) = args
            .get("query")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
        else {
            return ToolExecutionResult::err_structured(
                "missing_param",
                "missing non-empty 'query'",
                None,
            );
        };
        let limit = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .unwrap_or(8)
            .clamp(1, 20) as usize;

        if is_cancelled(ctx.cancel.as_ref()) {
            return cancelled_result();
        }

        let client = match reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) Nola/2.0")
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                return ToolExecutionResult::err_structured("http_error", e.to_string(), None)
            }
        };

        let query_owned = query.to_string();
        let pictures = args.get("kind").and_then(Value::as_str) == Some("images");
        match run_cancellable_search(ctx.cancel.as_ref(), move |cancel| {
            if pictures { return search_pictures(&client, &query_owned, limit, cancel.as_ref()); }
            execute_search_providers(&client, &query_owned, limit, cancel.as_ref())
        }) {
            Ok(result) => result,
            Err(err_result) => err_result,
        }
    }
}

fn is_cancelled(cancel: Option<&Arc<AtomicBool>>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

fn cancelled_result() -> ToolExecutionResult {
    ToolExecutionResult::err_structured("cancelled", "web_search cancelled by user", None)
}

fn run_cancellable_search<T, F>(
    cancel: Option<&Arc<AtomicBool>>,
    work: F,
) -> Result<T, ToolExecutionResult>
where
    T: Send + 'static,
    F: FnOnce(Option<Arc<AtomicBool>>) -> T + Send + 'static,
{
    let Some(cancel_flag) = cancel else {
        return Ok(work(None));
    };
    if cancel_flag.load(Ordering::Relaxed) {
        return Err(cancelled_result());
    }
    let (tx, rx) = mpsc::sync_channel(1);
    let cancel_worker = Arc::clone(cancel_flag);
    std::thread::spawn(move || {
        let out = work(Some(cancel_worker));
        let _ = tx.send(out);
    });
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(out) => return Ok(out),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if cancel_flag.load(Ordering::Relaxed) {
                    return Err(cancelled_result());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(ToolExecutionResult::err_structured(
                    "web_search_error",
                    "web search worker terminated unexpectedly",
                    None,
                ));
            }
        }
    }
}

fn execute_search_providers(
    client: &reqwest::blocking::Client,
    query: &str,
    limit: usize,
    cancel: Option<&Arc<AtomicBool>>,
) -> ToolExecutionResult {
    if is_cancelled(cancel) {
        return cancelled_result();
    }

    // 1. Optional SearXNG endpoint if configured
    if let Ok(searx) = std::env::var("NOLA_SEARXNG_URL") {
        if !searx.trim().is_empty() {
            if let Ok(results) = search_searxng(client, searx.trim(), query, limit) {
                let count = results.len();
                return ToolExecutionResult::ok_structured(
                    json!({"query": query, "provider": "searxng", "count": count, "results": results}),
                    format!("Web search returned {count} result(s) via SearXNG"),
                );
            }
        }
    }

    if is_cancelled(cancel) {
        return cancelled_result();
    }

    // 2. Optional Brave Search API if key is set
    if let Ok(brave_key) = std::env::var("BRAVE_API_KEY") {
        if !brave_key.trim().is_empty() {
            if let Ok(results) = search_brave(client, brave_key.trim(), query, limit) {
                let count = results.len();
                return ToolExecutionResult::ok_structured(
                    json!({"query": query, "provider": "brave", "count": count, "results": results}),
                    format!("Web search returned {count} result(s) via Brave"),
                );
            }
        }
    }

    if is_cancelled(cancel) {
        return cancelled_result();
    }

    match search_keyless(client, query, limit, cancel) {
        Ok((provider, effective_query, results)) => {
            let count = results.len();
            let mut output = json!({"query": query, "provider": provider, "count": count, "results": results});
            if effective_query != query {
                output["relaxed_query"] = json!(effective_query);
            }
            ToolExecutionResult::ok_structured(
                output,
                format!("Web search returned {count} result(s) via {provider}"),
            )
        }
        Err(error) if is_cancelled(cancel) => {
            let _ = error;
            cancelled_result()
        }
        Err(error) => ToolExecutionResult::err_structured("web_search_error", error, None),
    }
}

fn search_searxng(
    client: &reqwest::blocking::Client,
    base: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<Value>, String> {
    let url = format!("{}/search", base.trim_end_matches('/'));
    let resp = client
        .get(&url)
        .query(&[("q", query), ("format", "json")])
        .send()
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body: Value = resp.json().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(arr) = body.get("results").and_then(|v| v.as_array()) {
        for item in arr.iter().take(limit) {
            out.push(json!({
                "title": item.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                "url": item.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                "snippet": item.get("content").and_then(|v| v.as_str()).unwrap_or("")
            }));
        }
    }
    Ok(out)
}

fn search_brave(
    client: &reqwest::blocking::Client,
    api_key: &str,
    query: &str,
    limit: usize,
) -> Result<Vec<Value>, String> {
    let resp = client
        .get("https://api.search.brave.com/res/v1/web/search")
        .header("X-Subscription-Token", api_key)
        .query(&[("q", query), ("count", &limit.to_string())])
        .send()
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let body: Value = resp.json().map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    if let Some(arr) = body
        .get("web")
        .and_then(|w| w.get("results"))
        .and_then(|v| v.as_array())
    {
        for item in arr.iter().take(limit) {
            out.push(json!({
                "title": item.get("title").and_then(|v| v.as_str()).unwrap_or(""),
                "url": item.get("url").and_then(|v| v.as_str()).unwrap_or(""),
                "snippet": item.get("description").and_then(|v| v.as_str()).unwrap_or("")
            }));
        }
    }
    Ok(out)
}

pub(crate) fn parse_duckduckgo_html(html: &str, limit: usize) -> Vec<Value> {
    let doc = Html::parse_document(html);
    let result_sel = Selector::parse(".result").unwrap();
    let link_sel = Selector::parse("a.result__a").unwrap();
    let snippet_sel = Selector::parse(".result__snippet").unwrap();
    let mut out = Vec::new();
    for el in doc.select(&result_sel).take(limit) {
        let Some(a) = el.select(&link_sel).next() else {
            continue;
        };
        let title = a.text().collect::<Vec<_>>().join(" ").trim().to_string();
        let raw_href = a.value().attr("href").unwrap_or("");
        let url = decode_ddg_href(raw_href);
        let snippet = el
            .select(&snippet_sel)
            .next()
            .map(|s| s.text().collect::<Vec<_>>().join(" ").trim().to_string())
            .unwrap_or_default();
        if !title.is_empty() && !url.is_empty() {
            out.push(json!({"title": title, "url": url, "snippet": snippet}));
        }
    }
    out
}

fn decode_ddg_href(href: &str) -> String {
    let normalized = if href.starts_with("//") {
        format!("https:{href}")
    } else {
        href.to_string()
    };
    let raw = if normalized.starts_with("/l/") {
        format!("https://duckduckgo.com{normalized}")
    } else {
        normalized
    };
    let Ok(parsed) = url::Url::parse(&raw) else {
        return String::new();
    };
    if parsed
        .host_str()
        .is_some_and(|h| h == "duckduckgo.com" || h.ends_with(".duckduckgo.com"))
        && parsed.path() == "/l/"
    {
        return parsed
            .query_pairs()
            .find(|(k, _)| k == "uddg")
            .and_then(|(_, v)| search_result_url(&v))
            .unwrap_or_default();
    }
    search_result_url(&raw).unwrap_or_default()
}

pub(crate) fn relax_search_query(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_quotes_or_bool = trimmed.contains('"')
        || trimmed.contains('“')
        || trimmed.contains('”')
        || trimmed.split_whitespace().any(|t| t == "OR" || t == "AND");
    let stripped = trimmed.replace(['"', '“', '”', '(', ')'], " ");
    let mut terms: Vec<&str> = stripped
        .split_whitespace()
        .filter(|t| !matches!(*t, "OR" | "AND"))
        .collect();
    if terms.len() > 7 {
        terms.truncate(7);
    } else if !has_quotes_or_bool {
        return None;
    }
    let candidate = terms.join(" ");
    if candidate.is_empty() || candidate == trimmed {
        None
    } else {
        Some(candidate)
    }
}

fn search_duckduckgo_html(
    client: &reqwest::blocking::Client,
    query: &str,
    limit: usize,
) -> Result<Vec<Value>, String> {
    let resp = client
        .get("https://html.duckduckgo.com/html/")
        .query(&[("q", query)])
        .send()
        .map_err(|e| e.without_url().to_string())?;
    let html = bounded_search_text(resp)?;
    let hits = parse_duckduckgo_html(&html, limit);
    if hits.is_empty()
        && !html.contains("result--no-result")
        && !html.contains("class=\"no-results")
    {
        return Err("DuckDuckGo returned an unrecognized results page".into());
    }
    Ok(hits)
}

fn search_result_url(raw: &str) -> Option<String> {
    let url = url::Url::parse(raw.trim()).ok()?;
    (nola_types::presentation::EXTERNAL_WEB_SCHEMES.contains(&url.scheme())
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.to_string())
}

fn bounded_search_text(response: reqwest::blocking::Response) -> Result<String, String> {
    const MAX_BYTES: usize = 2 * 1024 * 1024;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!(
            "search provider returned HTTP {}",
            response.status()
        ));
    }
    let mut bytes = Vec::new();
    response
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_BYTES {
        return Err("search response exceeded 2 MiB".into());
    }
    String::from_utf8(bytes).map_err(|_| "invalid UTF-8 in search response".into())
}

pub(crate) fn parse_bing_rss(xml: &str, limit: usize) -> Result<Vec<Value>, String> {
    #[derive(Deserialize)]
    struct Feed {
        channel: Channel,
    }
    #[derive(Deserialize)]
    struct Channel {
        #[serde(default)]
        item: Vec<Item>,
    }
    #[derive(Deserialize)]
    struct Item {
        title: String,
        link: String,
        #[serde(default)]
        description: String,
    }
    let feed: Feed =
        quick_xml::de::from_str(xml).map_err(|_| "Bing returned an invalid RSS feed")?;
    Ok(feed
        .channel
        .item
        .into_iter()
        .filter_map(|item| {
            let url = search_result_url(&item.link)?;
            let title = item.title.trim();
            (!title.is_empty())
                .then(|| json!({"title": title, "url": url, "snippet": item.description.trim()}))
        })
        .take(limit)
        .collect())
}

fn search_keyless(
    client: &reqwest::blocking::Client,
    query: &str,
    limit: usize,
    cancel: Option<&Arc<AtomicBool>>,
) -> Result<(&'static str, String, Vec<Value>), String> {
    if is_cancelled(cancel) {
        return Err("web_search cancelled by user".into());
    }
    let primary_error = match search_duckduckgo_html(client, query, limit) {
        Ok(results) if !results.is_empty() => return Ok(("duckduckgo", query.into(), results)),
        Ok(_) => {
            if is_cancelled(cancel) {
                return Err("web_search cancelled by user".into());
            }
            if let Some(relaxed) = relax_search_query(query) {
                if let Ok(results) = search_duckduckgo_html(client, &relaxed, limit) {
                    if !results.is_empty() {
                        return Ok(("duckduckgo", relaxed, results));
                    }
                }
            }
            None
        }
        Err(e) => Some(e),
    };
    if is_cancelled(cancel) {
        return Err("web_search cancelled by user".into());
    }
    let backup = client
        .get("https://www.bing.com/search")
        .query(&[("format", "rss"), ("q", query)])
        .send()
        .map_err(|e| e.without_url().to_string())
        .and_then(bounded_search_text)
        .and_then(|xml| parse_bing_rss(&xml, limit));
    match (primary_error, backup) {
        (_, Ok(results)) => Ok(("bing_rss", query.into(), results)),
        (None, Err(_)) => Ok(("duckduckgo", query.into(), Vec::new())),
        (Some(first), Err(second)) => Err(format!(
            "Search providers are unavailable. DuckDuckGo: {first}. Bing: {second}."
        )),
    }
}

/// Places to look for pictures, in this order. The first one that has some answers.
fn search_pictures(client: &reqwest::blocking::Client, query: &str, limit: usize, cancel: Option<&Arc<AtomicBool>>) -> ToolExecutionResult {
    type Source = fn(&reqwest::blocking::Client, &str, &str, usize) -> Result<Vec<Value>, String>;
    let set = |name: &str| std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let sources: [(&str, Option<String>, Source); 4] = [
        ("searxng", set("NOLA_SEARXNG_URL"), pictures_searxng),
        ("brave", set("BRAVE_API_KEY"), pictures_brave),
        ("wikimedia_commons", Some(String::new()), pictures_commons),
        ("openverse", Some(String::new()), pictures_openverse),
    ];
    let (mut reached, mut errors) = (false, Vec::new());
    for (name, access, source) in sources {
        let Some(access) = access else { continue };
        if is_cancelled(cancel) { return cancelled_result(); }
        match source(client, &access, query, limit) {
            Ok(results) if !results.is_empty() => {
                let count = results.len();
                return ToolExecutionResult::ok_structured(
                    json!({"query": query, "kind": "images", "provider": name, "count": count, "results": results}),
                    format!("Picture search returned {count} result(s) via {name}"),
                );
            }
            Ok(_) => reached = true,
            Err(error) => errors.push(format!("{name}: {error}")),
        }
    }
    if is_cancelled(cancel) { return cancelled_result(); }
    if !reached { return ToolExecutionResult::err_structured("web_search_error", format!("No picture search is available. {}", errors.join(". ")), None); }
    ToolExecutionResult::ok_structured(json!({"query": query, "kind": "images", "count": 0, "results": []}), "Picture search returned 0 result(s)")
}

fn picture(title: &str, image: Option<&str>, page: Option<&str>, size: [Option<u64>; 2], credit: String) -> Option<Value> {
    let mut found = json!({ "title": title.trim(), "image": search_result_url(image?)?, "url": page.and_then(search_result_url).unwrap_or_default() });
    if let [Some(width), Some(height)] = size { found["width"] = json!(width); found["height"] = json!(height); }
    if !credit.is_empty() { found["credit"] = json!(credit); }
    Some(found)
}

fn read_json(request: reqwest::blocking::RequestBuilder) -> Result<Value, String> {
    serde_json::from_str(&bounded_search_text(request.send().map_err(|e| e.without_url().to_string())?)?).map_err(|e| e.to_string())
}

fn pictures_searxng(client: &reqwest::blocking::Client, base: &str, query: &str, limit: usize) -> Result<Vec<Value>, String> {
    let body = read_json(client.get(format!("{}/search", base.trim_end_matches('/'))).query(&[("q", query), ("format", "json"), ("categories", "images")]))?;
    let text = |item: &Value, key: &str| item[key].as_str().unwrap_or("").to_string();
    Ok(body["results"].as_array().into_iter().flatten()
        .filter_map(|item| picture(&text(item, "title"), item["img_src"].as_str(), item["url"].as_str(), [None, None], text(item, "source"))).take(limit).collect())
}

fn pictures_brave(client: &reqwest::blocking::Client, key: &str, query: &str, limit: usize) -> Result<Vec<Value>, String> {
    let body = read_json(client.get("https://api.search.brave.com/res/v1/images/search").header("X-Subscription-Token", key)
        .query(&[("q", query), ("count", &limit.to_string()), ("safesearch", "strict")]))?;
    Ok(body["results"].as_array().into_iter().flatten().filter_map(|item| {
        let original = &item["properties"];
        picture(item["title"].as_str().unwrap_or(""), original["url"].as_str().or_else(|| item["thumbnail"]["src"].as_str()), item["url"].as_str(),
            [original["width"].as_u64(), original["height"].as_u64()], item["source"].as_str().unwrap_or("").into())
    }).take(limit).collect())
}

/// Commons gives a copy of a fitting size, so a phone does not load the original.
fn pictures_commons(client: &reqwest::blocking::Client, _: &str, query: &str, limit: usize) -> Result<Vec<Value>, String> {
    let body = read_json(client.get("https://commons.wikimedia.org/w/api.php").query(&[
        ("action", "query"), ("format", "json"), ("formatversion", "2"), ("generator", "search"), ("gsrnamespace", "6"),
        ("gsrsearch", &format!("{query} filetype:bitmap")), ("gsrlimit", &limit.to_string()),
        ("prop", "imageinfo"), ("iiprop", "url|extmetadata"), ("iiurlwidth", "960"), ("iiextmetadatafilter", "LicenseShortName|Artist"),
    ]))?;
    if let Some(error) = body["error"]["info"].as_str() { return Err(error.into()); }
    let mut pages: Vec<&Value> = body["query"]["pages"].as_array().into_iter().flatten().collect();
    pages.sort_by_key(|page| page["index"].as_u64());
    Ok(pages.into_iter().filter_map(|page| {
        let file = page["imageinfo"].get(0)?;
        let name = page["title"].as_str()?.trim_start_matches("File:");
        let about = |key: &str| Html::parse_fragment(file["extmetadata"][key]["value"].as_str().unwrap_or("")).root_element().text().collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
        // The address as it is without the marks for their statistics.
        let image = file["thumburl"].as_str().map(|url| url.split_once("?utm_").map_or(url, |(address, _)| address));
        picture(name.rsplit_once('.').map_or(name, |(stem, _)| stem), image, file["descriptionurl"].as_str(),
            [file["thumbwidth"].as_u64(), file["thumbheight"].as_u64()], credit(&about("Artist"), &about("LicenseShortName")))
    }).collect())
}

fn pictures_openverse(client: &reqwest::blocking::Client, _: &str, query: &str, limit: usize) -> Result<Vec<Value>, String> {
    let body = read_json(client.get("https://api.openverse.org/v1/images/").query(&[("q", query), ("page_size", &limit.to_string())]))?;
    Ok(body["results"].as_array().into_iter().flatten().filter_map(|item| {
        let text = |key: &str| item[key].as_str().unwrap_or("");
        let license = if matches!(text("license"), "cc0" | "pdm") { "Public domain".to_string() } else { format!("CC {} {}", text("license").to_uppercase(), text("license_version")).trim().to_string() };
        picture(text("title"), item["url"].as_str(), item["foreign_landing_url"].as_str(), [item["width"].as_u64(), item["height"].as_u64()], credit(text("creator"), &license))
    }).collect())
}

fn credit(author: &str, license: &str) -> String {
    let author: String = author.chars().take(120).collect();
    [author.as_str(), license].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(", ")
}

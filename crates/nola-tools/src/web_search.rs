// SPDX-License-Identifier: Apache-2.0
//! Public web search using configured SearXNG or Brave, then keyless DuckDuckGo and Bing RSS.

use std::io::Read;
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
                description: "Search the public web for ranked titles, URLs, and snippets. For time-sensitive questions, use the requested period and verify the source date. Link specific claims to supporting pages; a search result or a successful HTTP response alone does not verify the claim."
                    .into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "max_results": { "type": "integer", "description": "Default 8, max 20" }
                    },
                    "required": ["query"],
                    "additionalProperties": false
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Network,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        const ALLOWED_KEYS: &[&str] = &["query", "max_results"];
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

        let client = match reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) Nola/2.0")
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                return ToolExecutionResult::err_structured("http_error", e.to_string(), None)
            }
        };

        // 1. Optional SearXNG endpoint if configured
        if let Ok(searx) = std::env::var("NOLA_SEARXNG_URL") {
            if !searx.trim().is_empty() {
                if let Ok(results) = search_searxng(&client, searx.trim(), query, limit) {
                    let count = results.len();
                    return ToolExecutionResult::ok_structured(
                        json!({"query": query, "provider": "searxng", "count": count, "results": results}),
                        format!("Web search returned {count} result(s) via SearXNG"),
                    );
                }
            }
        }

        // 2. Optional Brave Search API if key is set
        if let Ok(brave_key) = std::env::var("BRAVE_API_KEY") {
            if !brave_key.trim().is_empty() {
                if let Ok(results) = search_brave(&client, brave_key.trim(), query, limit) {
                    let count = results.len();
                    return ToolExecutionResult::ok_structured(
                        json!({"query": query, "provider": "brave", "count": count, "results": results}),
                        format!("Web search returned {count} result(s) via Brave"),
                    );
                }
            }
        }

        match search_keyless(&client, query, limit) {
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
            Err(error) => ToolExecutionResult::err_structured("web_search_error", error, None),
        }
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
    (matches!(url.scheme(), "http" | "https")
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
) -> Result<(&'static str, String, Vec<Value>), String> {
    let primary_error = match search_duckduckgo_html(client, query, limit) {
        Ok(results) if !results.is_empty() => return Ok(("duckduckgo", query.into(), results)),
        Ok(_) => {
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

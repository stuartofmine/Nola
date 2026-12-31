// SPDX-License-Identifier: AGPL-3.0-only
//! Attachment media decoding, document payload extraction, sensitive-path guards, and data-source probing.

use crate::json_args::JsonValueExt;
use crate::tui::i18n::TuiLocale;
use std::path::Path;

use chrono::Utc;
use nola_modules::ModulesSuite;
use serde_json::{json, Value};

pub(super) fn is_sensitive_local_path(path: &Path) -> bool {
    // Web and import workflows also exclude the entire private app directory.
    let private = |p: &Path| nola_tools::workspace_isolation::enters_private_folder(&p.to_string_lossy());
    nola_modules::data_sources::is_sensitive_local_path(path)
        || private(path)
        || path.canonicalize().is_ok_and(|p| private(&p))
}

pub(super) fn redact_secrets_in_text(input: &str) -> String {
    let mut lines_out = Vec::new();
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        if lower.contains("-----begin") && lower.contains("private key") {
            lines_out.push("[REDACTED PRIVATE KEY]".to_string());
            continue;
        }
        // Redact KEY/SECRET/TOKEN/PASSWORD=value assignments
        if let Some((lhs, rhs)) = line.split_once('=') {
            let lhs_lc = lhs.trim().to_ascii_lowercase();
            if !rhs.trim().is_empty()
                && (lhs_lc.contains("secret")
                    || lhs_lc.contains("token")
                    || lhs_lc.contains("password")
                    || lhs_lc.contains("api_key")
                    || lhs_lc.contains("apikey")
                    || lhs_lc.ends_with("_key"))
            {
                lines_out.push(format!("{lhs}=[REDACTED]"));
                continue;
            }
        }
        let mut redacted_tokens = Vec::new();
        let mut prev_was_bearer = false;
        for tok in line.split_whitespace() {
            let stripped = tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
            if prev_was_bearer {
                redacted_tokens.push("[REDACTED]".to_string());
                prev_was_bearer = false;
                continue;
            }
            if stripped.eq_ignore_ascii_case("bearer") {
                prev_was_bearer = true;
                redacted_tokens.push(tok.to_string());
                continue;
            }
            let looks_like_secret = (stripped.starts_with("sk-") && stripped.len() >= 12)
                || (stripped.starts_with("ghp_") && stripped.len() >= 12)
                || (stripped.starts_with("gho_") && stripped.len() >= 12)
                || (stripped.starts_with("AKIA") && stripped.len() >= 16)
                || (stripped.starts_with("AIza") && stripped.len() >= 20)
                || (stripped.starts_with("xoxb-") && stripped.len() >= 12)
                || (stripped.starts_with("nola_gw_") && stripped.len() >= 12);
            if looks_like_secret {
                redacted_tokens.push("[REDACTED]".to_string());
            } else {
                redacted_tokens.push(tok.to_string());
            }
        }
        lines_out.push(redacted_tokens.join(" "));
    }
    lines_out.join("\n")
}

pub(super) fn parse_attachment_payload(
    filename: &str,
    mime_type: &str,
    bytes: &[u8],
    operation: Option<&str>,
) -> Value {
    let mut result =
        nola_tools::binary_docs::parse_document_input(filename, mime_type, bytes, operation).into_json();
    // Keep both text keys for existing Host clients. A failed parse must never
    // masquerade as a document containing a synthetic binary description.
    result["ok"] = json!(true);
    result["filename"] = json!(filename);
    result["mime_type"] = json!(mime_type);
    result["bytes"] = json!(bytes.len());
    result["content"] = result["text"].clone();
    result
}

pub(super) enum SourceWrite {
    Create,
    Patch(String),
    Validate(String),
    Delete(String),
}

fn source_failure((code, detail): (&'static str, String)) -> (u16, Value) {
    let status = match code {
        "not_found" => 404,
        "conflict" | "revision_conflict" => 409,
        "invalid_argument" | "sensitive_local_path_forbidden" => 400,
        _ => 500,
    };
    (status, json!({"ok":false,"error":code,"message":detail}))
}

pub(super) fn save_data_source(
    suite: &ModulesSuite,
    body: &Value,
    operation: SourceWrite,
    locale: TuiLocale,
) -> Result<(u16, Value), String> {
    use crate::daemon::domain::{finish_source_validation, mutate_source};
    use crate::web_api::normalize_data_source_record;
    use nola_modules::data_sources::{
        data_source_vault_key, is_local_source_kind, test_data_source_connection_with_secret,
    };
    use nola_types::{new_id, now_ms};

    let store = &suite.store;
    let (op, id) = match operation {
        SourceWrite::Create => ("create", body.str_non_empty(&["id"]).map(str::to_owned).unwrap_or_else(new_id)),
        SourceWrite::Patch(id) => ("update", id),
        SourceWrite::Validate(id) => ("probe", id),
        SourceWrite::Delete(id) => {
            let payload = json!({"id":id,"expected_revision":body["expected_revision"]});
            return Ok(match mutate_source(store, "delete", &payload, &Value::Null, |_| Ok(())) {
                Ok(_) => (200, json!({"id":id,"deleted":true})),
                Err(e) => source_failure(e),
            });
        }
    };
    let saved = suite
        .get_record::<Value>("data_source", &id)
        .map_err(|e| e.to_string())?
        .filter(|r| r["deleted_at_ms"].is_null());
    if op == "create" && saved.is_some() {
        return Ok(source_failure(("conflict", id)));
    }
    if op != "create" && saved.is_none() {
        return Ok(source_failure(("not_found", id)));
    }
    let raw = saved.unwrap_or(Value::Null);
    let previous = normalize_data_source_record(&raw);
    let revision = if op == "create" { 0 } else { previous["revision"].as_u64().unwrap_or(1) };
    if let Some(wanted) = body.get("expected_revision") {
        if wanted.as_u64() != Some(revision) {
            return Ok(source_failure(("revision_conflict", id)));
        }
    }
    let mut source = previous.clone();
    if op != "probe" {
        for field in ["name", "kind", "accessPolicy", "maximumAgeMinutes", "privacy"] {
            if let Some(v) = body.get(field) {
                source[field] = v.clone();
            }
        }
        if let Some(path) = body.str_any(&["location", "path", "url", "endpoint"]) {
            source["location"] = json!(path);
        }
        for field in ["username", "mailbox"] {
            if let Some(v) = body["metadata"].get(field) {
                source["metadata"][field] = v.clone();
            }
        }
    }
    let kind = nola_modules::data_sources::connector_kind(source.str_or(&["kind"], "")).to_owned();
    let (wire, location_kind, method) = match kind.as_str() {
        "localFile" => ("local_file", "local_path", "localFileRead"),
        "localFolder" => ("local_folder", "local_path", "directoryList"),
        "http" | "rss" => (kind.as_str(), "http_url", "httpGet"),
        "sqlite" => ("sqlite", "local_path", "databaseQuery"),
        "git" => ("git", "local_path", "hostTool"),
        "imap" => ("imap", "opaque_reference", "hostTool"),
        _ => return Ok(source_failure(("invalid_argument", "kind".into()))),
    };
    let mut location = source.str_or(&["location"], "").trim().to_owned();
    if location.is_empty() || source.str_non_empty(&["name"]).is_none() {
        return Ok(source_failure(("invalid_argument", "location".into())));
    }
    if is_local_source_kind(&kind) {
        if std::path::Path::new(&location)
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Ok(source_failure((
                "invalid_argument",
                "location".into(),
            )));
        }
        let candidate = suite.workspace_root.join(&location);
        if is_sensitive_local_path(&candidate) {
            return Ok(source_failure((
                "sensitive_local_path_forbidden",
                "access to sensitive local path is forbidden".into(),
            )));
        }
        if let Ok(meta) = std::fs::symlink_metadata(&candidate) {
            let ft = meta.file_type();
            if ft.is_symlink() {
                return Ok(source_failure(("invalid_argument", "location".into())));
            }
            let expect_dir = matches!(kind.as_str(), "localFolder" | "git");
            if (expect_dir && !ft.is_dir()) || (!expect_dir && !ft.is_file()) {
                return Ok(source_failure(("invalid_argument", "location".into())));
            }
        }
        location = candidate.display().to_string();
    }
    source["location"] = json!(location);
    if !matches!(
        source["accessPolicy"].as_str(),
        Some("defaultEnabled" | "askWhenRelevant" | "conversationOptIn" | "blocked")
    ) && op != "probe"
    {
        return Ok(source_failure(("invalid_argument", "accessPolicy".into())));
    }
    let age = source.i64_any(&["maximumAgeMinutes"]).unwrap_or(60).clamp(1, 10080);
    let mut config = raw["configuration"].clone();
    if !config.is_object() || kind != previous["kind"] {
        config = json!({"connector_id":format!("host.{wire}"),"location_kind":location_kind,"parameters":{},"secret_references":[]});
    }
    config["location"] = json!(location);
    let mut freshness = raw["freshness_policy"].clone();
    if !freshness.is_object() {
        freshness = json!({"allow_stale_fallback":true});
    }
    freshness["maximum_age_minutes"] = json!(age);
    let keys = ["secret", "password", "appPassword", "app_password"];
    let supplied = if op == "probe" {
        None
    } else {
        body.str_non_empty(&keys).or_else(|| body["metadata"].str_non_empty(&keys))
    };
    let vault_key = data_source_vault_key(&id);
    let mut credential = None;
    if kind == "imap" {
        if !config["parameters"].is_object() {
            config["parameters"] = json!({});
        }
        let vault = crate::config::open_vault_for_store(store)?;
        let same_account = previous["kind"] == "imap"
            && previous["location"] == location
            && previous["metadata"]["username"] == source["metadata"]["username"];
        let secret = match supplied {
            Some(v) => Some(v.to_owned()),
            None if same_account => vault.get_secret(&vault_key).map_err(|e| e.to_string())?,
            None => None,
        };
        if !same_account && secret.is_none() {
            return Ok(source_failure(("invalid_argument", "appPassword".into())));
        }
        for key in ["username", "mailbox"] {
            if let Some(v) = source["metadata"].get(key) {
                config["parameters"][key] = v.clone();
            }
        }
        source["metadata"]["hasSecret"] = json!(secret.is_some());
        credential = Some((vault, secret));
    }
    // Never pass a credential-bearing header set to a replacement endpoint.
    let same_target = kind == previous["kind"] && previous["location"] == location;
    if same_target && raw["metadata"]["headers"].is_object() {
        source["metadata"]["headers"] = raw["metadata"]["headers"].clone();
    }
    let started = now_ms();
    let mut probe =
        test_data_source_connection_with_secret(&source, credential.as_ref().and_then(|(_, s)| s.as_deref()));
    let ok = probe["ok"] == true;
    if !ok { probe["error"] = json!(crate::reasons::explain(probe.str_or(&["error"], ""), locale)); }
    let count = ["messageCount", "itemCount", "tableCount", "entryCount"]
        .iter()
        .find_map(|key| probe[*key].as_u64())
        .unwrap_or(u64::from(ok))
        .min(i32::MAX as u64);
    let state = if !ok {
        "failed"
    } else if count == 0 {
        "verifiedEmpty"
    } else {
        "verified"
    };
    let sample = redact_secrets_in_text(probe.str_or(&["preview"], ""));
    if probe.get("preview").is_some() {
        probe["preview"] = json!(sample);
    }
    let now = Utc::now().to_rfc3339();
    let mut contract = json!({
        "sourceId":id,"connectorId":config["connector_id"],"connectorVersion":1,
        "readerDescription":format!("{kind} reader"),"schemaFields":["content"],
        "readRecipe":{"method":method,"operationId":config["connector_id"],"configurationKeys":["location"],"outputSchema":{"type":"object"}},
        "redactedSample":sample,"recordCount":count,"maximumAgeMinutes":age,"validationState":state,
        "validatedAt":now,"observedAt":now
    });
    if !ok {
        contract["errorMessage"] = probe["error"].clone();
    }
    let policy_changed = op == "create" || source["accessPolicy"] != previous["accessPolicy"];
    let stored_kind = raw["kind"].as_str().filter(|_| kind == previous["kind"]).unwrap_or(wire);
    let mut input =
        json!({"name":source["name"],"kind":stored_kind,"configuration":config,"freshness_policy":freshness,"privacy":source["privacy"]});
    if policy_changed {
        input["access_policy"] = source["accessPolicy"].clone();
    }
    let payload = json!({"id":id,"expected_revision":revision,"input":input});
    let result = mutate_source(store, op, &payload, &Value::Null, |row| {
        if row["created_at_ms"] != raw["created_at_ms"] && op != "create" && !raw["created_at_ms"].is_null() {
            return Err(("revision_conflict", id.clone()));
        }
        if op != "probe" && !same_target {
            row["metadata"] = json!({});
        }
        if policy_changed {
            row["default_enabled"] = json!(source["accessPolicy"] == "defaultEnabled");
        }
        if op == "probe" && row["validation"]["status"] == "pending" {
            return Err(("conflict", id.clone()));
        }
        row["validation"] = json!({"attempted_at_ms":started});
        finish_source_validation(
            row,
            if state == "verifiedEmpty" { "verified_empty" } else { state },
            contract,
            probe["error"].clone(),
            now_ms(),
        )?;
        if let Some((vault, _)) = credential.filter(|_| op != "probe") {
            if let Some(secret) = supplied {
                vault.set_secret(&vault_key, secret).map_err(|e| ("storage_error", e.to_string()))?;
            }
            if !row["metadata"].is_object() {
                row["metadata"] = json!({});
            }
            for k in ["username", "mailbox", "hasSecret"] {
                row["metadata"][k] = source["metadata"][k].clone();
            }
        }
        Ok(())
    });
    Ok(match result {
        Ok(record) => {
            (200, json!({"source":normalize_data_source_record(&record),"tested":true,"ok":ok,"probe":probe}))
        }
        Err(e) => source_failure(e),
    })
}

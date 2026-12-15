// SPDX-License-Identifier: Apache-2.0
//! Attachment media decoding, document payload extraction, sensitive-path guards, and data-source probing.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use nola_modules::ModulesSuite;
use serde_json::{json, Value};

use crate::config::default_home_dir;

pub(super) fn is_sensitive_data_source_record(suite: &ModulesSuite, record: &Value) -> bool {
    let kind_lc = record
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(
        kind_lc.as_str(),
        "localfile"
            | "local_file"
            | "file"
            | "localfolder"
            | "local_folder"
            | "folder"
            | "dir"
            | "directory"
    ) {
        return false;
    }
    let Some(loc) = record
        .get("location")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    let candidate = if Path::new(loc).is_absolute() {
        PathBuf::from(loc)
    } else {
        suite.workspace_root.join(loc)
    };
    is_sensitive_local_path(&candidate)
}

pub(super) fn is_sensitive_local_path(path: &Path) -> bool {
    let check_one = |p: &Path| -> bool {
        let home_dirs: Vec<PathBuf> = [
            Some(default_home_dir()),
            std::env::var("HOME").ok().map(PathBuf::from),
            std::env::var("USERPROFILE").ok().map(PathBuf::from),
        ]
        .into_iter()
        .flatten()
        .collect();
        for home in &home_dirs {
            let home_canon = fs::canonicalize(home).unwrap_or_else(|_| home.clone());
            for dir_name in [".nola", ".ssh", ".aws", ".gnupg"] {
                let forbidden_raw = home.join(dir_name);
                let forbidden_canon = home_canon.join(dir_name);
                if p.starts_with(&forbidden_raw) || p.starts_with(&forbidden_canon) {
                    return true;
                }
            }
        }
        for comp in p.components() {
            let s = comp.as_os_str().to_string_lossy().to_ascii_lowercase();
            if matches!(s.as_str(), ".nola" | ".ssh" | ".aws" | ".gnupg") {
                return true;
            }
        }
        if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
            let lower = fname.to_ascii_lowercase();
            let is_env_template = matches!(
                lower.as_str(),
                ".env.example" | ".env.sample" | ".env.template" | ".env.dist" | ".env.schema"
            );
            if lower == ".env"
                || (lower.starts_with(".env.") && !is_env_template)
                || lower.ends_with(".env")
                || lower == "vault.json"
                || lower == "vault.json.key"
                || lower.starts_with("vault.json.")
                || lower == "mobile-access-token"
                || lower.ends_with(".pem")
                || lower.ends_with(".key")
                || lower.ends_with(".p12")
                || lower.ends_with(".pfx")
                || lower == "id_rsa"
                || lower == "id_ed25519"
            {
                return true;
            }
        }
        false
    };

    if check_one(path) {
        return true;
    }
    if let Ok(canon) = fs::canonicalize(path) {
        if check_one(&canon) {
            return true;
        }
    }
    false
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
            let stripped =
                tok.trim_matches(|c: char| matches!(c, '"' | '\'' | ',' | ';' | ')' | '('));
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

pub(super) fn probe_and_attach_data_source_validation(
    suite: &ModulesSuite,
    id: &str,
    record: &mut Value,
) -> (bool, Value) {
    let mut probe_rec = record.clone();
    let kind_lc = probe_rec
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let kind = record
        .get("kind")
        .and_then(|v| v.as_str())
        .unwrap_or("unknown")
        .to_string();
    let max_age = record
        .get("maximumAgeMinutes")
        .and_then(|v| v.as_i64())
        .unwrap_or(60)
        .clamp(1, 10_080);
    let now_iso = Utc::now().to_rfc3339();

    if matches!(
        kind_lc.as_str(),
        "localfile"
            | "local_file"
            | "file"
            | "localfolder"
            | "local_folder"
            | "folder"
            | "dir"
            | "directory"
    ) {
        if let Some(loc) = probe_rec.get("location").and_then(|v| v.as_str()) {
            let loc_trimmed = loc.trim();
            if !loc_trimmed.is_empty() {
                let candidate = if Path::new(loc_trimmed).is_absolute() {
                    PathBuf::from(loc_trimmed)
                } else {
                    suite.workspace_root.join(loc_trimmed)
                };
                // SEC-7: Canonicalize & block sensitive local paths (~/.nola, ~/.ssh, ~/.aws, ~/.gnupg, .env, .pem, .key, vault.json.key)
                if is_sensitive_local_path(&candidate) {
                    let probe = json!({
                        "ok": false,
                        "status": "blocked",
                        "error": "access to sensitive local path is forbidden"
                    });
                    record["validationContract"] = json!({
                        "sourceId": id,
                        "readerDescription": format!("{kind} reader"),
                        "schemaFields": ["content"],
                        "redactedSample": "",
                        "recordCount": 0,
                        "maximumAgeMinutes": max_age,
                        "validationState": "failed",
                        "validatedAt": now_iso,
                        "errorMessage": "access to sensitive local path is forbidden"
                    });
                    record["lastError"] = json!("access to sensitive local path is forbidden");
                    record["updatedAt"] = json!(now_iso);
                    return (false, probe);
                }
                let resolved = fs::canonicalize(&candidate).unwrap_or(candidate);
                probe_rec["location"] = json!(resolved.display().to_string());
            }
        }
    }
    let vault_secret = if matches!(kind_lc.as_str(), "imap" | "imaps" | "gmail" | "email") {
        let vault_path = crate::config::resolve_vault_path_for_store(&suite.store);
        nola_store::Vault::open(vault_path)
            .ok()
            .and_then(|v| {
                v.get_secret(&nola_modules::data_sources::data_source_vault_key(id))
                    .ok()
                    .flatten()
            })
    } else {
        None
    };
    let probe = nola_modules::data_sources::test_data_source_connection_with_secret(
        &probe_rec,
        vault_secret.as_deref(),
    );
    let ok = probe.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
    let state = probe
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or(if ok { "verified" } else { "failed" });
    let raw_sample = probe.get("preview").and_then(|v| v.as_str()).unwrap_or("");
    let sample = redact_secrets_in_text(raw_sample);
    // A file or HTTP document is one resource regardless of its byte length.
    let record_count = ["messageCount", "itemCount", "tableCount", "entryCount"]
        .iter()
        .find_map(|key| probe.get(*key)?.as_u64())
        .unwrap_or(u64::from(ok))
        .min(9_007_199_254_740_991);
    let err_msg = probe
        .get("error")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut contract = json!({
        "sourceId": id,
        "readerDescription": format!("{kind} reader"),
        "schemaFields": ["content"],
        "redactedSample": sample,
        "recordCount": record_count,
        "maximumAgeMinutes": max_age,
        "validationState": state,
        "validatedAt": now_iso
    });
    if let Some(err) = err_msg {
        contract["errorMessage"] = json!(err);
        record["lastError"] = json!(err);
    } else if let Some(obj) = record.as_object_mut() {
        obj.remove("lastError");
    }
    record["validationContract"] = contract;
    record["updatedAt"] = json!(now_iso);
    (ok, probe)
}

pub(super) fn parse_attachment_payload(filename: &str, mime_type: &str, bytes: &[u8], operation: Option<&str>) -> Value {
    let mut result = nola_tools::binary_docs::parse_document_input(filename, mime_type, bytes, operation).into_json();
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
}

/// Keep the target id, path checks, credential handling and probe result identical
/// across HTTP writes. A standalone validation never accepts request overrides.
pub(super) fn save_data_source(
    suite: &ModulesSuite,
    store: &nola_store::Store,
    body: &Value,
    operation: SourceWrite,
) -> Result<(u16, Value), String> {
    use crate::json_args::JsonValueExt;
    use crate::web_api::normalize_data_source_record;

    let validate_only = matches!(operation, SourceWrite::Validate(_));
    let mut source = match operation {
        SourceWrite::Create => normalize_data_source_record(body),
        SourceWrite::Patch(id) | SourceWrite::Validate(id) => {
            let mut record = suite.get_record::<Value>("data_source", &id)
                .map_err(|e| e.to_string())?;
            if record.is_none() {
                record = suite.list_records::<Value>("data_source").map_err(|e| e.to_string())?
                    .into_iter().find(|v| v.str_any(&["id"]) == Some(id.as_str()));
            }
            if validate_only && record.is_none() {
                return Ok((404, json!({"ok": false, "error": "data_source_not_found", "id": id})));
            }
            let mut raw = record.unwrap_or_else(|| json!({}));
            if !validate_only {
                if let (Some(dst), Some(src)) = (raw.as_object_mut(), body.as_object()) {
                    for (key, value) in src {
                        if key == "metadata" {
                            if let (Some(Value::Object(meta)), Some(patch)) = (dst.get_mut(key), value.as_object()) {
                                meta.extend(patch.clone());
                                continue;
                            }
                        }
                        dst.insert(key.clone(), value.clone());
                    }
                }
            }
            raw["id"] = json!(id);
            normalize_data_source_record(&raw)
        }
    };
    if is_sensitive_data_source_record(suite, &source) {
        return Ok((400, json!({
            "ok": false, "error": "sensitive_local_path_forbidden",
            "message": "access to sensitive local path is forbidden"
        })));
    }
    let id = source["id"].as_str().unwrap_or_default().to_owned();
    if !validate_only {
        let keys = &["secret", "password", "appPassword", "app_password"];
        if let Some(secret) = body.str_non_empty(keys)
            .or_else(|| body.get("metadata")?.str_non_empty(keys))
        {
            let path = crate::config::resolve_vault_path_for_store(store);
            nola_store::Vault::open(path)
                .and_then(|vault| vault.set_secret(&nola_modules::data_sources::data_source_vault_key(&id), secret))
                .map_err(|e| e.to_string())?;
            source["metadata"]["hasSecret"] = json!(true);
        }
    }
    let (ok, probe) = probe_and_attach_data_source_validation(suite, &id, &mut source);
    let source = normalize_data_source_record(&source);
    suite.upsert_record("data_source", &id, &source).map_err(|e| e.to_string())?;
    Ok((200, json!({"source": source, "tested": true, "ok": ok, "probe": probe})))
}

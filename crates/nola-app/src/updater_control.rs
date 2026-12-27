// SPDX-License-Identifier: AGPL-3.0-only
//! Shared software-update orchestration and payload formatting used across
//! WebHost HTTP (`/api/software-update*`), C-ABI FFI (`nola_core_software_update_json`),
//! and CLI (`nola update ...`).

use crate::json_args::JsonValueExt;
use chrono::Utc;
use nola_modules::updater::{
    check_for_target, check_for_update, current_update_target, download_update_package,
    download_update_package_with_size, evaluate_signed_feed, verify_signed_feed_bytes,
    UpdateCheckResult, UpdateManifest, UpdateSource, CURRENT_STORE_EPOCH, CURRENT_STORE_SCHEMA,
};
use nola_store::Store;
use nola_types::now_ms;
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

const SNAPSHOT_KV_KEY: &str = "latest_update_snapshot";
const SNAPSHOT_TTL_SECS: i64 = 3600;

fn format_artifact_json(rel: &UpdateManifest) -> Value {
    json!({
        "kind": rel.kind,
        "url": rel.download_url,
        "filename": rel.filename,
        "size": rel.size,
        "sha256": rel.sha256
    })
}

fn format_web_release_json(rel: &UpdateManifest) -> Value {
    json!({
        "release_id": rel.release_id,
        "version": rel.version,
        "build": rel.build,
        "notes": rel.notes,
        "artifact": format_artifact_json(rel)
    })
}

fn format_ffi_release_json(rel: &UpdateManifest) -> Value {
    json!({
        "release_id": rel.release_id.clone().unwrap_or_else(|| rel.version.clone()),
        "version": rel.version,
        "build": rel.build,
        "notes": rel.notes,
        "signature": rel.signature,
        "artifact": format_artifact_json(rel)
    })
}

/// Return the cached software-update snapshot if fresh and matching the current build/target,
/// otherwise return a `not_checked` baseline snapshot.
pub(crate) fn get_cached_update_snapshot(store: &Store) -> Result<Value, String> {
    let source = UpdateSource::bundled()?;
    let baseline = json!({
        "status": "not_checked",
        "current_version": env!("CARGO_PKG_VERSION"),
        "current_build": source.build,
        "channel": source.channel,
        "target": current_update_target(),
        "update_available": false,
        "release": Value::Null
    });
    let cached = store
        .get_kv(SNAPSHOT_KV_KEY)
        .map_err(|e| e.to_string())?;
    let fresh = cached.filter(|item| {
        item["snapshot"]["current_version"] == baseline["current_version"]
            && item["snapshot"]["current_build"] == baseline["current_build"]
            && item["snapshot"]["channel"] == baseline["channel"]
            && item["snapshot"]["target"] == baseline["target"]
            && item["checked_at"]
                .as_i64()
                .is_some_and(|ts| (0..SNAPSHOT_TTL_SECS).contains(&(Utc::now().timestamp() - ts)))
    });
    Ok(fresh
        .and_then(|item| item.get("snapshot").cloned())
        .unwrap_or(baseline))
}

/// Execute a live software-update check for WebHost and cache the resulting snapshot in `store`.
pub(crate) fn check_and_cache_web_update(store: &Store) -> Result<Value, (u16, String)> {
    match check_for_update("", env!("CARGO_PKG_VERSION")) {
        Ok(res) => {
            let release = res.latest.as_ref().map(format_web_release_json);
            let snapshot = json!({
                "status": res.status,
                "current_version": res.current_version,
                "current_build": res.current_build,
                "channel": res.channel,
                "target": res.target,
                "update_available": res.update_available,
                "release": release
            });
            store
                .set_kv(
                    SNAPSHOT_KV_KEY,
                    &json!({"snapshot": snapshot, "checked_at": Utc::now().timestamp()}),
                )
                .map_err(|e| (500, e.to_string()))?;
            Ok(snapshot)
        }
        Err(error) => {
            let _ = store.delete_kv(SNAPSHOT_KV_KEY);
            Err((502, error))
        }
    }
}

/// Verify and download a release package for `GET /api/software-update/package`, returning
/// `(saved_file_path, sanitized_content_disposition_filename)`.
pub(crate) fn download_web_release_package(
    release_id: &str,
    dest_dir: &Path,
) -> Result<(PathBuf, String), (u16, Value)> {
    let checked = check_for_update("", env!("CARGO_PKG_VERSION"))
        .map_err(|error| (502, json!({"error": error})))?;
    let Some(offer) = checked.latest.filter(|m| {
        checked.update_available
            && m.release_id.as_deref() == Some(release_id)
            && m.kind != "store"
            && !m.sha256.is_empty()
    }) else {
        return Err((404, json!({"error": "release_not_found"})));
    };
    let mut filename = offer.filename.unwrap_or_default();
    let receipt = download_update_package_with_size(
        &offer.download_url,
        &offer.sha256,
        offer.size,
        dest_dir,
    )
    .map_err(|e| (400, json!({"ok": false, "error": e})))?;
    let Some(file_path) = receipt.str_any(&["path"]).map(PathBuf::from) else {
        return Err((
            500,
            json!({"ok": false, "error": "downloaded package path missing"}),
        ));
    };
    if filename.is_empty() {
        filename = file_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("nola-update.bin")
            .to_string();
    }
    let safe_filename: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    let disp_name = if safe_filename.is_empty() {
        "nola-update.bin".to_string()
    } else {
        safe_filename
    };
    Ok((file_path, disp_name))
}

fn ffi_err_envelope(code: &str, msg: String) -> Value {
    json!({
        "ok": false,
        "value": Value::Null,
        "error": {"code": code, "message": msg}
    })
}

fn format_ffi_update_envelope(
    update: UpdateCheckResult,
    current_version: &str,
    current_build: u64,
    channel: &str,
    effective_target: &str,
) -> Value {
    let release = match (update.update_available, update.latest.as_ref()) {
        (true, Some(rel)) => format_ffi_release_json(rel),
        _ => Value::Null,
    };
    json!({
        "ok": true,
        "value": {
            "status": update.status,
            "current_version": current_version,
            "current_build": current_build,
            "channel": channel,
            "target": effective_target,
            "release": release
        },
        "error": Value::Null
    })
}

/// Shared software-update handler for C-ABI FFI (`nola_core_software_update_json`).
/// Always emits `{ok, value, error: {code, message}}` matching `AppleSoftwareUpdateClient`.
pub(crate) fn handle_ffi_software_update(req: &Value) -> Value {
    let req_target = req.str_any(&["target"]).filter(|s| !s.trim().is_empty());
    let source = match UpdateSource::bundled() {
        Ok(source) => source,
        Err(message) => return ffi_err_envelope("update_check_failed", message),
    };
    let channel = req.str_any(&["channel"]).unwrap_or(&source.channel);
    let current_version = req.str_any(&["current_version"]).unwrap_or(&source.version);
    let current_build = req.u64_any(&["current_build"]).unwrap_or(source.build);
    let manifest_url = req.str_or(&["manifest_url", "feed_url"], "");
    let operation = req.str_or(&["operation"], "status");

    if !matches!(operation, "check" | "download" | "status") {
        return ffi_err_envelope(
            "request_invalid",
            format!("unsupported software update operation '{operation}'"),
        );
    }

    if operation == "download" {
        let Some(url) = req
            .str_any(&["url", "download_url"])
            .filter(|s| !s.trim().is_empty())
        else {
            return ffi_err_envelope("invalid_request", "missing download 'url'".into());
        };
        let dest_dir = req
            .str_any(&["dest_dir", "destination_dir", "directory"])
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let expected_sha256 = req
            .str_any(&["sha256", "expected_sha256"])
            .filter(|s| !s.trim().is_empty());
        let expected_size = req.u64_any(&["size", "expected_size"]);
        let dl_res = if let Some(sz) = expected_size {
            match expected_sha256 {
                Some(sha) => {
                    download_update_package_with_size(url, sha, Some(sz), Path::new(&dest_dir))
                }
                None => Err("expected_sha256 is required".into()),
            }
        } else {
            download_update_package(url, expected_sha256, Path::new(&dest_dir))
        };
        return match dl_res {
            Ok(info) => json!({
                "ok": true,
                "value": {
                    "status": "downloaded",
                    "path": info["path"],
                    "sha256": info["sha256"],
                    "bytes": info["bytes"],
                    "target": info["target"]
                },
                "error": Value::Null
            }),
            Err(err) => ffi_err_envelope("update_download_failed", err),
        };
    }

    let effective_target_pref = std::env::var("NOLA_UPDATE_TARGET")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| req_target.map(ToString::to_string))
        .unwrap_or_else(current_update_target);

    // Inline Ed25519-verified signed feed evaluation (for offline/bundled checks & testing).
    if let (Some(feed_bytes), Some(pub_key)) = (
        req.get("signed_feed_json")
            .or_else(|| req.get("feed_json"))
            .and_then(|v| {
                v.as_str()
                    .map(|s| s.as_bytes().to_vec())
                    .or_else(|| serde_json::to_vec(v).ok())
            }),
        req.str_any(&["public_key"])
            .filter(|s| !s.trim().is_empty()),
    ) {
        let now_secs = req
            .u64_any(&["now_secs"])
            .unwrap_or_else(|| (now_ms().max(0) as u64) / 1000);
        let store_schema = req
            .i64_any(&["store_schema"])
            .unwrap_or(CURRENT_STORE_SCHEMA);
        let store_epoch = req
            .i64_any(&["store_epoch"])
            .unwrap_or(CURRENT_STORE_EPOCH);
        return match evaluate_signed_feed(
            &feed_bytes,
            pub_key,
            Some(channel),
            current_version,
            current_build,
            store_schema,
            store_epoch,
            &effective_target_pref,
            now_secs,
        ) {
            Ok(update) => format_ffi_update_envelope(
                update,
                current_version,
                current_build,
                channel,
                &effective_target_pref,
            ),
            Err(err) => ffi_err_envelope("update_verification_failed", err),
        };
    }

    if operation != "check" && manifest_url.is_empty() {
        return json!({
            "ok": true,
            "value": {
                "status": "idle",
                "current_version": current_version,
                "current_build": current_build,
                "channel": channel,
                "target": effective_target_pref,
                "release": Value::Null
            },
            "error": Value::Null
        });
    }

    match check_for_target(manifest_url, current_version, &effective_target_pref) {
        Ok(update) => {
            let channel = update.channel.clone();
            let build = update.current_build;
            format_ffi_update_envelope(
                update,
                current_version,
                build,
                &channel,
                &effective_target_pref,
            )
        }
        Err(err) => ffi_err_envelope("update_check_failed", err),
    }
}

/// Verify a signed update feed file against a source manifest file (CLI `nola update verify-feed`).
pub(crate) fn verify_feed_files(
    src: &Path,
    feed: &Path,
    target_filter: Option<&str>,
) -> Result<Value, String> {
    let source_bytes = fs::read(src)
        .map_err(|e| format!("failed to read source '{}': {e}", src.display()))?;
    let feed_bytes = fs::read(feed)
        .map_err(|e| format!("failed to read feed '{}': {e}", feed.display()))?;
    let verified = verify_signed_feed_bytes(&source_bytes, &feed_bytes)?;
    if let Some(target) = target_filter {
        let found = verified
            .arr_any(&["targets"])
            .is_some_and(|arr| arr.iter().any(|t| t.str_any(&["target"]) == Some(target)));
        if !found {
            return Err(format!(
                "signed feed verified, but does not contain target '{target}'"
            ));
        }
    }
    Ok(verified)
}

/// Check for the latest update and download its artifact into `directory` (CLI `nola update download <abs-dir>`).
pub(crate) fn download_latest_to_dir(directory: &Path) -> Result<Value, String> {
    if !directory.is_absolute() {
        return Err("usage: nola update download <absolute-directory>".into());
    }
    let update = check_for_update("", env!("CARGO_PKG_VERSION"))?;
    let artifact = update.latest.ok_or(update.status)?;
    if artifact.kind == "store" {
        return Err(format!("Store: {}", artifact.download_url));
    }
    download_update_package_with_size(
        &artifact.download_url,
        &artifact.sha256,
        artifact.size,
        directory,
    )
}

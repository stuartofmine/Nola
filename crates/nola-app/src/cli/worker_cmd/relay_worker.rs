// SPDX-License-Identifier: AGPL-3.0-only
//! RFC-002 Hybrid Relay Transport for `nola worker`:
//! - Ordered single-relay failover (`r1 -> r2 -> r3`) with E2EE over `nola.r.{room_id}.results.{device_id}`
//! - 2-phase `AllowClient` `nola-tailcat` direct Git bundle streaming (5s timeout, 3s < 200 KB/s watchdog)
//! - Automatic lazy encrypted HTTP Blob fallback (`/blobs/{room_id}/{blob_id}` with one-time `K_blob`)

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD as BASE64_STD;
use base64::Engine as _;
use nola_types::sha256_hex;
use serde_json::{json, Value};

use crate::relay::crypto::{derive_blob_key, open_blob_bytes};
use crate::relay::local_proxy::RelayPeerSession;
use crate::relay::nats_ws::relay_ws_to_http_origin;
use crate::relay::{default_tailcat_helper_path, parse_relay_pairing_url};
use super::messages;

pub(super) struct WorkerRelayClient {
    pub(super) session: Arc<RelayPeerSession>,
    pub(super) worker_token: String,
    pub(super) tailcat_helper: Option<PathBuf>,
    pub(super) tailcat_helper_sha256: Option<String>,
}

impl WorkerRelayClient {
    pub(super) fn connect_from_uri(
        raw_uri: &str,
        tailcat_helper: Option<PathBuf>,
        tailcat_helper_sha256: Option<String>,
    ) -> Result<Self, String> {
        let pairing = parse_relay_pairing_url(raw_uri).map_err(|_| messages::pairing())?;
        if pairing.role != "worker" {
            return Err(messages::pairing().into());
        }
        let worker_token = pairing
            .worker_token
            .clone()
            .filter(|s| !s.is_empty())
            .ok_or_else(messages::pairing)?;
        let session = RelayPeerSession::connect(pairing).map_err(|_| messages::request())?;
        Ok(Self {
            session,
            worker_token,
            tailcat_helper: tailcat_helper.or_else(default_tailcat_helper_path),
            tailcat_helper_sha256,
        })
    }

    fn results_subject(&self) -> String {
        format!(
            "nola.r.{}.results.{}",
            self.session.pairing.room_id, self.session.pairing.device_id
        )
    }

    fn rpc_reply(&self, kind: &str, mut body: Value, timeout: Duration) -> Result<Value, String> {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("kind".into(), json!(kind));
            obj.insert("worker_token".into(), json!(self.worker_token));
        }
        self.session
            .request_unary(self.results_subject(), body, timeout)
            .map_err(|_| messages::request().into())
    }

    pub(super) fn rpc(&self, kind: &str, body: Value, timeout: Duration) -> Result<Value, String> {
        let reply = self.rpc_reply(kind, body, timeout)?;
        if reply.get("ok") == Some(&Value::Bool(false)) {
            return Err(messages::request().into());
        }
        Ok(reply)
    }

    pub(super) fn request_cancellable(
        &self,
        kind: &str,
        mut body: Value,
        timeout: Duration,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        body["kind"] = json!(kind);
        body["worker_token"] = json!(self.worker_token);
        self.session.request_unary_cancellable(self.results_subject(), body, timeout, cancelled)
    }

    pub(super) fn model(
        &self,
        job_id: &str,
        lease_id: &str,
        model_config: &Value,
        timeout: Duration,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        // The coordinator constructs its own prompt from its frozen snapshot.
        // A model invocation consumes this lease once and must never be retried.
        let reply = self.request_cancellable(
            "worker.model",
            json!({"job_id": job_id, "lease_id": lease_id, "model_config": model_config}),
            timeout,
            cancelled,
        )?;
        if reply["ok"] != true || reply["model"] != model_config["model"] {
            return Err("Invalid relay model reply".into());
        }
        let output = reply["output"].as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 128 * 1024)
            .ok_or("Invalid relay model output")?;
        Ok(json!({"model":reply["model"],"output":output}))
    }

    fn current_worker_os() -> &'static str {
        if cfg!(target_os = "windows") {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        }
    }

    pub(super) fn heartbeat(
        &self,
        caps: &[String],
        task_scope: &str,
        model_source: &str,
        max_slots: usize,
        busy_slots: usize,
        bots: &[crate::verify_runtime::delegation::Profile],
    ) -> Result<Value, String> {
        self.rpc(
            "worker.heartbeat",
            json!({
                "reported_os": Self::current_worker_os(),
                "capabilities": caps,
                "assignment_protocol":1,
                "shared_bots":bots,
                "command_sandbox": if cfg!(windows) && task_scope != "models" { Some("srt-win-v1") } else { None },
                "task_scope": task_scope,
                "model_source": model_source,
                "max_slots": max_slots,
                "busy_slots": busy_slots,
                "lockfile_hashes": [],
            }),
            Duration::from_secs(10),
        )
    }

    pub(super) fn pull_job(
        &self,
        slot_id: usize,
        model_source: &str,
        task_scope: &str,
    ) -> Result<Option<Value>, String> {
        let reply = self.rpc(
            "worker.pull",
            json!({
                "reported_os": Self::current_worker_os(),
                "slot_id": slot_id,
                "question_protocol": 1,
                "assignment_protocol":1,
                "model_source": model_source,
                "task_scope": task_scope,
                "lockfile_hashes": [],
            }),
            Duration::from_secs(10),
        )?;
        Ok(reply.get("job").filter(|j| !j.is_null()).cloned())
    }

    pub(super) fn renew_job(&self, job_id: &str, lease_id: &str) -> Result<Value, String> {
        self.rpc(
            "worker.renew",
            json!({
                "job_id": job_id,
                "lease_id": lease_id,
            }),
            Duration::from_secs(10),
        )
    }

    pub(super) fn upload_blob(
        &self,
        job_id: &str,
        lease_id: &str,
        name: &str,
        content_type: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        self.rpc(
            "worker.upload_blob",
            json!({
                "job_id": job_id,
                "lease_id": lease_id,
                "name": name,
                "content_type": content_type,
                "data_base64": BASE64_STD.encode(bytes),
            }),
            Duration::from_secs(30),
        )?;
        Ok(())
    }

    pub(super) fn complete_job(
        &self,
        job_id: &str,
        lease_id: &str,
        status: &str,
        exit_code: Option<i32>,
        summary: &str,
    ) -> Result<(), String> {
        let reply = self.rpc_reply(
            "worker.complete",
            json!({
                "job_id": job_id,
                "lease_id": lease_id,
                "status": status,
                "exit_code": exit_code,
                "summary": summary,
            }),
            Duration::from_secs(15),
        )?;
        if reply["ok"] == true {
            return Ok(());
        }
        // Cancellation can win between the last heartbeat and completion.
        // Confirm with the same lease. Never retry the model or its receipt.
        let code = reply["error"].as_str().and_then(|e| e.split(':').next());
        if code == Some("stale_lease")
            && self.renew_job(job_id, lease_id).is_ok_and(|v| v["cancel"] == true)
        {
            return Ok(());
        }
        Err(messages::request().into())
    }

    /// 2-phase `AllowClient` `nola-tailcat` bundle fetch with automatic lazy encrypted HTTP Blob fallback.
    pub(super) fn download_bundle_hybrid(
        &self,
        run_id: &str,
        epoch: u64,
        job_id: &str,
        lease_id: &str,
        bundle_path: &Path,
    ) -> Result<(), String> {
        // Phase 1: If nola-tailcat helper is available, launch bundle_client to get ephemeral nodekey.
        let tailcat_proc = self.tailcat_helper.as_deref().and_then(|helper| {
            start_tailcat_bundle_client(helper, self.tailcat_helper_sha256.as_deref()).ok()
        });
        let client_pubkey = tailcat_proc.as_ref().map(|(_, _, _, pk)| pk.clone());

        let claim = self.rpc(
            "worker.claim_bundle",
            json!({
                "run_id": run_id,
                "epoch": epoch,
                "job_id": job_id,
                "lease_id": lease_id,
                "tailcat_client_pubkey": client_pubkey,
            }),
            Duration::from_secs(20),
        )?;
        let bundle_lease_id = claim["bundle_lease_id"].as_str().map(ToString::to_string);
        let data_sources = claim["data_sources"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        // Phase 2: Try nola-tailcat P2P direct bundle stream first (0 bytes relay blob traffic).
        if let (Some((child, mut stdin, stdout, _)), Some(tc_src)) = (
            tailcat_proc,
            data_sources.iter().find(|s| s["type"] == "tailcat"),
        ) {
            let abs_out = if bundle_path.is_absolute() {
                bundle_path.to_path_buf()
            } else {
                std::env::current_dir()
                    .map_err(|e| e.to_string())?
                    .join(bundle_path)
            };
            let fetch_frame = json!({
                "version": 1,
                "kind": "fetch",
                "bundleFetch": {
                    "address": tc_src["addr"],
                    "runId": run_id,
                    "streamToken": tc_src["stream_token"],
                    "outputPath": abs_out.to_string_lossy(),
                    "connectTimeoutMs": tc_src["timeout_ms"].as_u64().unwrap_or(5000),
                    "minBytesPerSec": tc_src["min_bytes_per_sec"].as_u64().unwrap_or(204800),
                    "slowWindowMs": tc_src["slow_window_ms"].as_u64().unwrap_or(3000),
                }
            });
            let p2p_ok = (|| -> Result<(), String> {
                serde_json::to_writer(&mut stdin, &fetch_frame).map_err(|e| e.to_string())?;
                stdin
                    .write_all(b"\n")
                    .and_then(|_| stdin.flush())
                    .map_err(|e| e.to_string())?;
                let line = read_line_with_timeout(stdout, Duration::from_secs(60))?.0;
                let ev: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
                if ev["event"] == "fetched" {
                    Ok(())
                } else {
                    Err("tailcat bundle_fetch fallback".into())
                }
            })();
            drop(stdin);
            drop(child);
            if p2p_ok.is_ok() {
                if let Some(ref lid) = bundle_lease_id {
                    let _ = self.rpc(
                        "worker.bundle_fetched",
                        json!({ "bundle_lease_id": lid }),
                        Duration::from_secs(5),
                    );
                }
                return Ok(());
            }
        }

        // Phase 3: Automatic lazy encrypted HTTP Blob fallback on P2P timeout / < 200 KB/s degradation.
        let blob_src = data_sources
            .iter()
            .find(|s| s["type"] == "relay_blob_lazy")
            .ok_or_else(|| "no relay_blob_lazy fallback source provided".to_string())?;
        let blob_id = blob_src["blob_id"]
            .as_str()
            .filter(|id| !id.is_empty() && id.len() <= 96 &&
                id.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
            .ok_or_else(messages::blob_source)?;

        let ready = self.rpc(
            "worker.blob_request",
            json!({
                "run_id": run_id,
                "epoch": epoch,
                "job_id": job_id,
                "lease_id": lease_id,
                "blob_id": blob_id,
                "bundle_lease_id": bundle_lease_id,
            }),
            Duration::from_secs(60),
        )?;
        // The host may have failed over to any paired relay. Never send the
        // worker's bearer token to an origin chosen solely by a response.
        let http_origin = self.session.pairing.relays.iter()
            .filter_map(|relay| relay_ws_to_http_origin(relay).ok())
            .find(|origin| ready["relay_http_origin"].as_str() == Some(origin.as_str()))
            .ok_or_else(messages::blob_source)?;
        let expected_sha = ready["sha256"].as_str().unwrap_or("");
        let blob_url = format!("{http_origin}/blobs/{}/{blob_id}", self.session.pairing.room_id);
        let auth_token = self.session.auth_token()?;

        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client
            .get(&blob_url)
            .header("Authorization", format!("Bearer {auth_token}"))
            .send()
            .map_err(|_| messages::request())?;
        if !resp.status().is_success() {
            return Err(format!("relay blob download returned {}", resp.status()));
        }
        let sealed = resp.bytes().map_err(|_| messages::request())?;
        let blob_key = derive_blob_key(&self.session.session_key, blob_id)?;
        let plain = open_blob_bytes(&blob_key, &self.session.pairing.room_id, blob_id, &sealed)?;
        if !expected_sha.is_empty() && sha256_hex(&plain) != expected_sha {
            return Err("decrypted relay blob sha256 mismatch".into());
        }
        fs::write(bundle_path, &plain).map_err(|e| format!("write decrypted bundle: {e}"))?;

        // Best-effort cleanup of ephemeral encrypted blob on relay.
        let _ = client
            .delete(&blob_url)
            .header("Authorization", format!("Bearer {auth_token}"))
            .send();
        Ok(())
    }
}

// std::process::Child does not reap on drop. Claim errors, failed identity
// handshakes and blob-only replies must clean up the helper as well.
struct BundleHelper(Child);

impl Drop for BundleHelper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

type BundleClient = (BundleHelper, std::process::ChildStdin, BufReader<std::process::ChildStdout>, String);

fn read_line_with_timeout(
    mut reader: BufReader<std::process::ChildStdout>,
    timeout: Duration,
) -> Result<(String, BufReader<std::process::ChildStdout>), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("nola-tailcat-read".into())
        .spawn(move || {
            let mut line = String::new();
            let res = reader
                .by_ref()
                .take(64 * 1024)
                .read_line(&mut line)
                .map(|_| (line, reader))
                .map_err(|e| e.to_string());
            let _ = tx.send(res);
        });
    match rx.recv_timeout(timeout) {
        Ok(res) => res,
        Err(_) => Err("timed out waiting for nola-tailcat helper response".into()),
    }
}

fn start_tailcat_bundle_client(
    helper_path: &Path,
    expected_sha256: Option<&str>,
) -> Result<BundleClient, String> {
    let mut cmd = crate::web_server::verified_tailcat_command_pub(helper_path, expected_sha256)?;
    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("spawn nola-tailcat bundle_client: {e}"))?;
    let mut child = BundleHelper(child);
    let mut stdin = child.0.stdin.take().ok_or("missing bundle_client stdin")?;
    let stdout = child.0.stdout.take().ok_or("missing bundle_client stdout")?;
    let reader = BufReader::new(stdout);
    let init = json!({ "version": 1, "kind": "bundle_client" });
    serde_json::to_writer(&mut stdin, &init).map_err(|e| e.to_string())?;
    stdin
        .write_all(b"\n")
        .and_then(|_| stdin.flush())
        .map_err(|e| e.to_string())?;
    let (line, reader) = read_line_with_timeout(reader, Duration::from_secs(15))?;
    let parsed: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if parsed["event"] != "identity" {
        return Err("bundle_client identity failed".into());
    }
    let pk = parsed["clientPublicKey"]
        .as_str()
        .filter(|s| s.starts_with("nodekey:"))
        .ok_or("missing bundle_client clientPublicKey")?
        .to_string();
    Ok((child, stdin, reader, pk))
}

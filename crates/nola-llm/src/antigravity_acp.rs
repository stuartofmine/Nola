// SPDX-License-Identifier: AGPL-3.0-only
//! Official Google Antigravity ACP (`agy acp --stdio`) provider (`oh-my-pi` style).
//!
//! Strictly invokes the unmodified local `agy` binary over JSON-RPC 2.0 stdio using
//! the user's native `oauth-personal` login (`agy acp --login`). Never extracts OAuth
//! tokens, never calls private/internal cloudcode endpoints, and never spoofs headers.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use nola_types::{
    GenerationParams, HistoryMessage, ModelProtocol, ModelRouteConfig, ModelStopReason,
    ModelStreamDelta, NormalizedModelResponse, StructuredModelRequest, TokenUsage,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::adapter::{
    finalize_response, format_tail_reminders, BuiltHttpRequest, LlmError, ProtocolMediaLimits,
    ProviderWireAdapter,
};

pub const DEFAULT_AGY_ENDPOINT: &str = "agy://local";
pub const DEFAULT_AGY_MODEL: &str = "gemini-4-neon-high";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgyDiscoveredModel {
    pub model_id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgyProbeStatus {
    pub installed: bool,
    pub binary_path: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub current_model: Option<String>,
    pub models: Vec<AgyDiscoveredModel>,
    pub error: Option<String>,
}

fn real_user_home_dir() -> Option<PathBuf> {
    if let Some(real) = std::env::var_os("NOLA_REAL_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(real));
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        let s = home.to_string_lossy();
        if let Some((prefix, _)) = s.split_once("/Library/Application Support/Nola/") {
            if !prefix.is_empty() {
                return Some(PathBuf::from(prefix));
            }
        }
        return Some(PathBuf::from(home));
    }
    std::env::var_os("USERPROFILE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn apply_real_user_env(cmd: &mut Command) {
    if let Some(real_home) = real_user_home_dir() {
        cmd.env("HOME", &real_home);
        for key in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
            if let Some(val) = std::env::var_os(key) {
                if val
                    .to_string_lossy()
                    .contains("/Library/Application Support/Nola/")
                {
                    cmd.env_remove(key);
                }
            }
        }
    }
}

/// Locate the local `agy` CLI binary without shelling out.
pub fn resolve_agy_binary(endpoint_hint: Option<&str>) -> Option<PathBuf> {
    if let Some(hint) = endpoint_hint.map(str::trim).filter(|s| !s.is_empty()) {
        if !hint.starts_with("http://")
            && !hint.starts_with("https://")
            && !hint.starts_with("agy://")
        {
            let p = PathBuf::from(hint);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    if let Ok(env_bin) = std::env::var("NOLA_AGY_BIN") {
        let p = PathBuf::from(env_bin.trim());
        if p.is_file() {
            return Some(p);
        }
    }
    let probe_dir = |dir: &Path| -> Option<PathBuf> {
        #[cfg(windows)]
        {
            for name in ["agy.exe", "agy.cmd", "agy.bat", "agy"] {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            None
        }
        #[cfg(not(windows))]
        {
            let candidate = dir.join("agy");
            candidate.is_file().then_some(candidate)
        }
    };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if let Some(found) = probe_dir(&dir) {
                return Some(found);
            }
        }
    }
    let mut fallback_dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = real_user_home_dir() {
        fallback_dirs.push(home.join(".local").join("bin"));
        fallback_dirs.push(home.join(".gemini").join("antigravity-cli").join("bin"));
        fallback_dirs.push(home.join(".npm-global").join("bin"));
        fallback_dirs.push(home.join(".bun").join("bin"));
        fallback_dirs.push(home.join(".cargo").join("bin"));
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        fallback_dirs.push(PathBuf::from(appdata).join("npm"));
    }
    #[cfg(not(windows))]
    {
        fallback_dirs.push(PathBuf::from("/opt/homebrew/bin"));
        fallback_dirs.push(PathBuf::from("/usr/local/bin"));
    }
    fallback_dirs.into_iter().find_map(|d| probe_dir(&d))
}

struct AcpProcess {
    child: Child,
    stdin: ChildStdin,
    rx: mpsc::Receiver<Option<String>>,
    next_id: u64,
}

impl AcpProcess {
    fn spawn(binary: &Path) -> Result<Self, LlmError> {
        let mut cmd = Command::new(binary);
        apply_real_user_env(&mut cmd);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000);
        }
        let mut child = cmd
            .args(["acp", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| LlmError::Http(format!("failed to spawn agy acp ({}): {e}", binary.display())))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| LlmError::Http("agy acp stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| LlmError::Http("agy acp stdout unavailable".into()))?;

        let (tx, rx) = mpsc::channel::<Option<String>>();
        std::thread::spawn(move || {
            use std::io::Read;
            const MAX_ACP_LINE_BYTES: usize = 16 * 1024 * 1024;
            let mut reader = BufReader::new(stdout);
            let mut buf = String::new();
            loop {
                buf.clear();
                match reader.by_ref().take((MAX_ACP_LINE_BYTES as u64) + 1).read_line(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(None);
                        break;
                    }
                    Ok(_) if buf.len() > MAX_ACP_LINE_BYTES => {
                        let _ = tx.send(None);
                        break;
                    }
                    Ok(_) => {
                        let trimmed = buf.trim().to_string();
                        if !trimmed.is_empty() && tx.send(Some(trimmed)).is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        let _ = tx.send(None);
                        break;
                    }
                }
            }
        });

        Ok(Self {
            child,
            stdin,
            rx,
            next_id: 1,
        })
    }

    fn send_request(&mut self, method: &str, params: Value) -> Result<u64, LlmError> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let line = serde_json::to_string(&payload)
            .map_err(|e| LlmError::Wire(format!("serialize ACP request failed: {e}")))?;
        writeln!(self.stdin, "{line}")
            .and_then(|_| self.stdin.flush())
            .map_err(|e| LlmError::Http(format!("write to agy acp failed: {e}")))?;
        Ok(id)
    }

    fn send_notification(&mut self, method: &str, params: Value) {
        let payload = json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        if let Ok(line) = serde_json::to_string(&payload) {
            let _ = writeln!(self.stdin, "{line}").and_then(|_| self.stdin.flush());
        }
    }

    fn send_error_reply(&mut self, id: &Value, code: i64, message: &str) {
        let payload = json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        });
        if let Ok(line) = serde_json::to_string(&payload) {
            let _ = writeln!(self.stdin, "{line}").and_then(|_| self.stdin.flush());
        }
    }

    fn recv_line_interruptible(
        &self,
        timeout: Duration,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<Option<String>, LlmError> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(flag) = cancel {
                if flag.load(Ordering::Relaxed) {
                    return Err(LlmError::Cancelled);
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(LlmError::Http("agy acp timed out waiting for response".into()));
            }
            let slice = (deadline - now).min(Duration::from_millis(80));
            match self.rx.recv_timeout(slice) {
                Ok(line) => return Ok(line),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
            }
        }
    }

    fn wait_response(
        &mut self,
        expected_id: u64,
        timeout: Duration,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<Value, LlmError> {
        loop {
            let Some(line) = self.recv_line_interruptible(timeout, cancel)? else {
                return Err(LlmError::Http("agy acp exited unexpectedly".into()));
            };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("id").and_then(Value::as_u64) == Some(expected_id) {
                if let Some(err) = msg.get("error") {
                    let text = err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("agy acp returned an error");
                    return Err(LlmError::Wire(format!("agy acp error: {text}")));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
            // Reject any unsolicited server-to-client request cleanly so agy never blocks.
            if msg.get("method").is_some() && msg.get("id").is_some() {
                if let Some(id) = msg.get("id") {
                    self.send_error_reply(id, -32601, "Method not handled by Nola LLM bridge");
                }
            }
        }
    }

    fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for AcpProcess {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Probe local `agy acp` installation and discover all live available models (zero prompt cost).
pub fn discover_agy_models(endpoint_hint: Option<&str>) -> AgyProbeStatus {
    let Some(bin) = resolve_agy_binary(endpoint_hint) else {
        return AgyProbeStatus {
            installed: false,
            binary_path: None,
            server_name: None,
            server_version: None,
            current_model: None,
            models: Vec::new(),
            error: Some(
                "Antigravity CLI (`agy`) not found in PATH or ~/.local/bin/agy. Install Antigravity CLI and run `agy acp --login`."
                    .into(),
            ),
        };
    };

    let bin_str = bin.display().to_string();
    let mut proc = match AcpProcess::spawn(&bin) {
        Ok(p) => p,
        Err(e) => {
            return AgyProbeStatus {
                installed: true,
                binary_path: Some(bin_str),
                server_name: None,
                server_version: None,
                current_model: None,
                models: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let init_id = match proc.send_request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientInfo": { "name": "nola", "version": env!("CARGO_PKG_VERSION") }
        }),
    ) {
        Ok(id) => id,
        Err(e) => {
            return AgyProbeStatus {
                installed: true,
                binary_path: Some(bin_str),
                server_name: None,
                server_version: None,
                current_model: None,
                models: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let init_res = match proc.wait_response(init_id, Duration::from_secs(12), None) {
        Ok(v) => v,
        Err(e) => {
            return AgyProbeStatus {
                installed: true,
                binary_path: Some(bin_str),
                server_name: None,
                server_version: None,
                current_model: None,
                models: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let server_name = init_res
        .pointer("/agentInfo/name")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let server_version = init_res
        .pointer("/agentInfo/version")
        .and_then(Value::as_str)
        .map(ToString::to_string);

    let cwd = std::env::temp_dir().display().to_string();
    let sess_id = match proc.send_request("session/new", json!({ "cwd": cwd, "mcpServers": [] })) {
        Ok(id) => id,
        Err(e) => {
            return AgyProbeStatus {
                installed: true,
                binary_path: Some(bin_str),
                server_name,
                server_version,
                current_model: None,
                models: Vec::new(),
                error: Some(e.to_string()),
            };
        }
    };

    let sess_res = match proc.wait_response(sess_id, Duration::from_secs(15), None) {
        Ok(v) => v,
        Err(e) => {
            return AgyProbeStatus {
                installed: true,
                binary_path: Some(bin_str),
                server_name,
                server_version,
                current_model: None,
                models: Vec::new(),
                error: Some(format!(
                    "Antigravity session failed ({e}). Run `agy acp --login` to authenticate."
                )),
            };
        }
    };

    let current_model = sess_res
        .pointer("/models/currentModelId")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let models = sess_res
        .pointer("/models/availableModels")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let model_id = item.get("modelId")?.as_str()?.trim();
                    if model_id.is_empty() {
                        return None;
                    }
                    let display_name = item
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(model_id);
                    Some(AgyDiscoveredModel {
                        model_id: model_id.to_string(),
                        display_name: display_name.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    AgyProbeStatus {
        installed: true,
        binary_path: Some(bin_str),
        server_name,
        server_version,
        current_model,
        models,
        error: None,
    }
}

/// Build the system-prompt append text and ACP prompt items from a `StructuredModelRequest`.
fn build_acp_payload(req: &StructuredModelRequest) -> (String, Vec<Value>) {
    let mut sys_parts: Vec<String> = req
        .frozen_system_prefix
        .iter()
        .map(|b| b.text.trim())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect();

    if !req.prefix_stable_tools.is_empty() {
        let mut tool_lines = vec![
            "Nola Host Tools: You are acting as Nola's model backend. Do NOT invoke internal IDE/Antigravity tools; if you need a Nola host tool, emit a fenced tool call block in the exact format:\n```tool_call\n{\"name\": \"<tool_name>\", \"arguments\": {...}}\n```\nAvailable Nola tools:".to_string(),
        ];
        for tool in &req.prefix_stable_tools {
            let params = serde_json::to_string(&tool.parameters).unwrap_or_else(|_| "{}".into());
            tool_lines.push(format!("- {}: {} | schema: {}", tool.name, tool.description, params));
        }
        sys_parts.push(tool_lines.join("\n"));
    }

    if let Some(schema) = &req.json_schema {
        if let Ok(s) = serde_json::to_string(schema) {
            sys_parts.push(format!("Respond with valid JSON matching this schema:\n{s}"));
        }
    }

    let system_append = sys_parts.join("\n\n");

    // Serialize conversation history cleanly into ACP prompt blocks
    let mut prompt_blocks: Vec<Value> = Vec::new();
    let mut transcript_lines: Vec<String> = Vec::new();

    for msg in &req.history {
        match msg {
            HistoryMessage::User { content, media } => {
                transcript_lines.push(format!("User: {content}"));
                for m in media {
                    if m.mime_type.starts_with("image/") {
                        prompt_blocks.push(json!({
                            "type": "image",
                            "data": m.bytes_base64,
                            "mimeType": m.mime_type,
                        }));
                    }
                }
            }
            HistoryMessage::Assistant {
                content,
                tool_calls,
                ..
            } => {
                let mut text = content.clone();
                for tc in tool_calls {
                    let args = serde_json::to_string(&tc.arguments).unwrap_or_else(|_| "{}".into());
                    text.push_str(&format!(
                        "\n[ToolCall {} ({})]: {}",
                        tc.name, tc.call_id, args
                    ));
                }
                if !text.trim().is_empty() {
                    transcript_lines.push(format!("Assistant: {text}"));
                }
            }
            HistoryMessage::Tool {
                call_id,
                tool_name,
                payload,
                is_error,
                ..
            } => {
                let body = payload.to_model_value();
                let status = if *is_error { "ERROR" } else { "OK" };
                transcript_lines.push(format!(
                    "ToolResult [{tool_name} #{call_id} {status}]:\n{body}"
                ));
            }
        }
    }

    if let Some(reminders) = format_tail_reminders(&req.ephemeral_tail_reminders) {
        transcript_lines.push(reminders);
    }

    let combined_text = transcript_lines.join("\n\n");
    let mut items = vec![json!({ "type": "text", "text": combined_text })];
    items.extend(prompt_blocks);
    (system_append, items)
}

/// Execute a single completion turn through the official local `agy acp --stdio` binary.
pub fn complete_antigravity_acp(
    route: &ModelRouteConfig,
    req: &StructuredModelRequest,
    cancel: Option<&Arc<AtomicBool>>,
    on_delta: &mut dyn FnMut(ModelStreamDelta),
) -> Result<NormalizedModelResponse, LlmError> {
    let bin = resolve_agy_binary(Some(&route.endpoint)).ok_or_else(|| {
        LlmError::Wire(
            "Antigravity CLI (`agy`) not found. Install Antigravity CLI and authenticate via `agy acp --login`."
                .into(),
        )
    })?;

    let mut proc = AcpProcess::spawn(&bin)?;

    // 1. initialize
    let init_id = proc.send_request(
        "initialize",
        json!({
            "protocolVersion": 1,
            "clientInfo": { "name": "nola", "version": env!("CARGO_PKG_VERSION") }
        }),
    )?;
    let _ = proc.wait_response(init_id, Duration::from_secs(15), cancel)?;

    // 2. session/new
    let (system_append, prompt_items) = build_acp_payload(req);
    let cwd = std::env::temp_dir().display().to_string();
    let mut new_params = json!({
        "cwd": cwd,
        "mcpServers": []
    });
    if !system_append.is_empty() {
        new_params["_meta"] = json!({
            "antigravity": {
                "systemPrompt": {
                    "append": system_append
                }
            }
        });
    }
    let sess_req_id = proc.send_request("session/new", new_params)?;
    let sess_res = proc.wait_response(sess_req_id, Duration::from_secs(20), cancel)?;
    let session_id = sess_res
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| LlmError::Wire("agy acp session/new missing sessionId".into()))?
        .to_string();

    // 3. session/set_model (when route.model is specified)
    let requested_model = route.model.trim();
    if !requested_model.is_empty() {
        let set_id = proc.send_request(
            "session/set_model",
            json!({
                "sessionId": session_id,
                "modelId": requested_model
            }),
        )?;
        // Best-effort: if modelId is unrecognized, surface a clear error.
        let _ = proc.wait_response(set_id, Duration::from_secs(10), cancel)?;
    }

    // 4. session/prompt + stream session/update notifications
    let prompt_id = proc.send_request(
        "session/prompt",
        json!({
            "sessionId": session_id,
            "prompt": prompt_items
        }),
    )?;

    let mut full_text = String::new();
    let mut full_reasoning = String::new();
    let mut usage = TokenUsage::default();
    let mut stop_reason = ModelStopReason::Stop;

    loop {
        let line_opt = match proc.recv_line_interruptible(Duration::from_secs(300), cancel) {
            Ok(v) => v,
            Err(LlmError::Cancelled) => {
                proc.send_notification("session/cancel", json!({ "sessionId": session_id }));
                return Err(LlmError::Cancelled);
            }
            Err(e) => return Err(e),
        };
        let Some(line) = line_opt else {
            if !full_text.is_empty() || !full_reasoning.is_empty() {
                break;
            }
            return Err(LlmError::Http("agy acp closed stdout before turn completed".into()));
        };

        let Ok(msg) = serde_json::from_str::<Value>(&line) else {
            continue;
        };

        // Check final response for prompt_id
        if msg.get("id").and_then(Value::as_u64) == Some(prompt_id) {
            if let Some(err) = msg.get("error") {
                let text = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("agy acp prompt failed");
                return Err(LlmError::Wire(format!("agy acp error: {text}")));
            }
            if let Some(res) = msg.get("result") {
                stop_reason = match res.get("stopReason").and_then(Value::as_str) {
                    Some("max_tokens") => ModelStopReason::OutputLimit,
                    Some("refusal") => ModelStopReason::ContentFilter,
                    _ => ModelStopReason::Stop,
                };
                if let Some(u) = res.get("usage") {
                    usage.input_tokens = u.get("inputTokens").and_then(Value::as_u64).unwrap_or(0);
                    usage.output_tokens = u.get("outputTokens").and_then(Value::as_u64).unwrap_or(0);
                    usage.cache_read_tokens = u.get("cachedReadTokens").and_then(Value::as_u64).unwrap_or(0);
                    usage.cache_write_tokens = u.get("cachedWriteTokens").and_then(Value::as_u64).unwrap_or(0);
                    usage.reasoning_tokens = u.get("thoughtTokens").and_then(Value::as_u64).unwrap_or(0);
                    usage.usage_reported = true;
                }
            }
            break;
        }

        // Handle unsolicited server-to-client requests (e.g. session/request_permission)
        if let (Some(req_id), Some(method)) = (msg.get("id"), msg.get("method").and_then(Value::as_str)) {
            if method == "session/request_permission" {
                let cancel_opt = msg
                    .pointer("/params/options")
                    .and_then(Value::as_array)
                    .and_then(|opts| {
                        opts.iter()
                            .find(|o| {
                                matches!(
                                    o.get("kind").and_then(Value::as_str),
                                    Some("reject_once") | Some("reject_always")
                                )
                            })
                            .and_then(|o| o.get("optionId").and_then(Value::as_str))
                    });
                let reply = if let Some(opt_id) = cancel_opt {
                    json!({ "jsonrpc": "2.0", "id": req_id, "result": { "outcome": { "outcome": "selected", "optionId": opt_id } } })
                } else {
                    json!({ "jsonrpc": "2.0", "id": req_id, "result": { "outcome": { "outcome": "cancelled" } } })
                };
                if let Ok(s) = serde_json::to_string(&reply) {
                    let _ = writeln!(proc.stdin, "{s}").and_then(|_| proc.stdin.flush());
                }
            } else {
                proc.send_error_reply(req_id, -32601, "Method not supported");
            }
            continue;
        }

        // Handle streaming session/update notifications
        if msg.get("method").and_then(Value::as_str) == Some("session/update") {
            let Some(update) = msg.pointer("/params/update") else { continue };
            match update.get("sessionUpdate").and_then(Value::as_str) {
                Some("agent_message_chunk") => {
                    if let Some(chunk) = update.pointer("/content/text").and_then(Value::as_str) {
                        if !chunk.is_empty() {
                            full_text.push_str(chunk);
                            on_delta(ModelStreamDelta::Text(chunk.to_string()));
                        }
                    }
                }
                Some("agent_thought_chunk") => {
                    if let Some(chunk) = update.pointer("/content/text").and_then(Value::as_str) {
                        if !chunk.is_empty() {
                            full_reasoning.push_str(chunk);
                            on_delta(ModelStreamDelta::Reasoning(chunk.to_string()));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let reasoning_opt = if full_reasoning.is_empty() {
        None
    } else {
        Some(full_reasoning)
    };
    let resp = finalize_response(
        Some(session_id),
        Some(if requested_model.is_empty() {
            DEFAULT_AGY_MODEL.to_string()
        } else {
            requested_model.to_string()
        }),
        full_text,
        reasoning_opt,
        Vec::new(),
        stop_reason,
        usage,
        None,
    );
    Ok(resp)
}

/// Wire adapter stub for exhaustive `ModelProtocol::AntigravityAcp` dispatch.
/// Actual execution uses stdio JSON-RPC in `LlmClient` via `complete_antigravity_acp`.
pub struct AntigravityAcpAdapter;

impl ProviderWireAdapter for AntigravityAcpAdapter {
    fn protocol(&self) -> ModelProtocol {
        ModelProtocol::AntigravityAcp
    }

    fn media_limits(&self) -> ProtocolMediaLimits {
        ProtocolMediaLimits {
            max_bytes_per_item: 20 * 1024 * 1024,
            max_items_per_request: 10,
            supports_audio: false,
            supports_video: false,
        }
    }

    fn build_request(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        self.build_request_with_params(route, req, &GenerationParams::default(), stream)
    }

    fn build_request_with_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _params: &GenerationParams,
        _stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        let (system_append, prompt_items) = build_acp_payload(req);
        Ok(BuiltHttpRequest {
            url: if route.endpoint.trim().is_empty() {
                DEFAULT_AGY_ENDPOINT.into()
            } else {
                route.endpoint.clone()
            },
            headers: BTreeMap::new(),
            body: json!({
                "protocol": "antigravity_acp",
                "model": route.model,
                "systemPromptAppend": system_append,
                "prompt": prompt_items,
            }),
        })
    }

    fn decode_response(
        &self,
        route: &ModelRouteConfig,
        body: &Value,
    ) -> Result<NormalizedModelResponse, LlmError> {
        let text = body
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Ok(finalize_response(
            None,
            Some(route.model.clone()),
            text,
            None,
            Vec::new(),
            ModelStopReason::Stop,
            TokenUsage::default(),
            None,
        ))
    }

    fn parse_sse_stream_cancellable(
        &self,
        _route: &ModelRouteConfig,
        _reader: &mut dyn BufRead,
        _cancel: Option<Arc<AtomicBool>>,
        _on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        Err(LlmError::Wire(
            "antigravity_acp uses stdio JSON-RPC, not HTTP SSE".into(),
        ))
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Pending human-in-the-loop approvals, questions, device-tool callbacks, and streaming channel reader.

use crate::json_args::JsonValueExt;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use nola_engine::{InteractionHub, ConversationRuntime, PendingInteractionView};
use nola_tools::{ToolContext, ToolHandler};
use nola_types::{new_id, now_ms, ToolExecutionResult, ToolSpec};
use serde_json::{json, Value};

use crate::web_api::ms_to_rfc3339;

use super::auth::{encode_sse_frame, generate_hex_token_32};

const DEFAULT_SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
const SSE_KEEPALIVE_FRAME: &[u8] = b": keepalive\n\n";

pub(super) struct ChannelReader {
    pub(super) rx: mpsc::Receiver<Vec<u8>>,
    pub(super) buf: Vec<u8>,
    pub(super) pos: usize,
    pub(super) cancel: Option<Arc<AtomicBool>>,
    pub(super) finished_eof: bool,
    pub(super) keepalive_interval: Option<Duration>,
}

impl ChannelReader {
    pub(super) fn new(rx: mpsc::Receiver<Vec<u8>>) -> Self {
        Self {
            rx,
            buf: Vec::new(),
            pos: 0,
            cancel: None,
            finished_eof: false,
            keepalive_interval: Some(DEFAULT_SSE_KEEPALIVE_INTERVAL),
        }
    }

    /// Disable `: keepalive\n\n` injection for raw byte passthrough (e.g. gateway SSE proxy),
    /// preventing synthetic comment frames from splicing mid-JSON-chunk across TCP boundaries.
    pub(super) fn without_keepalive(mut self) -> Self {
        self.keepalive_interval = None;
        self
    }

    /// A resumable client can observe a Host-owned turn after reconnecting. Its explicit
    /// stop request still addresses the cancellation flag held by the Host.
    pub(super) fn for_chat(
        rx: mpsc::Receiver<Vec<u8>>,
        cancel: Arc<AtomicBool>,
        resumable: bool,
    ) -> Self {
        if resumable {
            Self::new(rx)
        } else {
            Self::with_cancel(rx, cancel)
        }
    }

    pub(super) fn with_cancel(rx: mpsc::Receiver<Vec<u8>>, cancel: Arc<AtomicBool>) -> Self {
        Self {
            rx,
            buf: Vec::new(),
            pos: 0,
            cancel: Some(cancel),
            finished_eof: false,
            keepalive_interval: Some(DEFAULT_SSE_KEEPALIVE_INTERVAL),
        }
    }

}

impl Drop for ChannelReader {
    fn drop(&mut self) {
        if !self.finished_eof {
            if let Some(ref c) = self.cancel {
                c.store(true, Ordering::SeqCst);
            }
        }
    }
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        while self.pos >= self.buf.len() {
            if self.finished_eof {
                return Ok(0);
            }
            match self.keepalive_interval {
                Some(interval) => match self.rx.recv_timeout(interval) {
                    Ok(chunk) if chunk.is_empty() => continue,
                    Ok(chunk) => {
                        // Conversation-owned callbacks can outlive the response that installed them.
                        self.finished_eof = chunk == b"data: [DONE]\n\n";
                        self.buf = chunk;
                        self.pos = 0;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // Periodic SSE comment keepalive forces socket write probes so
                        // disconnected clients trigger Drop -> cancel within seconds instead
                        // of locking the conversation in 409 conversation_busy for minutes.
                        self.buf = SSE_KEEPALIVE_FRAME.to_vec();
                        self.pos = 0;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        self.finished_eof = true;
                        return Ok(0);
                    }
                },
                None => match self.rx.recv() {
                    Ok(chunk) if chunk.is_empty() => continue,
                    Ok(chunk) => {
                        self.buf = chunk;
                        self.pos = 0;
                    }
                    Err(_) => {
                        self.finished_eof = true;
                        return Ok(0);
                    }
                },
            }
        }
        let avail = &self.buf[self.pos..];
        let n = avail.len().min(out.len());
        out[..n].copy_from_slice(&avail[..n]);
        self.pos += n;
        Ok(n)
    }
}

/// Derive all three fields from one queue snapshot, even when a reply races a poll.
pub(super) fn pending_prompts(items: &[PendingInteractionView]) -> (bool, Value, Value) {
    let permission = items.iter()
        .find_map(|item| match item {
            PendingInteractionView::Approval {
                request_id,
                tool_name,
                reason,
                risk_level,
                target_preview,
                suggested_prefix,
                allow_session_grant,
                title,
                explanation,
                arguments,
                ..
            } => Some(json!({
                "requestId": request_id,
                "request_id": request_id,
                "risk_level": risk_level, "target_preview": target_preview,
                "suggested_prefix": suggested_prefix,
                "allow_session_grant": allow_session_grant,
                "supports_intervention": false,
                "safe_review_text": nola_engine::approval_review_text(&tool_name, &arguments),
                "tool": tool_name,
                "reason": reason, "title": title, "explanation": explanation,
                "arguments": arguments
            })),
            _ => None,
        }).unwrap_or(Value::Null);
    let question = items.iter()
        .find_map(|item| match item {
            PendingInteractionView::UserQuestion {
                request_id,
                question,
                options,
                ..
            } => Some(json!({
                "requestId": request_id,
                "request_id": request_id,
                "question": question,
                "options": options
            })),
            _ => None,
        }).unwrap_or(Value::Null);
    (!items.is_empty(), permission, question)
}

pub(super) fn pending_permissions_list(
    runtime: &ConversationRuntime,
    conv_id: &str,
    run: &str,
    host: &str,
    client: &str,
    locale: crate::tui::i18n::TuiLocale,
) -> Vec<Value> {
    let mut items = runtime.interactions().pending_for_conversation(conv_id);
    crate::approval_words::describe_waiting(&mut items, locale);
    items
        .into_iter()
        .filter_map(|item| match item {
            PendingInteractionView::Approval {
                request_id,
                tool_name,
                target_key,
                reason,
                title,
                explanation,
                risk_level,
                target_preview,
                suggested_prefix,
                allow_session_grant,
                arguments,
                expires_at_ms,
                ..
            } => Some(json!({
                // The phones read these rows with the reader of their live stream, which goes by the type.
                "type": "permission_request",
                "request_id": request_id, "id": request_id, "nonce": request_id,
                "session_id": conv_id, "canonical_run_id": run,
                "host_id": host, "client_id": client, "expires_at": expires_at_ms / 1000,
                "protocol_version": 1, "permission_instructions": [], "allow_conversation": allow_session_grant,
                "risk_level": risk_level, "target_preview": target_preview,
                "suggested_prefix": suggested_prefix,
                "allow_session_grant": allow_session_grant,
                "supports_intervention": false, "safe_review_text": nola_engine::approval_review_text(&tool_name, &arguments),
                "tool": tool_name, "tool_name": tool_name,
                "title": title, "explanation": explanation,
                "reason": reason, "match": target_key,
                "arguments": arguments, "args": arguments
            })),
            _ => None,
        })
        .take(16)
        .collect()
}

/// Hybrid device-tool proxy registered on a turn when a mobile/desktop client declares
/// client-executed tools. Emits SSE `device_tool_request` and awaits REST callback resolution.
pub(super) struct DeviceToolProxy {
    pub(super) spec: ToolSpec,
    pub(super) conversation_id: String,
    pub(super) run_id: Option<String>,
    pub(super) host_id: String,
    pub(super) client_id: String,
    pub(super) capability: String,
    pub(super) tx: mpsc::SyncSender<Vec<u8>>,
    pub(super) pending: Arc<InteractionHub>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(super) crypto_tok: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_device_tool_request_frame(
    req_id: &str,
    conversation_id: &str,
    host_id: &str,
    client_id: &str,
    tool_name: &str,
    capability: &str,
    arguments: &Value,
    nonce: &str,
    expires_at_ms: i64,
) -> Value {
    let args_obj = if arguments.is_object() {
        arguments.clone()
    } else {
        json!({})
    };
    json!({
        "type": "device_tool_request",
        "id": req_id,
        "request_id": req_id,
        "call_id": req_id,
        "conversation_id": conversation_id,
        "session_id": conversation_id,
        "host_id": host_id,
        "client_id": client_id,
        "tool_name": tool_name,
        "tool": tool_name,
        "capability": capability,
        "arguments": args_obj,
        "args": args_obj,
        "nonce": nonce,
        "expires_at": expires_at_ms,
        "expires_at_iso": ms_to_rfc3339(expires_at_ms),
        "protocol_version": 1,
        "trace": {
            "type": "device_tool_request",
            "id": req_id,
            "request_id": req_id,
            "tool_name": tool_name,
            "session_id": conversation_id
        }
    })
}

pub(super) fn device_tool_callback_is_ok(payload: &Value) -> bool {
    payload.bool_any(&["ok"])
        .unwrap_or_else(|| match payload.get("error") {
            Some(Value::Bool(b)) => !b,
            Some(Value::Null) | None => true,
            Some(Value::String(s)) => s.trim().is_empty(),
            Some(_) => false,
        })
}

impl ToolHandler for DeviceToolProxy {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let req_id = new_id();
        let nonce = generate_hex_token_32();
        let expires_at_ms = now_ms().saturating_add(120_000);
        let rx = self.pending.register_device_tool_for_run(
            req_id.clone(),
            self.conversation_id.clone(),
            self.run_id.clone(),
            self.spec.schema.name.clone(),
            self.capability.clone(),
            args.clone(),
            Some(self.client_id.clone()),
            Some(expires_at_ms),
        );
        let frame = build_device_tool_request_frame(
            &req_id,
            &self.conversation_id,
            &self.host_id,
            &self.client_id,
            &self.spec.schema.name,
            &self.capability,
            &args,
            &nonce,
            expires_at_ms,
        );
        let _ = self
            .tx
            .try_send(encode_sse_frame(&frame, self.crypto_tok.as_deref()));

        let deadline = Instant::now() + Duration::from_secs(120);
        let resolved = loop {
            if self.cancel.load(Ordering::SeqCst) {
                break None;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(val) => break Some(val),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline {
                        break None;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
            }
        };
        self.pending
            .remove_interaction(&self.conversation_id, &req_id);
        match resolved {
            Some(payload) => {
                let is_ok = device_tool_callback_is_ok(&payload);
                if is_ok {
                    let result_val = payload
                        .get("result")
                        .or_else(|| payload.get("output"))
                        .or_else(|| payload.get("payload"))
                        .cloned()
                        .unwrap_or(payload);
                    let summary = result_val
                        .as_str()
                        .map(|s| s.chars().take(240).collect::<String>())
                        .unwrap_or_else(|| {
                            format!("Device tool '{}' completed", self.spec.schema.name)
                        });
                    ToolExecutionResult::ok_structured(result_val, summary)
                } else {
                    let msg = payload.str_any(&["error"])
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| {
                            payload.str_any(&["output"])
                                .filter(|s| !s.trim().is_empty())
                        })
                        .unwrap_or("device tool execution failed");
                    ToolExecutionResult::err_structured("device_tool_error", msg, None)
                }
            }
            None => ToolExecutionResult::err_structured(
                "device_tool_timeout",
                format!(
                    "device tool '{}' timed out or was cancelled waiting for client callback",
                    self.spec.schema.name
                ),
                None,
            ),
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Pending human-in-the-loop approvals, questions, device-tool callbacks, and streaming channel reader.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use nola_engine::{ConversationRuntime, PendingInteractionView};
use serde_json::{json, Value};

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

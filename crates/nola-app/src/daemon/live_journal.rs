// SPDX-License-Identifier: AGPL-3.0-only
//! Unified live canonical assistant journal publisher shared by both
//! CLI/macOS Host (`cli.rs`) and Paired HTTP/SSE Host (`web_server/paired.rs`).
//!
//! Single source of truth for incremental `reasoning`, `tool`, `text`,
//! deliverable `attachment`, and `error` journal part publication, `StreamReset`
//! handling, and `assistant_journal_committed_v1` / `assistant_run_terminal_committed_v1`
//! SSE/JSONL notification frames.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nola_engine::AgentEvent;
use nola_store::Store;
use serde_json::{json, Value};

use super::{build_and_store_terminal_seal, publish_journal_part};

/// Outcome of finalizing open journal parts prior to terminal sealing.
pub(crate) struct LiveJournalFinishParts {
    pub(crate) final_text_part_id: String,
    pub(crate) latest_cursor: Value,
    pub(crate) committed_frame: Option<Value>,
}

/// Keep arguments only until the result is published. The start and result
/// replace the same journal part and retain its ordering and start time.
struct LiveTool {
    ordinal: u64,
    name: String,
    arguments: Value,
    title: String,
    started_at_ms: i64,
}

impl LiveTool {
    fn new(ordinal: u64, name: &str, arguments: Value) -> Self {
        Self {
            ordinal,
            title: format_tool_display_title(name, &arguments),
            name: name.to_owned(),
            arguments,
            started_at_ms: nola_types::now_ms(),
        }
    }

    fn publish(
        &self, store: &Store, run: &mut Value, id: &str, state: &str,
        mut resources: Vec<Value>, artifacts: Vec<Value>, result: Option<(&str, bool)>,
    ) -> Value {
        let meta = nola_types::tool_presentation_meta(&self.name);
        if state == "running" {
            resources = extract_initial_tool_resources(&self.name, &self.arguments);
        }
        let mut data = json!({
            "tool_call_id": id,
            "capability_id": self.name,
            "state": state,
            "started_at_ms": self.started_at_ms.to_string(),
            "execution_source": {"kind": "model"},
            "title": {"kind": "inline", "value": self.title},
            "origin": {"kind": "builtin"},
            "artifacts": "tool_artifacts",
            "affected_resources": {"kind": "inline", "value": resources},
            "display_category": {"kind": "inline", "value": meta.display_category},
            "is_plumbing": {"kind": "inline", "value": meta.is_plumbing},
            "execution_stage": {"kind": "inline", "value": nola_types::classify_tool_execution_stage(&self.name, &self.arguments)}
        });
        if state != "running" {
            data["finished_at_ms"] = json!(nola_types::now_ms().max(self.started_at_ms).to_string());
        }
        let mut bodies = vec![("tool_input", json!({"protocol_version": 1, "value": self.arguments}).to_string())];
        if let Some((summary, is_error)) = result {
            if !summary.is_empty() {
                data["summary"] = json!({"kind": "inline", "value": summary});
            }
            bodies.push(("tool_output", json!({
                "protocol_version": 1, "value": {"summary": summary, "is_error": is_error}
            }).to_string()));
            bodies.push(("tool_output_text", summary.to_owned()));
        }
        bodies.push(("tool_artifacts", json!({"protocol_version": 1, "artifacts": artifacts}).to_string()));
        publish_journal_part(store, run, &format!("tool:{id}"), self.ordinal, "tool", data, &bodies)
    }
}

/// Authoritative incremental journal publisher for a single assistant turn.
pub(crate) struct LiveJournalPublisher {
    pub(crate) run_state: Value,
    source_host_id: String,
    workspace: Option<PathBuf>,
    next_ordinal: u64,
    text_seq: u64,
    reasoning_seq: u64,
    compaction_seq: u64,
    attempt_parts: Vec<(String, u64, bool)>,
    active_text_part: Option<(String, u64, String)>,
    active_reasoning_part: Option<(String, u64, String)>,
    pending_text_indent: String,
    pending_reasoning_indent: String,
    last_published_text_part_id: Option<String>,
    published_any_reasoning_part: bool,
    published_any_text_part: bool,
    last_text_publish: Instant,
    last_reasoning_publish: Instant,
    text_throttle: Duration,
    reasoning_throttle: Duration,
    open_tools: HashMap<String, LiveTool>,
    finished_tools: HashSet<String>,
    ui_surface_ordinals: HashMap<String, u64>,
    bash_ws_snapshots: HashMap<String, HashMap<PathBuf, (u64, SystemTime)>>,
    generated_deliverables: Vec<(PathBuf, String)>,
}

impl LiveJournalPublisher {
    pub(crate) fn new(
        run_state: Value,
        source_host_id: String,
        starting_ordinal: u64,
        workspace: Option<PathBuf>,
    ) -> Self {
        let now = Instant::now();
        let past = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        Self {
            run_state,
            source_host_id,
            workspace,
            next_ordinal: starting_ordinal,
            text_seq: 0,
            reasoning_seq: 0,
            compaction_seq: 0,
            attempt_parts: Vec::new(),
            active_text_part: None,
            active_reasoning_part: None,
            pending_text_indent: String::new(),
            pending_reasoning_indent: String::new(),
            last_published_text_part_id: None,
            published_any_reasoning_part: false,
            published_any_text_part: false,
            last_text_publish: past,
            last_reasoning_publish: past,
            text_throttle: Duration::from_millis(80),
            reasoning_throttle: Duration::from_millis(120),
            open_tools: HashMap::new(),
            finished_tools: HashSet::new(),
            ui_surface_ordinals: HashMap::new(),
            bash_ws_snapshots: HashMap::new(),
            generated_deliverables: Vec::new(),
        }
    }

    fn alloc_ordinal(&mut self) -> u64 {
        let ord = self.next_ordinal;
        self.next_ordinal += 1;
        ord
    }

    fn conv_id(&self) -> String {
        self.run_state["conversation_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn run_id(&self) -> String {
        self.run_state["run_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    fn assistant_id(&self) -> String {
        self.run_state["assistant_message_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    }

    pub(crate) fn committed_frame(&self, cursor: Value) -> Value {
        json!({
            "type": "assistant_journal_committed_v1",
            "session_id": self.conv_id(),
            "source_host_id": self.source_host_id,
            "through": cursor
        })
    }

    /// "through" is a cumulative cursor. Sealing a part and opening its
    /// successor in the same event should wake readers once, after both
    /// commits. Readers still fetch every revision in order from the journal.
    fn notify_through(&self, frames: &mut Vec<Value>, cursor: Value) {
        if let Some(frame) = frames.last_mut() {
            if !cursor.is_null() && !frame["through"].is_null() {
                frame["through"] = cursor;
                return;
            }
        }
        frames.push(self.committed_frame(cursor));
    }

    pub(crate) fn terminal_frame(&self, seal: &Value) -> Option<Value> {
        if self.source_host_id.is_empty() {
            return None;
        }
        Some(json!({
            "type": "assistant_run_terminal_committed_v1",
            "session_id": self.conv_id(),
            "source_host_id": self.source_host_id,
            "run_id": self.run_id(),
            "seal_digest": seal["seal_digest"]
        }))
    }

    /// Incrementally publish canonical journal parts for a live `AgentEvent` and
    /// return any `assistant_journal_committed_v1` notification frames to emit.
    pub(crate) fn on_agent_event(&mut self, store: &Store, ev: &AgentEvent) -> Vec<Value> {
        let mut frames = Vec::new();
        // An empty/whitespace-only first chunk is not a phase change. Keep
        // indentation for the first real line without sealing the other part.
        match ev {
            AgentEvent::TextDelta { delta } if self.active_text_part.is_none() && delta.trim().is_empty() => {
                self.pending_text_indent.push_str(delta);
                return frames;
            }
            AgentEvent::ReasoningDelta { delta } if self.active_reasoning_part.is_none() && delta.trim().is_empty() => {
                self.pending_reasoning_indent.push_str(delta);
                return frames;
            }
            AgentEvent::StreamReset | AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. } => {
                self.pending_text_indent.clear();
                self.pending_reasoning_indent.clear();
            }
            _ => {}
        }
        let assistant_id = self.assistant_id();
        match ev {
            AgentEvent::StreamReset => {
                match super::run_journal::reset_stream_parts(
                    store, &mut self.run_state, &self.attempt_parts, None,
                ) {
                    Ok(cursors) => {
                        if let Some(cursor) = cursors.into_iter().last() {
                            self.notify_through(&mut frames, cursor);
                        }
                    }
                    Err(error) => eprintln!("Failed to reset assistant journal: {error}"),
                }
                self.attempt_parts.clear();
                self.active_text_part = None;
                self.active_reasoning_part = None;
            }
            AgentEvent::ReasoningDelta { delta } if !delta.is_empty() => {
                if let Some((t_pid, t_ord, t_text)) = self.active_text_part.take() {
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &t_pid,
                        t_ord,
                        "text",
                        json!({"visibility": "public", "is_final": true}),
                        &[("markdown", t_text)],
                    );
                    self.last_published_text_part_id = Some(t_pid);
                    self.notify_through(&mut frames, cursor);
                }
                let is_first = self.active_reasoning_part.is_none();
                if is_first {
                    let pid = if self.reasoning_seq == 0 && self.next_ordinal > 0 {
                        format!("{assistant_id}:reasoning")
                    } else {
                        format!("{assistant_id}:reasoning:{}", self.reasoning_seq)
                    };
                    self.reasoning_seq += 1;
                    let ord = self.alloc_ordinal();
                    self.attempt_parts.push((pid.clone(), ord, true));
                    self.active_reasoning_part = Some((pid, ord, std::mem::take(&mut self.pending_reasoning_indent)));
                }
                {
                    let (_, _, text) = self.active_reasoning_part.as_mut().unwrap();
                    text.push_str(delta);
                }
                self.published_any_reasoning_part = true;
                if is_first || self.last_reasoning_publish.elapsed() >= self.reasoning_throttle
                {
                    let (r_pid, r_ord, r_text_snapshot) = {
                        let (pid, ord, text) = self.active_reasoning_part.as_ref().unwrap();
                        (pid.clone(), *ord, text.clone())
                    };
                    self.last_reasoning_publish = Instant::now();
                    let r_title = nola_engine::runtime::extract_reasoning_headline(&r_text_snapshot)
                        .unwrap_or_else(|| "Thinking".to_string());
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &r_pid,
                        r_ord,
                        "reasoning",
                        json!({
                            "state": "running",
                            "title": {"kind": "inline", "value": r_title}
                        }),
                        &[("reasoning_summary", r_text_snapshot)],
                    );
                    self.notify_through(&mut frames, cursor);
                }
            }
            AgentEvent::TextDelta { delta } if !delta.is_empty() => {
                if let Some((r_pid, r_ord, r_text)) = self.active_reasoning_part.take() {
                    let r_title = nola_engine::runtime::extract_reasoning_headline(&r_text)
                        .unwrap_or_else(|| "Thinking".to_string());
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &r_pid,
                        r_ord,
                        "reasoning",
                        json!({
                            "state": "completed",
                            "title": {"kind": "inline", "value": r_title}
                        }),
                        &[("reasoning_summary", r_text)],
                    );
                    self.notify_through(&mut frames, cursor);
                }
                let is_first = self.active_text_part.is_none();
                if is_first {
                    let pid = if self.text_seq == 0 {
                        format!("{assistant_id}:text")
                    } else {
                        format!("{assistant_id}:text:{}", self.text_seq)
                    };
                    self.text_seq += 1;
                    let ord = self.alloc_ordinal();
                    self.attempt_parts.push((pid.clone(), ord, false));
                    self.active_text_part = Some((pid, ord, std::mem::take(&mut self.pending_text_indent)));
                }
                {
                    let (_, _, text) = self.active_text_part.as_mut().unwrap();
                    text.push_str(delta);
                }
                self.published_any_text_part = true;
                if is_first || self.last_text_publish.elapsed() >= self.text_throttle {
                    let (t_pid, t_ord, t_text_snapshot) = {
                        let (pid, ord, text) = self.active_text_part.as_ref().unwrap();
                        (pid.clone(), *ord, text.clone())
                    };
                    self.last_published_text_part_id = Some(t_pid.clone());
                    self.last_text_publish = Instant::now();
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &t_pid,
                        t_ord,
                        "text",
                        json!({"visibility": "public", "is_final": false}),
                        &[("markdown", t_text_snapshot)],
                    );
                    self.notify_through(&mut frames, cursor);
                }
            }
            AgentEvent::ToolStarted {
                call_id,
                name,
                arguments,
                ..
            } => {
                if self.open_tools.contains_key(call_id) || self.finished_tools.contains(call_id) {
                    return frames;
                }
                self.attempt_parts.clear();
                if let Some((t_pid, t_ord, t_text)) = self.active_text_part.take() {
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &t_pid,
                        t_ord,
                        "text",
                        json!({"visibility": "public", "is_final": true}),
                        &[("markdown", t_text)],
                    );
                    self.last_published_text_part_id = Some(t_pid);
                    self.notify_through(&mut frames, cursor);
                }
                if let Some((r_pid, r_ord, r_text)) = self.active_reasoning_part.take() {
                    let r_title = nola_engine::runtime::extract_reasoning_headline(&r_text)
                        .unwrap_or_else(|| "Thinking".to_string());
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &r_pid,
                        r_ord,
                        "reasoning",
                        json!({
                            "state": "completed",
                            "title": {"kind": "inline", "value": r_title}
                        }),
                        &[("reasoning_summary", r_text)],
                    );
                    self.notify_through(&mut frames, cursor);
                }
                if name == "bash" {
                    if let Some(ref ws) = self.workspace {
                        self.bash_ws_snapshots
                            .insert(call_id.clone(), snapshot_workspace_files(ws));
                    }
                }
                let tool = LiveTool::new(self.alloc_ordinal(), name, arguments.clone());
                let cursor = tool.publish(store, &mut self.run_state, call_id, "running", vec![], vec![], None);
                self.open_tools.insert(call_id.clone(), tool);
                self.notify_through(&mut frames, cursor);
            }
            AgentEvent::ToolFinished {
                call_id,
                name,
                is_error,
                cancelled,
                summary,
                effects,
                ..
            } => {
                if !self.finished_tools.insert(call_id.clone()) { return frames; }
                let tool = self.open_tools.remove(call_id)
                    .unwrap_or_else(|| LiveTool::new(self.alloc_ordinal(), name, json!({})));
                let mut affected_resources: Vec<Value> = Vec::new();
                let mut artifacts_vec: Vec<Value> = Vec::new();
                let mut seen_paths: HashSet<PathBuf> = HashSet::new();
                for eff in effects {
                    let op = format!("{:?}", eff.operation).to_ascii_lowercase();
                    let raw_path = eff.uri.strip_prefix("file://").unwrap_or(&eff.uri);
                    let p = PathBuf::from(raw_path);
                    let file_uri = if eff.uri.starts_with("file://") {
                        eff.uri.clone()
                    } else {
                        format!("file://{}", p.display())
                    };
                    affected_resources.push(json!({
                        "resource_type": "file",
                        "operation": op,
                        "uri": file_uri
                    }));
                    if !*is_error && p.is_file() && seen_paths.insert(p.clone()) {
                        let fname = p
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("file")
                            .to_string();
                        let mime = infer_artifact_mime(&p);
                        artifacts_vec.push(json!({
                            "uri": file_uri,
                            "name": fname,
                            "mime_type": mime,
                            "operation": op
                        }));
                        let is_explicit_generated_media =
                            (tool.name == "generate_image" && eff.uri.starts_with("file://") && mime.starts_with("image/"))
                            || (tool.name == "generate_video" && eff.uri.starts_with("file://") && mime.starts_with("video/"));
                        if (self.workspace.is_some() && is_deliverable_artifact_path(&p))
                            || is_explicit_generated_media
                        {
                            record_deliverable(&mut self.generated_deliverables, p, op);
                        }
                    }
                }
                if let Some(before_snap) = self.bash_ws_snapshots.remove(call_id) {
                    if !*is_error {
                        if let Some(ref ws) = self.workspace {
                            for (changed_path, op) in diff_workspace_files(ws, &before_snap) {
                                if seen_paths.insert(changed_path.clone()) {
                                    let file_uri = format!("file://{}", changed_path.display());
                                    let fname = changed_path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("file")
                                        .to_string();
                                    let mime = infer_artifact_mime(&changed_path);
                                    affected_resources.push(json!({
                                        "resource_type": "file",
                                        "operation": op,
                                        "uri": file_uri
                                    }));
                                    artifacts_vec.push(json!({
                                        "uri": file_uri,
                                        "name": fname,
                                        "mime_type": mime,
                                        "operation": op
                                    }));
                                    if is_deliverable_artifact_path(&changed_path) {
                                        record_deliverable(
                                            &mut self.generated_deliverables,
                                            changed_path,
                                            op,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                let state = if *cancelled { "cancelled" } else if *is_error { "failed" } else { "completed" };
                let cursor = tool.publish(
                    store, &mut self.run_state, call_id, state,
                    affected_resources, artifacts_vec, Some((summary, *is_error)),
                );
                self.notify_through(&mut frames, cursor);
            }
            AgentEvent::Compacted {
                tokens_before,
                tokens_after,
                ..
            } => {
                frames.push(self.record_compaction(store, *tokens_before, *tokens_after));
            }
            _ => {}
        }
        frames
    }

    /// Publish or update a `ui_surface` journal part for an A2UI snapshot (both tool-generated
    /// and inline streaming-compiled surfaces), preserving a stable ordinal per `part_id` so
    /// progressive streaming updates overwrite in place without shifting timeline order.
    pub(crate) fn publish_ui_surface(
        &mut self,
        store: &Store,
        snap: &nola_modules::a2ui::UiSnapshot,
    ) -> Vec<Value> {
        let mut frames = Vec::new();
        let part_id = if snap.identity.owner.part_id.trim().is_empty() {
            format!("part-{}", snap.identity.surface_id)
        } else {
            snap.identity.owner.part_id.clone()
        };
        let ui_ord = match self.ui_surface_ordinals.get(&part_id).copied() {
            Some(ord) => ord,
            None => {
                if let Some((r_pid, r_ord, r_text)) = self.active_reasoning_part.take() {
                    let r_title = nola_engine::runtime::extract_reasoning_headline(&r_text)
                        .unwrap_or_else(|| "Thinking".to_string());
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &r_pid,
                        r_ord,
                        "reasoning",
                        json!({
                            "state": "completed",
                            "title": {"kind": "inline", "value": r_title}
                        }),
                        &[("reasoning_summary", r_text)],
                    );
                    self.notify_through(&mut frames, cursor);
                }
                if let Some((t_pid, t_ord, t_text)) = self.active_text_part.take() {
                    let cursor = publish_journal_part(
                        store,
                        &mut self.run_state,
                        &t_pid,
                        t_ord,
                        "text",
                        json!({"visibility": "public", "is_final": true}),
                        &[("markdown", t_text)],
                    );
                    self.last_published_text_part_id = Some(t_pid);
                    self.notify_through(&mut frames, cursor);
                }
                let ord = self.alloc_ordinal();
                self.ui_surface_ordinals.insert(part_id.clone(), ord);
                ord
            }
        };
        let ui_cursor = publish_journal_part(
            store,
            &mut self.run_state,
            &part_id,
            ui_ord,
            "ui_surface",
            json!({
                "surface": {
                    "identity": snap.identity,
                    "revision": snap.revision
                },
                "summary": snap.summary
            }),
            &[],
        );
        self.notify_through(&mut frames, ui_cursor);
        frames
    }

    /// Commit a completed tool-like process entry recording context compaction
    /// into the live execution journal so compaction is visible in the timeline.
    pub(crate) fn record_compaction(
        &mut self,
        store: &Store,
        tokens_before: usize,
        tokens_after: usize,
    ) -> Value {
        if let Some((t_pid, t_ord, t_text)) = self.active_text_part.take() {
            let _ = publish_journal_part(
                store,
                &mut self.run_state,
                &t_pid,
                t_ord,
                "text",
                json!({"visibility": "public", "is_final": true}),
                &[("markdown", t_text)],
            );
            self.last_published_text_part_id = Some(t_pid);
        }
        if let Some((r_pid, r_ord, r_text)) = self.active_reasoning_part.take() {
            let _ = publish_journal_part(
                store,
                &mut self.run_state,
                &r_pid,
                r_ord,
                "reasoning",
                json!({
                    "state": "completed",
                    "title": {"kind": "inline", "value": "Thinking"}
                }),
                &[("reasoning_summary", r_text)],
            );
        }
        let ord = self.alloc_ordinal();
        self.compaction_seq += 1;
        let call_id = format!("compaction:{}", self.compaction_seq);
        let summary = format!("{tokens_before} -> {tokens_after} tokens");
        let input_body = json!({
            "protocol_version": 1,
            "value": {
                "tokens_before": tokens_before,
                "tokens_after": tokens_after
            }
        })
        .to_string();
        let output_body = json!({
            "protocol_version": 1,
            "value": {
                "summary": summary,
                "is_error": false,
                "tokens_before": tokens_before,
                "tokens_after": tokens_after
            }
        })
        .to_string();
        let artifacts_body = json!({"protocol_version": 1, "artifacts": []}).to_string();
        let mut tool_data = json!({
            "tool_call_id": call_id,
            "capability_id": "context.compacted",
            "state": "completed",
            "execution_source": {"kind": "model"},
            "title": {"kind": "inline", "value": "context.compacted"},
            "summary": {"kind": "inline", "value": summary},
            "origin": {"kind": "builtin"},
            "artifacts": "tool_artifacts",
            "affected_resources": {"kind": "inline", "value": []}
        });
        let tool_meta = nola_types::tool_presentation_meta("context.compacted");
        tool_data["display_category"] =
            json!({"kind": "inline", "value": tool_meta.display_category});
        tool_data["is_plumbing"] = json!({"kind": "inline", "value": tool_meta.is_plumbing});
        tool_data["execution_stage"] = json!({
            "kind": "inline",
            "value": nola_types::classify_tool_execution_stage("context.compacted", &Value::Null)
        });
        let cursor = publish_journal_part(
            store,
            &mut self.run_state,
            &format!("tool:{call_id}"),
            ord,
            "tool",
            tool_data,
            &[
                ("tool_input", input_body),
                ("tool_output", output_body),
                ("tool_output_text", summary),
                ("tool_artifacts", artifacts_body),
            ],
        );
        self.committed_frame(cursor)
    }

    /// Finalize any open reasoning/text parts, publish deliverable attachments
    /// (when workspace tracking is active) and optional error part, without
    /// sealing yet (used by callers that append trace/sequence before sealing).
    pub(crate) fn finish_parts(
        &mut self,
        store: &Store,
        status: &str,
        final_text: &str,
        final_reasoning: &str,
        publish_error_part_on_fail: bool,
    ) -> LiveJournalFinishParts {
        let assistant_id = self.assistant_id();
        let conv_id = self.conv_id();
        let run_id = self.run_id();
        let reasoning_state = match status {
            "failed" => "failed",
            "cancelled" => "cancelled",
            "incomplete" => "incomplete",
            _ => "completed",
        };
        let mut latest_cursor: Option<Value> = None;

        // A cancellation or transport failure can precede ToolFinished. Do
        // not seal a permanent spinner or invent an output for the command.
        let mut remaining: Vec<_> = self.open_tools.drain().collect();
        remaining.sort_unstable_by_key(|(_, tool)| tool.ordinal);
        for (id, tool) in remaining {
            let state = if status == "cancelled" { "cancelled" } else { "failed" };
            latest_cursor = Some(tool.publish(store, &mut self.run_state, &id, state, vec![], vec![], None));
            self.finished_tools.insert(id);
        }

        if let Some((r_pid, r_ord, r_text)) = self.active_reasoning_part.take() {
            let final_r = if self.reasoning_seq == 1 && final_reasoning.len() > r_text.len() {
                final_reasoning.to_owned()
            } else {
                r_text
            };
            latest_cursor = Some(publish_journal_part(
                store,
                &mut self.run_state,
                &r_pid,
                r_ord,
                "reasoning",
                json!({
                    "state": reasoning_state,
                    "title": {"kind": "inline", "value": "Thinking"}
                }),
                &[("reasoning_summary", final_r)],
            ));
        } else if !self.published_any_reasoning_part && !final_reasoning.trim().is_empty() {
            let reasoning_part = format!("{assistant_id}:reasoning");
            let ord = self.alloc_ordinal();
            latest_cursor = Some(publish_journal_part(
                store,
                &mut self.run_state,
                &reasoning_part,
                ord,
                "reasoning",
                json!({
                    "state": reasoning_state,
                    "title": {"kind": "inline", "value": "Thinking"}
                }),
                &[("reasoning_summary", final_reasoning.to_owned())],
            ));
        }

        let final_text_part_id = if let Some((t_pid, t_ord, t_text)) = self.active_text_part.take()
        {
            let seg_text = if self.text_seq == 1 && final_text.len() > t_text.len() {
                final_text.to_owned()
            } else {
                t_text
            };
            let bodies = if seg_text.is_empty() {
                vec![]
            } else {
                vec![("markdown", seg_text)]
            };
            latest_cursor = Some(publish_journal_part(
                store,
                &mut self.run_state,
                &t_pid,
                t_ord,
                "text",
                json!({"visibility": "public", "is_final": true}),
                &bodies,
            ));
            t_pid
        } else if !self.published_any_text_part {
            let part = format!("{assistant_id}:text");
            if !final_text.is_empty() || status != "failed" {
                let ord = self.alloc_ordinal();
                let bodies = if final_text.is_empty() {
                    vec![]
                } else {
                    vec![("markdown", final_text.to_owned())]
                };
                latest_cursor = Some(publish_journal_part(
                    store,
                    &mut self.run_state,
                    &part,
                    ord,
                    "text",
                    json!({"visibility": "public", "is_final": true}),
                    &bodies,
                ));
            }
            part
        } else {
            self.last_published_text_part_id
                .clone()
                .unwrap_or_else(|| format!("{assistant_id}:text"))
        };

        // Preserve already-generated deliverables (images, videos, documents) even if a later
        // tool call fails or the user cancels mid-turn so partial work stays inspectable.
        {
            let deliverables = std::mem::take(&mut self.generated_deliverables);
            for (idx, (path, op)) in deliverables.into_iter().enumerate() {
                if !path.is_file() {
                    continue;
                }
                let fname = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("artifact")
                    .to_string();
                let file_uri = format!("file://{}", path.display());
                let mime = infer_artifact_mime(&path);
                let att_id = format!("{assistant_id}:artifact:{idx}");
                let ord = self.alloc_ordinal();
                latest_cursor = Some(publish_journal_part(
                    store,
                    &mut self.run_state,
                    &att_id,
                    ord,
                    "attachment",
                    json!({
                        "attachment_id": att_id,
                        "name": {"kind": "inline", "value": fname},
                        "mime_type": {"kind": "inline", "value": mime},
                        "uri": {"kind": "inline", "value": file_uri},
                        "operation": {"kind": "inline", "value": op}
                    }),
                    &[],
                ));
            }
        }

        if publish_error_part_on_fail && status == "failed" {
            let error_part = format!("{assistant_id}:error");
            let ord = self.alloc_ordinal();
            latest_cursor = Some(publish_journal_part(
                store,
                &mut self.run_state,
                &error_part,
                ord,
                "error",
                json!({
                    "state": "failed",
                    "code": "run_failed",
                    "display_key": "Response failed",
                    "recoverable": false
                }),
                &[],
            ));
        }

        let committed_frame = latest_cursor.clone().map(|c| self.committed_frame(c));
        let resolved_cursor = latest_cursor.unwrap_or_else(|| {
            store
                .get_kv(&format!("journal_head:{conv_id}:{run_id}"))
                .ok()
                .flatten()
                .unwrap_or_else(|| {
                    json!({
                        "identity": self.run_state["journal_identity"],
                        "sequence": self.run_state["journal_seq"].to_string()
                    })
                })
        });

        LiveJournalFinishParts {
            final_text_part_id,
            latest_cursor: resolved_cursor,
            committed_frame,
        }
    }

    /// Finalize all open parts, seal the run in SQLite, and return the
    /// `[assistant_journal_committed_v1, assistant_run_terminal_committed_v1]` frames.
    pub(crate) fn finish_and_seal(
        &mut self,
        store: &Store,
        status: &str,
        final_text: &str,
        final_reasoning: &str,
        publish_error_part_on_fail: bool,
    ) -> Vec<Value> {
        let finished = self.finish_parts(
            store,
            status,
            final_text,
            final_reasoning,
            publish_error_part_on_fail,
        );
        let mut frames = Vec::new();
        if let Some(frame) = finished.committed_frame {
            frames.push(frame);
        }
        self.run_state["status"] = json!(status);
        match build_and_store_terminal_seal(store, &self.run_state, &finished.final_text_part_id) {
            Ok(seal) => frames.extend(self.terminal_frame(&seal)),
            Err(error) => {
                eprintln!("[Nola] terminal commit failed: {error}");
                frames.push(json!({"type":"error", "code":"storage_error", "message":"storage_error"}));
            }
        }
        frames
    }
}

pub(crate) fn format_tool_display_title(name: &str, args: &Value) -> String {
    nola_engine::runtime::format_tool_activity_title(name, args)
}

fn extract_initial_tool_resources(name: &str, args: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for key in ["path", "file_path", "target", "url"] {
        if let Some(raw) = args.get(key).and_then(|v| v.as_str()).map(str::trim) {
            if !raw.is_empty() {
                let uri = if raw.starts_with("http://")
                    || raw.starts_with("https://")
                    || raw.starts_with("file://")
                {
                    raw.to_string()
                } else {
                    format!("file://{raw}")
                };
                let resource_type = if uri.starts_with("file://") { "file" } else { "url" };
                let operation = match name {
                    "write_file" | "append_file" | "edit_file" | "multi_edit_file" | "apply_patch" => "edit",
                    "delete_file" => "delete",
                    "move_file" => "move",
                    "create_directory" => "mkdir",
                    _ => "read",
                };
                out.push(json!({"resource_type": resource_type, "uri": uri, "operation": operation}));
                break;
            }
        }
    }
    out
}

fn snapshot_workspace_files(workspace: &Path) -> HashMap<PathBuf, (u64, SystemTime)> {
    let mut map = HashMap::new();
    let Ok(entries) = fs::read_dir(workspace) else {
        return map;
    };
    for entry in entries.flatten().take(256) {
        let p = entry.path();
        if p.is_file() {
            if let Ok(meta) = entry.metadata() {
                let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                map.insert(p, (meta.len(), mtime));
            }
        }
    }
    map
}

fn diff_workspace_files(
    workspace: &Path,
    before: &HashMap<PathBuf, (u64, SystemTime)>,
) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(workspace) else {
        return out;
    };
    for entry in entries.flatten().take(256) {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        let cur = (meta.len(), mtime);
        match before.get(&p) {
            None => out.push((p, "created".to_string())),
            Some(prev) if *prev != cur => out.push((p, "modified".to_string())),
            _ => {}
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn infer_artifact_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("svg") => "image/svg+xml",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mov") => "video/quicktime",
        Some("pdf") => "application/pdf",
        Some("docx") => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("pptx") => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        Some("csv") => "text/csv",
        Some("html" | "htm") => "text/html",
        Some("md") => "text/markdown",
        Some("json") => "application/json",
        Some("py") => "text/x-python",
        _ => "application/octet-stream",
    }
}

fn is_deliverable_artifact_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref(),
        Some(
            "png"
                | "jpg"
                | "jpeg"
                | "webp"
                | "gif"
                | "svg"
                | "mp4"
                | "m4v"
                | "webm"
                | "mov"
                | "pdf"
                | "docx"
                | "xlsx"
                | "pptx"
                | "csv"
                | "html"
        )
    )
}

fn record_deliverable(list: &mut Vec<(PathBuf, String)>, path: PathBuf, op: String) {
    if let Some(existing) = list.iter_mut().find(|(p, _)| *p == path) {
        existing.1 = op;
    } else if list.len() < 12 {
        list.push((path, op));
    }
}

// SPDX-License-Identifier: Apache-2.0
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

/// Authoritative incremental journal publisher for a single assistant turn.
pub(crate) struct LiveJournalPublisher {
    pub(crate) run_state: Value,
    source_host_id: String,
    workspace: Option<PathBuf>,
    next_ordinal: u64,
    text_seq: u64,
    reasoning_seq: u64,
    compaction_seq: u64,
    active_text_part: Option<(String, u64, String)>,
    active_reasoning_part: Option<(String, u64, String)>,
    last_published_text_part_id: Option<String>,
    published_any_reasoning_part: bool,
    published_any_text_part: bool,
    last_text_publish: Instant,
    last_reasoning_publish: Instant,
    text_throttle: Duration,
    reasoning_throttle: Duration,
    tool_part_meta: HashMap<String, (u64, String, Value, String)>,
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
            active_text_part: None,
            active_reasoning_part: None,
            last_published_text_part_id: None,
            published_any_reasoning_part: false,
            published_any_text_part: false,
            last_text_publish: past,
            last_reasoning_publish: past,
            text_throttle: Duration::from_millis(80),
            reasoning_throttle: Duration::from_millis(120),
            tool_part_meta: HashMap::new(),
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
        let assistant_id = self.assistant_id();
        match ev {
            AgentEvent::StreamReset => {
                if let Some((_, _, ref mut t_text)) = self.active_text_part {
                    t_text.clear();
                }
                if let Some((_, _, ref mut r_text)) = self.active_reasoning_part {
                    r_text.clear();
                }
            }
            AgentEvent::ReasoningDelta { delta } => {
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
                    frames.push(self.committed_frame(cursor));
                }
                if !delta.is_empty() {
                    let is_first = self.active_reasoning_part.is_none();
                    if is_first {
                        let pid = if self.reasoning_seq == 0 && self.next_ordinal > 0 {
                            format!("{assistant_id}:reasoning")
                        } else {
                            format!("{assistant_id}:reasoning:{}", self.reasoning_seq)
                        };
                        self.reasoning_seq += 1;
                        let ord = self.alloc_ordinal();
                        self.active_reasoning_part = Some((pid, ord, String::new()));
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
                        let cursor = publish_journal_part(
                            store,
                            &mut self.run_state,
                            &r_pid,
                            r_ord,
                            "reasoning",
                            json!({
                                "state": "running",
                                "title": {"kind": "inline", "value": "Thinking"}
                            }),
                            &[("reasoning_summary", r_text_snapshot)],
                        );
                        frames.push(self.committed_frame(cursor));
                    }
                }
            }
            AgentEvent::TextDelta { delta } => {
                if let Some((r_pid, r_ord, r_text)) = self.active_reasoning_part.take() {
                    let cursor = publish_journal_part(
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
                    frames.push(self.committed_frame(cursor));
                }
                if !delta.is_empty() {
                    let is_first = self.active_text_part.is_none();
                    if is_first {
                        let pid = if self.text_seq == 0 {
                            format!("{assistant_id}:text")
                        } else {
                            format!("{assistant_id}:text:{}", self.text_seq)
                        };
                        self.text_seq += 1;
                        let ord = self.alloc_ordinal();
                        self.active_text_part = Some((pid, ord, String::new()));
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
                        frames.push(self.committed_frame(cursor));
                    }
                }
            }
            AgentEvent::ToolStarted {
                call_id,
                name,
                arguments,
                ..
            } => {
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
                    frames.push(self.committed_frame(cursor));
                }
                if let Some((r_pid, r_ord, r_text)) = self.active_reasoning_part.take() {
                    let cursor = publish_journal_part(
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
                    frames.push(self.committed_frame(cursor));
                }
                if name == "bash" {
                    if let Some(ref ws) = self.workspace {
                        self.bash_ws_snapshots
                            .insert(call_id.clone(), snapshot_workspace_files(ws));
                    }
                }
                let ord = self.alloc_ordinal();
                let display_title = format_tool_display_title(name, arguments);
                self.tool_part_meta.insert(
                    call_id.clone(),
                    (ord, name.clone(), arguments.clone(), display_title.clone()),
                );
                let input_body = json!({"protocol_version": 1, "value": arguments}).to_string();
                let artifacts_body = json!({"protocol_version": 1, "artifacts": []}).to_string();
                let cursor = publish_journal_part(
                    store,
                    &mut self.run_state,
                    &format!("tool:{call_id}"),
                    ord,
                    "tool",
                    json!({
                        "tool_call_id": call_id,
                        "capability_id": name,
                        "state": "running",
                        "execution_source": {"kind": "model"},
                        "title": {"kind": "inline", "value": display_title},
                        "origin": {"kind": "builtin"},
                        "artifacts": "tool_artifacts",
                        "affected_resources": {"kind": "inline", "value": []}
                    }),
                    &[
                        ("tool_input", input_body),
                        ("tool_artifacts", artifacts_body),
                    ],
                );
                frames.push(self.committed_frame(cursor));
            }
            AgentEvent::ToolFinished {
                call_id,
                name,
                is_error,
                summary,
                effects,
                ..
            } => {
                let (ord, stored_name, stored_args, display_title) = self
                    .tool_part_meta
                    .get(call_id)
                    .cloned()
                    .unwrap_or_else(|| {
                        let o = self.alloc_ordinal();
                        (o, name.clone(), json!({}), name.clone())
                    });
                let input_body = json!({"protocol_version": 1, "value": stored_args}).to_string();
                let output_body = json!({
                    "protocol_version": 1,
                    "value": {"summary": summary, "is_error": is_error}
                })
                .to_string();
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
                        if self.workspace.is_some() && is_deliverable_artifact_path(&p) {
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
                let artifacts_body =
                    json!({"protocol_version": 1, "artifacts": artifacts_vec}).to_string();
                let mut tool_data = json!({
                    "tool_call_id": call_id,
                    "capability_id": stored_name,
                    "state": if *is_error { "failed" } else { "completed" },
                    "execution_source": {"kind": "model"},
                    "title": {"kind": "inline", "value": display_title},
                    "origin": {"kind": "builtin"},
                    "artifacts": "tool_artifacts",
                    "affected_resources": {"kind": "inline", "value": affected_resources}
                });
                let tool_meta = nola_types::tool_presentation_meta(&stored_name);
                tool_data["display_category"] =
                    json!({"kind": "inline", "value": tool_meta.display_category});
                tool_data["is_plumbing"] =
                    json!({"kind": "inline", "value": tool_meta.is_plumbing});
                if !summary.is_empty() {
                    tool_data["summary"] = json!({"kind": "inline", "value": summary});
                }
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
                        ("tool_output_text", summary.clone()),
                        ("tool_artifacts", artifacts_body),
                    ],
                );
                frames.push(self.committed_frame(cursor));

                if !*is_error
                    && (stored_name == "render_ui_surface" || stored_name == "delete_ui_surface")
                {
                    let conv_id = self.conv_id();
                    let run_id = self.run_id();
                    let target_sid = nola_modules::a2ui::extract_surface_id_from_args(&stored_args);
                    let surfaces = nola_modules::a2ui::list_conversation_surfaces(store, &conv_id);
                    let matched = target_sid
                        .as_deref()
                        .and_then(|sid| surfaces.iter().find(|s| s.identity.surface_id == sid))
                        .or_else(|| {
                            surfaces
                                .iter()
                                .filter(|s| {
                                    !run_id.is_empty()
                                        && s.identity.owner.originating_run_id == run_id
                                })
                                .last()
                        });
                    if let Some(snap) = matched {
                        let ui_ord = self.alloc_ordinal();
                        let part_id = if snap.identity.owner.part_id.trim().is_empty() {
                            format!("part-{}", snap.identity.surface_id)
                        } else {
                            snap.identity.owner.part_id.clone()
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
                        frames.push(self.committed_frame(ui_cursor));
                    }
                }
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

        if status != "cancelled" && status != "failed" {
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
        let seal =
            build_and_store_terminal_seal(store, &self.run_state, &finished.final_text_part_id);
        if let Some(term_frame) = self.terminal_frame(&seal) {
            frames.push(term_frame);
        }
        frames
    }
}

pub(crate) fn format_tool_display_title(name: &str, args: &Value) -> String {
    fn clip(s: &str, max_chars: usize) -> String {
        let trimmed = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.chars().count() <= max_chars {
            trimmed
        } else {
            let head: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
            format!("{head}…")
        }
    }
    fn basename(raw: &str) -> String {
        Path::new(raw)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| clip(raw, 40))
    }
    match name {
        "read_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| {
                if let Some(pg) = args.get("page").and_then(|v| v.as_u64()) {
                    format!("Read {} (p.{pg})", basename(p))
                } else {
                    format!("Read {}", basename(p))
                }
            })
            .unwrap_or_else(|| name.to_string()),
        "write_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("Write {}", basename(p)))
            .unwrap_or_else(|| name.to_string()),
        "edit_file" | "multi_edit_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("Edit {}", basename(p)))
            .unwrap_or_else(|| name.to_string()),
        "delete_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("Delete {}", basename(p)))
            .unwrap_or_else(|| name.to_string()),
        "bash" => args
            .get("command")
            .and_then(|v| v.as_str())
            .map(|c| format!("Run {}", clip(c, 52)))
            .unwrap_or_else(|| name.to_string()),
        "web_search" => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| format!("Search \"{}\"", clip(q, 48)))
            .unwrap_or_else(|| name.to_string()),
        "web_fetch" => args
            .get("url")
            .and_then(|v| v.as_str())
            .map(|u| {
                let target = url::Url::parse(u)
                    .ok()
                    .and_then(|parsed| {
                        parsed.host_str().map(|h| {
                            let path = parsed.path();
                            if path.len() > 1 {
                                format!("{h}{}", clip(path, 28))
                            } else {
                                h.to_string()
                            }
                        })
                    })
                    .unwrap_or_else(|| clip(u, 48));
                format!("Fetch {target}")
            })
            .unwrap_or_else(|| name.to_string()),
        "tool_search" => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| format!("Discover tools: {}", clip(q, 40)))
            .unwrap_or_else(|| name.to_string()),
        "grep" => args
            .get("pattern")
            .and_then(|v| v.as_str())
            .map(|p| format!("Grep \"{}\"", clip(p, 44)))
            .unwrap_or_else(|| name.to_string()),
        "glob" => args
            .get("pattern")
            .and_then(|v| v.as_str())
            .map(|p| format!("Glob {}", clip(p, 44)))
            .unwrap_or_else(|| name.to_string()),
        "list_dir" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("List {}", basename(p)))
            .unwrap_or_else(|| "List workspace".to_string()),
        "spawn_agent" | "delegate_expert" => {
            let role = args
                .get("expert_name")
                .or_else(|| args.get("expert"))
                .or_else(|| args.get("role"))
                .and_then(|v| v.as_str())
                .unwrap_or("subagent");
            let prompt = args
                .get("prompt")
                .or_else(|| args.get("task"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if prompt.is_empty() {
                format!("Delegate @{role}")
            } else {
                format!("Delegate @{role}: {}", clip(prompt, 44))
            }
        }
        "task_control" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("status");
            let tid = args.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
            if tid.is_empty() {
                format!("Subagent {action}")
            } else {
                format!("Subagent {action} {tid}")
            }
        }
        "set_workspace" => args
            .get("path")
            .or_else(|| args.get("workspace_root"))
            .and_then(|v| v.as_str())
            .map(|p| format!("Switch workspace to {}", basename(p)))
            .unwrap_or_else(|| "Switch workspace".to_string()),
        "list_experts" => "List saved experts".to_string(),
        _ => name.to_string(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttled_deltas_accumulate_full_text_and_emit_only_when_due() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("journal.db")).unwrap();
        let run = json!({
            "conversation_id": "conv-throttle",
            "session_id": "conv-throttle",
            "run_id": "run-throttle",
            "assistant_message_id": "asst-throttle",
            "journal_identity": {
                "source_store_epoch": "epoch-1",
                "conversation_id": "conv-throttle",
                "run_id": "run-throttle",
                "assistant_message_id": "asst-throttle"
            }
        });
        let mut publisher = LiveJournalPublisher::new(run, "host-1".to_string(), 1, None);

        // First reasoning delta publishes immediately; rapid follow-ups within throttle window are buffered.
        let r1 = publisher.on_agent_event(
            &store,
            &AgentEvent::ReasoningDelta {
                delta: "step 1 ".into(),
            },
        );
        assert_eq!(r1.len(), 1);
        let r2 = publisher.on_agent_event(
            &store,
            &AgentEvent::ReasoningDelta {
                delta: "step 2 ".into(),
            },
        );
        let r3 = publisher.on_agent_event(
            &store,
            &AgentEvent::ReasoningDelta {
                delta: "step 3".into(),
            },
        );
        assert!(r2.is_empty());
        assert!(r3.is_empty());

        // Transitioning to TextDelta finalizes the full buffered reasoning and publishes the first text delta.
        let t1 = publisher.on_agent_event(
            &store,
            &AgentEvent::TextDelta {
                delta: "hello ".into(),
            },
        );
        assert_eq!(t1.len(), 2);
        let t2 = publisher.on_agent_event(
            &store,
            &AgentEvent::TextDelta {
                delta: "world".into(),
            },
        );
        assert!(t2.is_empty());
        assert_eq!(
            publisher.active_text_part.as_ref().map(|(_, _, s)| s.as_str()),
            Some("hello world")
        );
        assert_eq!(
            publisher.last_published_text_part_id.as_deref(),
            Some("asst-throttle:text")
        );
    }

    #[test]
    fn record_compaction_and_compacted_event_commit_tool_journal_part() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("journal-compact.db")).unwrap();
        let run = json!({
            "conversation_id": "conv-compact",
            "session_id": "conv-compact",
            "run_id": "run-compact",
            "assistant_message_id": "asst-compact",
            "journal_identity": {
                "source_store_epoch": "epoch-1",
                "conversation_id": "conv-compact",
                "run_id": "run-compact",
                "assistant_message_id": "asst-compact"
            }
        });
        let mut publisher = LiveJournalPublisher::new(run, "host-1".to_string(), 1, None);

        let frames = publisher.on_agent_event(
            &store,
            &AgentEvent::Compacted {
                tokens_before: 180_000,
                tokens_after: 42_000,
                micro_tools: 3,
                summary_messages: 12,
            },
        );
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["type"], "assistant_journal_committed_v1");

        let part: Value = store
            .get_module_record(
                "assistant_journal_part",
                "conv-compact:run-compact:tool:compaction:1",
            )
            .unwrap()
            .expect("compaction tool part should be persisted in live journal");
        assert_eq!(part["metadata"]["kind"], "tool");
        assert_eq!(
            part["metadata"]["data"]["capability_id"],
            "context.compacted"
        );
        assert_eq!(part["metadata"]["data"]["state"], "completed");
        assert_eq!(
            part["metadata"]["data"]["title"]["value"],
            "context.compacted"
        );
        assert_eq!(
            part["metadata"]["data"]["summary"]["value"],
            "180000 -> 42000 tokens"
        );
        assert_eq!(part["metadata"]["data"]["execution_source"]["kind"], "model");
    }
}

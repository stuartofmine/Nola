// SPDX-License-Identifier: Apache-2.0
//! Incremental Harbor ATIF-v1.7 (Agent Trajectory Interchange Format) recorder.
//!
//! Emits strict ATIF-v1.7 JSON compatible with Harbor's Pydantic trajectory models
//! (`extra = "forbid"`) and `atif-scan`, flushing atomically after every user step,
//! committed model step, tool observation, compaction, and embedded subagent step so
//! even timeout-interrupted runs preserve a complete, valid trajectory on disk.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{SecondsFormat, Utc};
use nola_types::{ModelProtocol, ModelToolCall, TokenUsage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const ATIF_SCHEMA_VERSION: &str = "ATIF-v1.7";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifAgent {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifToolCall {
    pub tool_call_id: String,
    pub function_name: String,
    pub arguments: Map<String, Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifSubagentRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trajectory_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trajectory_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifObservationResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_trajectory_ref: Option<Vec<AtifSubagentRef>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifObservation {
    pub results: Vec<AtifObservationResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifFinalMetrics {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_prompt_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_completion_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_cached_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_steps: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifStep {
    pub step_id: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<AtifToolCall>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observation: Option<AtifObservation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<AtifMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub llm_call_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AtifTrajectory {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trajectory_id: Option<String>,
    pub agent: AtifAgent,
    pub steps: Vec<AtifStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_metrics: Option<AtifFinalMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent_trajectories: Option<Vec<AtifTrajectory>>,
}

#[derive(Debug)]
struct AtifState {
    output_path: PathBuf,
    root: AtifTrajectory,
    subagents: Vec<AtifTrajectory>,
}

#[derive(Debug, Clone)]
enum AtifTarget {
    Root,
    Subagent(usize),
}

/// Thread-safe incremental ATIF-v1.7 trajectory writer shared across a root run and its subagents.
#[derive(Debug, Clone)]
pub struct AtifRecorder {
    state: Arc<Mutex<AtifState>>,
    target: AtifTarget,
}

fn now_iso8601() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn arguments_object(val: &Value) -> Map<String, Value> {
    match val {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        other => {
            let mut m = Map::new();
            m.insert("value".into(), other.clone());
            m
        }
    }
}

fn metrics_from_usage(usage: &TokenUsage, protocol: ModelProtocol) -> Option<AtifMetrics> {
    let prompt_tokens = if protocol == ModelProtocol::AnthropicMessages {
        usage
            .input_tokens
            .saturating_add(usage.cache_read_tokens)
            .saturating_add(usage.cache_write_tokens)
    } else {
        usage.input_tokens
    };
    let completion_tokens = usage.output_tokens;
    let cached_tokens = usage.cache_read_tokens;
    if prompt_tokens == 0 && completion_tokens == 0 && cached_tokens == 0 && !usage.usage_reported {
        return None;
    }
    let mut extra_map = Map::new();
    if usage.reasoning_tokens > 0 {
        extra_map.insert("reasoning_tokens".into(), json!(usage.reasoning_tokens));
    }
    if usage.cache_write_tokens > 0 {
        extra_map.insert("cache_write_tokens".into(), json!(usage.cache_write_tokens));
    }
    Some(AtifMetrics {
        prompt_tokens: Some(prompt_tokens),
        completion_tokens: Some(completion_tokens),
        cached_tokens: (cached_tokens > 0).then_some(cached_tokens),
        extra: (!extra_map.is_empty()).then_some(Value::Object(extra_map)),
    })
}

fn compute_final_metrics(steps: &[AtifStep]) -> AtifFinalMetrics {
    let mut prompt: u64 = 0;
    let mut completion: u64 = 0;
    let mut cached: u64 = 0;
    let mut has_prompt = false;
    let mut has_completion = false;
    let mut has_cached = false;
    for step in steps {
        if let Some(m) = &step.metrics {
            if let Some(p) = m.prompt_tokens {
                prompt = prompt.saturating_add(p);
                has_prompt = true;
            }
            if let Some(c) = m.completion_tokens {
                completion = completion.saturating_add(c);
                has_completion = true;
            }
            if let Some(cc) = m.cached_tokens {
                cached = cached.saturating_add(cc);
                has_cached = true;
            }
        }
    }
    AtifFinalMetrics {
        total_prompt_tokens: has_prompt.then_some(prompt),
        total_completion_tokens: has_completion.then_some(completion),
        total_cached_tokens: (has_cached && cached > 0).then_some(cached),
        total_steps: Some(steps.len()),
        extra: None,
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    if fs::write(&tmp, bytes).is_ok() {
        if fs::rename(&tmp, path).is_err() {
            let _ = fs::write(path, bytes);
            let _ = fs::remove_file(&tmp);
        }
    }
}

impl AtifRecorder {
    pub fn new_root(
        output_path: impl Into<PathBuf>,
        session_id: impl Into<String>,
        agent_version: impl Into<String>,
        model_name: impl Into<String>,
    ) -> Arc<Self> {
        let model = model_name.into();
        let sid = session_id.into();
        let state = AtifState {
            output_path: output_path.into(),
            root: AtifTrajectory {
                schema_version: ATIF_SCHEMA_VERSION.to_string(),
                session_id: (!sid.trim().is_empty()).then_some(sid),
                trajectory_id: None,
                agent: AtifAgent {
                    name: "nola".to_string(),
                    version: agent_version.into(),
                    model_name: (!model.trim().is_empty()).then_some(model),
                    extra: None,
                },
                steps: Vec::new(),
                notes: None,
                final_metrics: None,
                extra: None,
                subagent_trajectories: None,
            },
            subagents: Vec::new(),
        };
        Arc::new(Self {
            state: Arc::new(Mutex::new(state)),
            target: AtifTarget::Root,
        })
    }

    /// Register an embedded subagent trajectory with a unique `trajectory_id` and initial user step.
    pub fn spawn_subagent(
        &self,
        trajectory_id: impl Into<String>,
        session_id: impl Into<String>,
        role: impl Into<String>,
        model_name: impl Into<String>,
        initial_prompt: &str,
    ) -> Arc<Self> {
        let mut guard = self.state.lock().unwrap();
        let mut tid = trajectory_id.into();
        if tid.trim().is_empty() {
            tid = format!("subagent-{}", guard.subagents.len() + 1);
        }
        // Guarantee document-wide uniqueness required by ATIF-v1.7.
        let base_tid = tid.clone();
        let mut suffix = 2usize;
        while guard
            .subagents
            .iter()
            .any(|s| s.trajectory_id.as_deref() == Some(tid.as_str()))
        {
            tid = format!("{base_tid}-{suffix}");
            suffix += 1;
        }
        let sid = session_id.into();
        let role_str = role.into();
        let model = model_name.into();
        let version = guard.root.agent.version.clone();
        let mut sub = AtifTrajectory {
            schema_version: ATIF_SCHEMA_VERSION.to_string(),
            session_id: (!sid.trim().is_empty()).then_some(sid),
            trajectory_id: Some(tid),
            agent: AtifAgent {
                name: "nola".to_string(),
                version,
                model_name: (!model.trim().is_empty()).then_some(model),
                extra: (!role_str.trim().is_empty()).then(|| json!({ "role": role_str })),
            },
            steps: vec![AtifStep {
                step_id: 1,
                timestamp: Some(now_iso8601()),
                source: "user".to_string(),
                model_name: None,
                reasoning_effort: None,
                message: initial_prompt.to_string(),
                reasoning_content: None,
                tool_calls: None,
                observation: None,
                metrics: None,
                llm_call_count: None,
                extra: None,
            }],
            notes: None,
            final_metrics: None,
            extra: None,
            subagent_trajectories: None,
        };
        sub.final_metrics = Some(compute_final_metrics(&sub.steps));
        guard.subagents.push(sub);
        let idx = guard.subagents.len() - 1;
        Self::flush_locked(&mut guard);
        Arc::new(Self {
            state: Arc::clone(&self.state),
            target: AtifTarget::Subagent(idx),
        })
    }

    pub fn is_subagent(&self) -> bool {
        matches!(self.target, AtifTarget::Subagent(_))
    }

    pub fn set_session_id(&self, session_id: &str) {
        if session_id.trim().is_empty() {
            return;
        }
        let mut guard = self.state.lock().unwrap();
        let traj = Self::target_mut(&mut guard, &self.target);
        traj.session_id = Some(session_id.to_string());
    }

    pub fn record_user_step(&self, message: &str) {
        let mut guard = self.state.lock().unwrap();
        let traj = Self::target_mut(&mut guard, &self.target);
        let step_id = traj.steps.len() + 1;
        traj.steps.push(AtifStep {
            step_id,
            timestamp: Some(now_iso8601()),
            source: "user".to_string(),
            model_name: None,
            reasoning_effort: None,
            message: message.to_string(),
            reasoning_content: None,
            tool_calls: None,
            observation: None,
            metrics: None,
            llm_call_count: None,
            extra: None,
        });
        Self::flush_locked(&mut guard);
    }

    pub fn record_system_step(&self, message: &str, extra: Option<Value>) {
        let mut guard = self.state.lock().unwrap();
        let traj = Self::target_mut(&mut guard, &self.target);
        let step_id = traj.steps.len() + 1;
        traj.steps.push(AtifStep {
            step_id,
            timestamp: Some(now_iso8601()),
            source: "system".to_string(),
            model_name: None,
            reasoning_effort: None,
            message: message.to_string(),
            reasoning_content: None,
            tool_calls: None,
            observation: None,
            metrics: None,
            llm_call_count: None,
            extra,
        });
        Self::flush_locked(&mut guard);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_agent_step(
        &self,
        model_name: &str,
        reasoning_effort: Option<&str>,
        message: &str,
        reasoning_content: Option<&str>,
        tool_calls: &[ModelToolCall],
        usage: &TokenUsage,
        protocol: ModelProtocol,
        extra: Option<Value>,
    ) -> usize {
        let mut guard = self.state.lock().unwrap();
        let traj = Self::target_mut(&mut guard, &self.target);
        let step_id = traj.steps.len() + 1;
        let mapped_calls: Vec<AtifToolCall> = tool_calls
            .iter()
            .map(|tc| AtifToolCall {
                tool_call_id: tc.call_id.clone(),
                function_name: tc.name.clone(),
                arguments: arguments_object(&tc.arguments),
                extra: None,
            })
            .collect();
        let reasoning = reasoning_content
            .map(str::to_string)
            .filter(|s| !s.is_empty());
        let effort = reasoning_effort
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        traj.steps.push(AtifStep {
            step_id,
            timestamp: Some(now_iso8601()),
            source: "agent".to_string(),
            model_name: (!model_name.trim().is_empty()).then(|| model_name.to_string()),
            reasoning_effort: effort,
            message: message.to_string(),
            reasoning_content: reasoning,
            tool_calls: (!mapped_calls.is_empty()).then_some(mapped_calls),
            observation: None,
            metrics: metrics_from_usage(usage, protocol),
            llm_call_count: Some(1),
            extra,
        });
        let idx = traj.steps.len() - 1;
        Self::flush_locked(&mut guard);
        idx
    }

    pub fn record_tool_observation(
        &self,
        step_idx: usize,
        call_id: &str,
        content: String,
        is_error: bool,
        referenced_task_id: Option<&str>,
    ) {
        let mut guard = self.state.lock().unwrap();
        let subagent_ref = referenced_task_id.and_then(|task_id| {
            let expected_tid = format!("subagent-{task_id}");
            guard
                .subagents
                .iter()
                .find(|s| s.trajectory_id.as_deref() == Some(expected_tid.as_str()))
                .map(|s| {
                    vec![AtifSubagentRef {
                        trajectory_id: s.trajectory_id.clone(),
                        session_id: s.session_id.clone(),
                        trajectory_path: None,
                        extra: None,
                    }]
                })
        });
        let traj = Self::target_mut(&mut guard, &self.target);
        let Some(step) = traj.steps.get_mut(step_idx) else {
            return;
        };
        let valid_call = step
            .tool_calls
            .as_ref()
            .is_some_and(|calls| calls.iter().any(|c| c.tool_call_id == call_id));
        let obs = step.observation.get_or_insert_with(|| AtifObservation {
            results: Vec::new(),
        });
        obs.results.push(AtifObservationResult {
            source_call_id: valid_call.then(|| call_id.to_string()),
            content: Some(content),
            subagent_trajectory_ref: subagent_ref,
            extra: is_error.then(|| json!({ "is_error": true })),
        });
        Self::flush_locked(&mut guard);
    }

    pub fn flush(&self) {
        let mut guard = self.state.lock().unwrap();
        Self::flush_locked(&mut guard);
    }

    fn target_mut<'a>(state: &'a mut AtifState, target: &AtifTarget) -> &'a mut AtifTrajectory {
        match target {
            AtifTarget::Root => &mut state.root,
            AtifTarget::Subagent(idx) => &mut state.subagents[*idx],
        }
    }

    fn flush_locked(state: &mut AtifState) {
        if state.root.steps.is_empty() {
            return;
        }
        state.root.final_metrics = Some(compute_final_metrics(&state.root.steps));
        let non_empty_subs: Vec<AtifTrajectory> = state
            .subagents
            .iter()
            .filter(|s| !s.steps.is_empty())
            .cloned()
            .map(|mut s| {
                s.final_metrics = Some(compute_final_metrics(&s.steps));
                s
            })
            .collect();
        state.root.subagent_trajectories = (!non_empty_subs.is_empty()).then_some(non_empty_subs);
        if let Ok(bytes) = serde_json::to_vec_pretty(&state.root) {
            write_atomic(&state.output_path, &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_valid_atif_v17_with_tools_compaction_and_subagent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trajectory.json");
        let rec = AtifRecorder::new_root(&path, "sess-1", "0.0.6", "org/model");
        rec.record_user_step("Fix the bug in main.rs");

        let tc = ModelToolCall {
            call_id: "call_1".into(),
            name: "read_file".into(),
            arguments: json!({"path": "main.rs"}),
        };
        let usage = TokenUsage {
            input_tokens: 1200,
            output_tokens: 150,
            cache_read_tokens: 400,
            cache_write_tokens: 0,
            reasoning_tokens: 50,
            usage_reported: true,
        };
        let step_idx = rec.record_agent_step(
            "org/model",
            Some("high"),
            "Reading main.rs",
            Some("Let me inspect main.rs first."),
            &[tc],
            &usage,
            ModelProtocol::OpenAiChat,
            None,
        );

        let sub = rec.spawn_subagent(
            "subagent-task-1",
            "sess-sub-1",
            "researcher",
            "org/model",
            "Inspect tests",
        );
        sub.record_agent_step(
            "org/model",
            Some("high"),
            "All tests pass",
            None,
            &[],
            &TokenUsage {
                input_tokens: 300,
                output_tokens: 40,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                usage_reported: true,
            },
            ModelProtocol::OpenAiChat,
            None,
        );

        rec.record_tool_observation(
            step_idx,
            "call_1",
            "fn main() {}".into(),
            false,
            Some("task-1"),
        );
        rec.record_system_step("[Nola compaction] 10000 -> 3000 tokens", None);
        rec.record_agent_step(
            "org/model",
            Some("high"),
            "Done!",
            None,
            &[],
            &TokenUsage {
                input_tokens: 800,
                output_tokens: 20,
                cache_read_tokens: 200,
                cache_write_tokens: 0,
                reasoning_tokens: 0,
                usage_reported: true,
            },
            ModelProtocol::OpenAiChat,
            None,
        );

        let raw = fs::read_to_string(&path).unwrap();
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["schema_version"], "ATIF-v1.7");
        assert_eq!(parsed["agent"]["name"], "nola");
        assert_eq!(parsed["steps"].as_array().unwrap().len(), 4);
        assert_eq!(parsed["steps"][0]["step_id"], 1);
        assert_eq!(parsed["steps"][0]["source"], "user");
        assert!(parsed["steps"][0].get("model_name").is_none());
        assert_eq!(parsed["steps"][1]["step_id"], 2);
        assert_eq!(
            parsed["steps"][1]["observation"]["results"][0]["source_call_id"],
            "call_1"
        );
        assert_eq!(
            parsed["steps"][1]["observation"]["results"][0]["subagent_trajectory_ref"][0]
                ["trajectory_id"],
            "subagent-task-1"
        );
        assert_eq!(parsed["steps"][2]["source"], "system");
        assert!(parsed["steps"][2].get("metrics").is_none());
        assert_eq!(parsed["final_metrics"]["total_prompt_tokens"], 2000);
        assert_eq!(parsed["final_metrics"]["total_completion_tokens"], 170);
        assert_eq!(parsed["final_metrics"]["total_cached_tokens"], 600);
        assert_eq!(parsed["final_metrics"]["total_steps"], 4);
        assert_eq!(
            parsed["subagent_trajectories"][0]["trajectory_id"],
            "subagent-task-1"
        );
    }
}

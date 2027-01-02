// SPDX-License-Identifier: AGPL-3.0-only
//! One attempt of one work item: prepare its copy, run its agent, check the result.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use nola_types::ExecutionTargetSpec;

use super::*;
use crate::config::{load_active_config, resolve_model_route, resolve_requested_model_selection};
use crate::execution_backends::{run_external_agent_turn, ExternalAgentStreamEvent};

const MAX_SUMMARY_BYTES: usize = 4 * 1024;
const MAX_VERIFY_OUTPUT_BYTES: usize = 32 * 1024;
const MAX_NATIVE_STEPS: usize = 60;
/// Clients refresh on every save, so progress is not saved with every event.
const SAVE_PROGRESS_EVERY: Duration = Duration::from_millis(1_500);
/// An agent that shows no sign of life for this long is stuck.
const DEFAULT_IDLE_LIMIT_SECS: u64 = 30 * 60;

pub(super) enum Outcome {
    Done(WorkItemStatus),
    /// Worth another attempt: a usage limit, or a connection that broke.
    Retry { quota: bool, reset_at: Option<i64>, reason: String },
    Failed(String),
}

/// What the agent is doing, written by its events and read by the watch thread.
struct Live { steps: u32, active_tool: Option<String>, retrying: Option<(u32, u32)>, open_tools: u32, session_id: Option<String>, last_sign: Instant, unsaved: bool }

impl Live {
    fn tool_started(&mut self, name: String) {
        self.steps = self.steps.saturating_add(1);
        self.open_tools += 1;
        self.active_tool = Some(name);
        (self.last_sign, self.unsaved, self.retrying) = (Instant::now(), true, None);
    }

    /// The model answers, or it does not and the agent tries again.
    fn heard(&mut self, retrying: Option<(u32, u32)>) {
        self.unsaved |= self.retrying != retrying;
        (self.last_sign, self.retrying) = (Instant::now(), retrying);
    }

    fn tool_finished(&mut self) {
        self.open_tools = self.open_tools.saturating_sub(1);
        if self.open_tools == 0 { self.active_tool = None; }
        (self.last_sign, self.unsaved) = (Instant::now(), true);
    }
}

fn lock(live: &Mutex<Live>) -> MutexGuard<'_, Live> { live.lock().unwrap_or_else(|e| e.into_inner()) }

fn idle_limit(tool_is_open: bool) -> Duration {
    let limit = std::env::var("NOLA_ORCHESTRATOR_IDLE_SECS").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|secs| *secs > 0)
        .unwrap_or(DEFAULT_IDLE_LIMIT_SECS);
    // A build or a test suite can be silent for a long time.
    Duration::from_secs(if tool_is_open { limit.saturating_mul(4) } else { limit })
}

/// Run an agent next to a thread that passes on a stop, ends an agent that went
/// silent, and saves progress for the clients.
fn watched<T>(
    store: &Store, item_id: &str, cancel: &AtomicBool, live: &Mutex<Live>,
    agent: impl FnOnce(&Arc<AtomicBool>) -> Result<T, String>,
) -> Result<T, String> {
    let (stop, went_silent) = (Arc::new(AtomicBool::new(false)), AtomicBool::new(false));
    let (finished, wait_finished) = std::sync::mpsc::channel::<()>();
    let result = std::thread::scope(|scope| {
        let (stop_ref, silent_ref) = (&stop, &went_silent);
        scope.spawn(move || {
            let mut saved_at = Instant::now().checked_sub(SAVE_PROGRESS_EVERY).unwrap_or_else(Instant::now);
            while wait_finished.recv_timeout(Duration::from_millis(100)) == Err(RecvTimeoutError::Timeout) {
                if cancel.load(Ordering::Relaxed) { stop_ref.store(true, Ordering::SeqCst); }
                let progress = {
                    let mut live = lock(live);
                    if live.last_sign.elapsed() > idle_limit(live.open_tools > 0) && !silent_ref.swap(true, Ordering::SeqCst) {
                        stop_ref.store(true, Ordering::SeqCst);
                    }
                    let due = live.unsaved && saved_at.elapsed() >= SAVE_PROGRESS_EVERY;
                    if due { live.unsaved = false; }
                    due.then(|| (live.steps, live.active_tool.clone(), live.retrying, live.session_id.clone()))
                };
                let Some((steps, tool, retrying, session)) = progress else { continue };
                saved_at = Instant::now();
                let _ = update_item(store, item_id, |stored| {
                    if stored.status != WorkItemStatus::Running { return Err("not running".into()); }
                    (stored.state.steps, stored.state.active_tool, stored.state.retrying) = (steps, tool, retrying);
                    // Kept from the start, so the agent can continue even when Nola is closed meanwhile.
                    if session.is_some() { stored.external_session_id = session; }
                    Ok(())
                });
            }
        });
        // Dropped on every way out, which ends the watch thread.
        let _finished = finished;
        agent(&stop)
    });
    if went_silent.load(Ordering::SeqCst) && result.is_err() {
        return Err(format!("the agent showed no activity for {} minutes and was stopped", idle_limit(false).as_secs().div_ceil(60)));
    }
    result
}

const SESSION_GONE: &str = "the agent no longer has this conversation";

fn native_session(item_id: &str) -> String { format!("orch_work_{item_id}") }

/// What the agent is told. A follow-up or a retry continues its conversation when there is one.
fn instruction(store: &Store, root: &Path, item: &WorkItem, items: &[WorkItem]) -> String {
    let remembers = if item.backend == "nola" { store.get_session(&native_session(&item.id)).ok().flatten().is_some() }
        else { item.external_session_id.is_some() };
    if remembers {
        // The instruction already reached the agent when an earlier attempt got as far as using a tool.
        if item.state.attempts > 0 && item.state.steps > 0 {
            return "The connection was interrupted. Check what is already done in the working folder, then continue the task from there.".into();
        }
        if let Some(followup) = &item.state.followup { return followup.clone(); }
    }
    let mut text = String::new();
    let upstream: Vec<&WorkItem> = item.depends_on.iter().filter_map(|id| items.iter().find(|dep| &dep.id == id)).collect();
    if !upstream.is_empty() {
        text.push_str("Results of the tasks yours builds on:\n");
        for dep in upstream {
            text.push_str(&format!("- {}: {}\n", dep.title, dep.output_summary.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("done")));
            if dep.state.files_changed == 0 { continue; }
            let in_reach = dep.status == WorkItemStatus::Merged || item.workspace_mode == WorkspaceMode::Worktree;
            text.push_str(&match (&dep.worktree_path, in_reach) {
                (Some(path), false) => format!("  It changed {} file(s). They are not in '{}' yet: read them in '{path}'{}.\n", dep.state.files_changed, root.display(),
                    dep.branch.as_ref().map_or_else(String::new, |branch| format!(" (Git branch {branch})"))),
                _ => format!("  Its {} changed file(s) are already in your working folder.\n", dep.state.files_changed),
            });
        }
        text.push_str("\nYour task:\n");
    }
    text.push_str(&item.prompt);
    if let Some(followup) = &item.state.followup {
        if let Some(done) = item.output_summary.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            text.push_str(&format!("\n\nAn earlier attempt reported:\n{done}"));
        }
        text.push_str(&format!("\n\nNow do this:\n{followup}"));
    }
    if item.state.attempts > 0 && item.state.steps > 0 {
        text.push_str("\n\nAn earlier attempt was interrupted. Check first what is already done in the working folder.");
    }
    text
}

/// A usage limit or a broken connection, as opposed to a problem with the task.
fn worth_retrying(error: &str) -> Option<bool> {
    let lower = error.to_ascii_lowercase();
    let has_code = |codes: &[&str]| lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|word| codes.contains(&word));
    let has = |parts: &[&str]| parts.iter().any(|part| lower.contains(part));
    if has(&["rate limit", "rate_limit", "usage limit", "usage_limit", "quota exceeded", "quota_exceeded", "too many requests", "hit your limit"]) || has_code(&["429"]) {
        return Some(true);
    }
    (has(&["connection reset", "connection closed", "connection error", "connection refused", "connection lost", "network error", "network is unreachable",
        "stream disconnected", "stream closed", "stream ended prematurely", "error decoding response body", "error sending request", "socket hang up", "fetch failed", "econnreset", "etimedout", "overloaded",
        "could not connect to model provider", "temporarily unavailable", "service unavailable", "bad gateway", "gateway timeout", "internal server error", "request timed out", "dns error"])
        || has_code(&["502", "503", "504", "529"])).then_some(false)
}

pub(super) fn attempt(
    store: &Store, run: &OrchestrationRun, items: &[WorkItem], item: &mut WorkItem, retried: bool, cancel: &Arc<AtomicBool>,
    sources: &WorkerSources,
) -> Outcome {
    // The settings of the agents can have changed in another window or process.
    crate::execution_backends::hydrate_external_provider_env_policies(store);
    if let Some((reason, reset_at)) = scheduler::quota_limit(&item.backend, retried) {
        return Outcome::Retry { quota: true, reset_at, reason };
    }
    let root = Path::new(&run.workspace_root);
    workspace::restore(root, item);
    if item.workspace_mode == WorkspaceMode::Worktree && !item.worktree_path.as_deref().is_some_and(|path| Path::new(path).is_dir()) {
        if let Err(error) = workspace::provision(root, item, items) { return Outcome::Failed(error); }
        let saved = update_item(store, &item.id, |stored| {
            (stored.worktree_path, stored.branch, stored.isolation) = (item.worktree_path.clone(), item.branch.clone(), item.isolation.clone());
            (stored.state.base_oid, stored.state.work_dir) = (item.state.base_oid.clone(), item.state.work_dir.clone());
            Ok(())
        });
        if let Err(error) = saved {
            workspace::release(root, item);
            return Outcome::Failed(error);
        }
    }
    if cancel.load(Ordering::Relaxed) { return Outcome::Failed("cancelled".into()); }
    let folder = item.state.work_dir.as_deref().or(item.worktree_path.as_deref()).map_or_else(|| root.to_path_buf(), PathBuf::from);
    let mut prompt = instruction(store, root, item, items);
    let steps_before = item.state.steps;
    let live = Mutex::new(Live {
        steps: steps_before, active_tool: None, retrying: None, open_tools: 0, session_id: item.external_session_id.clone(), last_sign: Instant::now(), unsaved: false,
    });
    let id = item.id.clone();
    let work = |item: &mut WorkItem, prompt: &str| watched(store, &id, cancel, &live, |stop| if item.backend == "nola" {
        run_nola_agent(store, run.conversation_id.as_deref(), item, prompt, &folder, stop, &live, sources)
    } else {
        run_external_agent(store, run.conversation_id.as_deref(), item, prompt, &folder, stop, &live)
    });
    let mut result = work(item, &prompt);
    if matches!(&result, Err(reason) if reason == SESSION_GONE) && lock(&live).steps == steps_before {
        // Tell a new conversation what the lost one knew.
        (item.external_session_id, lock(&live).session_id) = (None, None);
        prompt = instruction(store, root, item, items);
        result = work(item, &prompt);
    }
    let live = live.into_inner().unwrap_or_else(|e| e.into_inner());
    item.state.steps = live.steps;
    item.external_session_id = live.session_id;
    match result {
        Ok(text) => item.output_summary = Some(truncate_utf8(text.trim(), MAX_SUMMARY_BYTES)),
        Err(reason) => return match worth_retrying(&reason) {
            // In the shared workspace a second attempt could repeat what the first one already did.
            Some(quota) if item.workspace_mode == WorkspaceMode::Worktree || live.steps == steps_before => Outcome::Retry {
                quota, reset_at: quota.then(|| scheduler::quota_limit(&item.backend, true)).flatten().and_then(|(_, at)| at), reason,
            },
            _ => Outcome::Failed(reason),
        },
    }
    if let Some(oid) = workspace::commit_result(item).map_err(|error| error).transpose() {
        match oid {
            Ok(oid) => item.state.head_oid = Some(oid),
            Err(error) => return Outcome::Failed(error),
        }
    }
    if let Some(command) = item.verify_cmd.clone() {
        if cancel.load(Ordering::Relaxed) { return Outcome::Failed("cancelled".into()); }
        let announced = update_item(store, &item.id, |stored| {
            stored.status = WorkItemStatus::Verifying;
            (stored.state.active_tool, stored.state.retrying) = (None, None);
            stored.output_summary = item.output_summary.clone();
            Ok(())
        });
        if let Err(error) = announced { return Outcome::Failed(error); }
        match run_verify_command(store, run.conversation_id.as_deref(), &folder, &command, cancel) {
            Ok(output) => item.verify_output = Some(output),
            Err(output) => {
                let last = output.lines().rev().map(str::trim).find(|line| !line.is_empty()).unwrap_or("no output").to_owned();
                item.verify_output = Some(output);
                return Outcome::Failed(format!("the check '{}' failed: {}", truncate_utf8(&command, 120), truncate_utf8(&last, 300)));
            }
        }
    }
    match workspace::seal(root, item) { Ok(status) => Outcome::Done(status), Err(error) => Outcome::Failed(error) }
}

fn run_external_agent(
    store: &Store, conversation: Option<&str>, item: &WorkItem, prompt: &str, folder: &Path, stop: &Arc<AtomicBool>, live: &Mutex<Live>,
) -> Result<String, String> {
    let policy = crate::turn_context::resolve_turn_policy(store, &load_active_config(store), conversation, None, None);
    crate::turn_context::ensure_external_agent_allowed(&policy)?;
    let permissions = crate::agent_permissions::AgentPermissions::unattended(store, conversation, folder, &policy, stop);
    let database = store.database_path().ok().flatten();
    let result = run_external_agent_turn(
        &item.backend, prompt, folder, database.as_deref(), conversation, item.model.as_deref(), item.reasoning_effort.as_deref(),
        item.external_session_id.as_deref().and_then(nola_store::AgentSession::whole).as_ref(), crate::execution_backends::conversation_mcp_bridge_enabled(store, conversation.unwrap_or_default()),
        &permissions, stop,
        |event| {
            let mut live = lock(live);
            match event {
                ExternalAgentStreamEvent::ToolStarted { name, .. } => live.tool_started(name),
                ExternalAgentStreamEvent::ToolFinished { .. } => live.tool_finished(),
                ExternalAgentStreamEvent::SessionStarted(session) => {
                    live.session_id = Some(session);
                    (live.last_sign, live.unsaved) = (Instant::now(), true);
                }
                ExternalAgentStreamEvent::Retrying(notice) => live.heard(Some((notice.attempt as u32, notice.max_retries as u32))),
                // Notes of the program itself do not mean that its model is back.
                ExternalAgentStreamEvent::Diagnostic(_) | ExternalAgentStreamEvent::Rewind { .. } => live.last_sign = Instant::now(),
                _ => live.heard(None),
            }
        },
    ).map_err(|reason| {
        if item.external_session_id.is_some() && crate::execution_backends::session_is_gone(&reason) { return SESSION_GONE.to_owned(); }
        crate::turn_context::classify_external_cli_error(reason).user_friendly_message()
    })?;
    if result.cancelled { return Err("the agent stopped before it finished".into()); }
    Ok(result.final_text)
}

fn run_verify_command(
    store: &Store,
    conversation_id: Option<&str>,
    workspace: &Path,
    command: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<String, String> {
    use nola_tools::{shell_pipeline::BashTool, ToolContext, ToolHandler};
    let args = json!({"command": command, "timeout_secs": 300});
    let cfg = crate::config::load_active_config(store);
    let home = nola_tools::RuntimeManager::real_user_home().unwrap_or_else(crate::config::default_home_dir);
    let turn_policy = crate::turn_context::resolve_turn_policy(store, &cfg, conversation_id, None, None);
    let plan_mode = conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|cid| crate::runtime_state::load_conversation_control_state(store, cid).plan_mode);
    let mut policy = crate::turn_context::hydrate_effective_policy(
        store,
        workspace,
        Some(&home),
        &turn_policy,
        turn_policy.network_allowed,
        plan_mode,
    );
    if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
        policy.apply_durable_grants(store, cid, workspace);
    }
    let decision = policy.evaluate(&BashTool.spec(), &args, workspace);
    match decision.action {
        nola_types::PermissionAction::Allow => {}
        nola_types::PermissionAction::Deny => {
            return Err(format!("not allowed: {}", decision.reason));
        }
        nola_types::PermissionAction::Ask => {
            return Err(format!("it needs a permission nobody can give while the task runs: {}", decision.reason));
        }
    }
    let mut ctx = ToolContext::new(workspace);
    ctx.cancel = Some(cancel.clone());
    ctx.network_allowed = turn_policy.network_allowed;
    ctx.permission_profile = policy.profile;
    ctx.sandbox_mode = nola_tools::SandboxMode::from_env();
    let result = BashTool.execute(&ctx, args);
    let data = result.payload.to_model_value();
    let output = ["stdout", "stderr"].iter().filter_map(|k| data[*k].as_str()).collect::<Vec<_>>().join("\n");
    let combined = truncate_utf8(output.trim(), MAX_VERIFY_OUTPUT_BYTES);
    if result.is_error { Err(format!("{}\n{combined}", result.payload.ui_summary()).trim().to_owned()) } else { Ok(combined) }
}


fn run_nola_agent(
    store: &Store, conversation_id: Option<&str>, item: &mut WorkItem,
    prompt: &str, workspace_dir: &Path, cancel: &Arc<AtomicBool>, live: &Mutex<Live>,
    sources: &WorkerSources,
) -> Result<String, String> {
    crate::execution_backends::ensure_external_expert_runner_registered();
    if cancel.load(Ordering::Relaxed) { return Err("cancelled".into()); }
    let mut cfg = load_active_config(store);
    let parent_control = conversation_id.map(str::trim).filter(|s| !s.is_empty())
        .map(|cid| crate::runtime_state::load_conversation_control_state(store, cid));
    let mut local_parent_route = None;
    if let Some(parent_model) = parent_control.as_ref().and_then(|c| c.model_override.as_deref()).map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((conn_id, model_name)) = resolve_requested_model_selection(store, &cfg, parent_model) {
            if let Some(local) = conn_id.strip_prefix("local:") {
                if let Ok(conn) = crate::model_control::routing::local_connection(store, &cfg, Some(local)) {
                    if let Some(first) = conn.models.first() { local_parent_route = Some(cfg.configured_route(&conn, &first.id)); }
                }
            } else {
                cfg.llm.default_model = Some(crate::config::DefaultModelSelection { connection: conn_id, model: model_name });
            }
        }
    }
    let mut route = match local_parent_route { Some(r) => r, None => resolve_model_route(&cfg)? };
    crate::config::ensure_fresh_route_credentials(store, &mut route);
    if let Some(effort) = parent_control.as_ref().and_then(|c| c.reasoning_effort.as_deref()).map(str::trim).filter(|s| !s.is_empty()) {
        route.reasoning_effort = Some(effort.to_string());
        if !effort.eq_ignore_ascii_case("none") { route.capabilities.reasoning = true; }
    }

    let turn_policy = crate::turn_context::resolve_turn_policy(store, &cfg, conversation_id, None, None);
    let profile = turn_policy.effective_permission_profile;
    let workspace_trusted = profile == nola_types::PermissionProfile::AllowAll;
    let network_allowed = turn_policy.network_allowed;

    let base_caller: Arc<dyn nola_engine::ModelCaller> = Arc::new(
        crate::config::http_model_caller(300).map_err(|e| e.to_string())?
            .with_fallbacks(crate::config::fallback_resolver(&cfg)),
    );
    let parsed_tier = item.model_tier.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(ModelTier::parse_strict).transpose()?;
    let expert = item.expert_id.as_deref().map(|id| {
        nola_engine::subagents::find_callable_expert(store, id)?.ok_or_else(|| format!("expert '{id}' not found"))
    }).transpose()?;
    let expert_raw = expert.as_ref().map(|(_, raw)| raw);
    let expert_model_override = expert_raw.and_then(|raw| {
        nola_engine::subagents::expert_model_override(raw)
            .or_else(|| raw.get("modelOverride").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
    });
    let call_spec = ExecutionTargetSpec {
        execution_backend: Some("nola".into()), model_tier: parsed_tier,
        model: item.model.clone(), reasoning_effort: item.reasoning_effort.clone(),
    };
    let resolved_target = nola_engine::expert_executor::resolve_execution_target_for_owner(
        conversation_id, &base_caller, store, &mut route, Some(&call_spec), expert_raw,
        expert_model_override, expert_raw.and_then(nola_engine::subagents::expert_reasoning_effort),
        workspace_dir, network_allowed, item.expert_id.is_none(),
    )?;
    let resolved_model = resolved_target.resolved_model.trim();
    let mut changed = false;
    if !resolved_model.is_empty() && item.model.as_deref() != Some(resolved_model) {
        item.model = Some(resolved_model.to_string());
        changed = true;
    }
    if item.reasoning_effort != resolved_target.reasoning_effort {
        item.reasoning_effort = resolved_target.reasoning_effort.clone();
        changed = true;
    }
    if changed {
        let _ = update_item(store, &item.id, |stored| {
            (stored.model, stored.reasoning_effort) = (item.model.clone(), item.reasoning_effort.clone());
            Ok(())
        });
    }

    let mut reg = nola_tools::ToolRegistry::with_builtin_tools();
    crate::register_media_generation_tools(&mut reg, Arc::new(store.clone()), None);
    reg.unregister("request_user_input");
    let home = Some(nola_tools::RuntimeManager::real_user_home().unwrap_or_else(crate::config::default_home_dir));
    let turn_policy = crate::turn_context::resolve_turn_policy(store, &cfg, conversation_id, None, None);
    let plan_mode = conversation_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some_and(|cid| crate::runtime_state::load_conversation_control_state(store, cid).plan_mode);
    let mut policy = crate::turn_context::hydrate_effective_policy(
        store,
        workspace_dir,
        home.as_deref(),
        &turn_policy,
        network_allowed,
        plan_mode,
    );
    policy.profile = profile;
    if let Some(cid) = conversation_id.map(str::trim).filter(|s| !s.is_empty()) {
        policy.apply_durable_grants(store, cid, workspace_dir);
    }
    let hooks = crate::web_api::load_configured_hooks(store, workspace_dir, home.as_deref(), workspace_trusted);

    let session_id = native_session(&item.id);
    let owner = conversation_id.filter(|id| !id.trim().is_empty());
    if let Some(owner) = owner { nola_store::conversation_access::bind_child(store, &session_id, owner).map_err(plain)?; }
    let suite = Arc::new(nola_modules::ModulesSuite::new(store.clone(), workspace_dir.to_owned(), home.clone()));
    // An external agent gets these servers through the bridge of Nola.
    if network_allowed { suite.add_server_tools(&mut reg, &policy, &session_id, cancel); }
    if owner.is_some() {
        if let Some(tools) = &sources.tools {
            tools.install(&mut reg);
        } else {
            nola_modules::data_sources::register_source_tools(&suite, &mut reg, false);
        }
        if let Some(control) = parent_control {
            nola_engine::toolsets::apply_active_toolsets(store, &mut reg, &control.active_toolset_ids);
        }
    }
    if let Some((peer, raw)) = &expert {
        nola_engine::toolsets::apply_active_toolsets(store, &mut reg, &nola_engine::toolsets::expert_toolset_ids(raw));
        if let Some(allow) = nola_engine::subagents::resolve_effective_expert_tools(peer, raw) {
            reg.narrow_to(|name| allow.iter().any(|a| a == "*" || nola_engine::subagents::normalize_expert_tool_alias(a) == name));
        }
    }
    let resume = store.get_session(&session_id).ok().flatten().is_some();
    let mut ctx = nola_tools::ToolContext::new(workspace_dir).with_session_id(session_id.clone()).with_cancel(Arc::clone(cancel));
    if let Some(check) = sources.parent_disclosure.clone() {
        ctx = ctx.with_route_disclosure(move || check());
    } else if let Some(owner) = conversation_id {
        let (parent, db) = (owner.to_string(), store.clone());
        ctx = ctx.with_route_disclosure(move || crate::conversation_model::discloses_to_cloud(&db, Some(&parent), None));
    }
    ctx.interactive_user_input = false;
    ctx.network_allowed = network_allowed;
    ctx.permission_profile = policy.profile;
    ctx.sandbox_mode = nola_tools::SandboxMode::Auto;

    struct WorkerSessionResourceGuard {
        session_id: String,
        shell: Arc<nola_tools::ShellExecutionPipeline>,
        pty: Arc<nola_tools::PtyManager>,
        browser: Arc<nola_tools::BrowserManager>,
        lsp: Arc<nola_tools::LspPool>,
    }
    impl Drop for WorkerSessionResourceGuard {
        fn drop(&mut self) {
            self.shell.close_for_conversation(&self.session_id);
            self.pty.close_for_conversation(&self.session_id);
            self.browser.close_for_conversation(&self.session_id);
            self.lsp.close_for_conversation(&self.session_id);
        }
    }
    let _worker_resource_guard = WorkerSessionResourceGuard {
        session_id: session_id.clone(),
        shell: Arc::clone(&ctx.shell),
        pty: Arc::clone(&ctx.pty),
        browser: Arc::clone(&ctx.browser),
        lsp: Arc::clone(&ctx.lsp),
    };

    let engine = nola_engine::AgentEngine::new(store.clone(), Arc::new(reg), resolved_target.caller);
    let run_cfg = nola_engine::AgentRunConfig {
        session_id: Some(session_id), resume, route,
        frozen_system_blocks: vec![nola_types::FrozenSystemBlock {
            id: "nola_orchestrator_worker".into(),
            text: format!(
                "You are a focused Nola DAG worker operating in workspace '{}'. \
                 Use your workspace tools (files, search, shell, git) to complete and verify the assigned task concisely and accurately.",
                workspace_dir.display()
            ),
        }],
        host_capabilities: nola_types::HostCapabilities { interactive_user_input: false, network_allowed },
        policy, hooks, approval: None, max_steps: MAX_NATIVE_STEPS, force_tool_set: nola_engine::ForceToolSet::Auto,
        stream: false, json_schema: None, cancel: Arc::clone(cancel), auto_recall_memory: false, inbox: None,
    };
    let res = engine.run(&ctx, prompt, run_cfg, |event| {
        let mut live = lock(live);
        match event {
            nola_engine::AgentEvent::ToolStarted { name, .. } => live.tool_started(name),
            nola_engine::AgentEvent::HostedToolStarted { name } => { live.tool_started(name); live.open_tools = 0; }
            nola_engine::AgentEvent::ToolFinished { .. } => live.tool_finished(),
            _ => live.last_sign = Instant::now(),
        }
    }).map_err(|e| e.user_friendly_message())?;
    if res.cancelled { return Err("cancelled".into()); }
    if let Some(reason) = res.stop_reason {
        return Err(match reason.as_str() {
            "max_steps" => format!("the agent used all of its {MAX_NATIVE_STEPS} steps before it finished. Send a follow-up to continue"),
            "output_limit" => "the output limit of the model cut its reply short. Send a follow-up to continue".into(),
            "empty_reply" => "the model returned an empty reply".into(),
            "no_progress" => "the agent repeated itself without progress and was stopped".into(),
            _ => reason,
        });
    }
    Ok(res.final_text)
}

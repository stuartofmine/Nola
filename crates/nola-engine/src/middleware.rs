// SPDX-License-Identifier: AGPL-3.0-only
//! Single 6-Stage `ToolExecutionMiddleware`:
//! 1. Normalize tool call & lookup `ToolSpec`
//! 2. Evaluate `EffectivePolicy` (Plan Mode + Durable Grants + Ask / Allow / Deny)
//! 3. Execute trusted `PreToolUse` hooks (RE-EVALUATING `EffectivePolicy` if `ModifyInput`!)
//! 4. Execute tool handler via `ToolRegistry`
//! 5. Execute trusted `PostToolUse` hooks
//! 6. Return normalized `MiddlewareOutcome` with full `ToolModelPayload` + `VersionTransition`s.

use std::sync::{Arc, RwLock};

use nola_store::Store;
use nola_tools::{ToolContext, ToolRegistry};
use nola_types::{
    HookDecision, HookEvent, PermissionAction, PermissionProfile, RuntimeReminder,
    ToolExecutionResult, ToolSpec,
};
use serde_json::{json, Value};

use crate::hooks::HookRunner;
use crate::planning::is_plan_mode;
use crate::policy::EffectivePolicy;

/// Optional interactive user approval callback when policy evaluates to `PermissionAction::Ask`.
pub type ApprovalCallback = Arc<dyn Fn(&ToolSpec, &Value, &str) -> bool + Send + Sync>;

// V2 approval callbacks are synchronous and have no workspace argument. Carry only
// the calling tool's root for the duration of that call. Parallel and nested tools
// (including subagents) may run in different directories in the same conversation.
thread_local! {
    static APPROVAL_ROOT: std::cell::RefCell<Option<std::path::PathBuf>> = const { std::cell::RefCell::new(None) };
}

pub fn approval_workspace() -> Option<std::path::PathBuf> {
    APPROVAL_ROOT.with_borrow(Clone::clone)
}

fn request_approval(
    callback: &ApprovalCallback, workspace: &std::path::Path,
    spec: &ToolSpec, args: &Value, reason: &str,
) -> bool {
    struct Restore(Option<std::path::PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) { APPROVAL_ROOT.set(self.0.take()); }
    }
    let _previous = Restore(APPROVAL_ROOT.replace(Some(workspace.to_path_buf())));
    callback(spec, args, reason)
}

#[derive(Debug, Clone)]
pub struct MiddlewareOutcome {
    pub result: ToolExecutionResult,
    pub reminders: Vec<RuntimeReminder>,
}

pub struct ToolExecutionMiddleware {
    pub policy: Arc<RwLock<EffectivePolicy>>,
    pub hooks: HookRunner,
    pub approval: Option<ApprovalCallback>,
    store: Option<Store>,
    session_id: Option<String>,
    parent_session_id: Option<String>,
}

impl ToolExecutionMiddleware {
    pub fn new(
        policy: EffectivePolicy,
        hooks: HookRunner,
        approval: Option<ApprovalCallback>,
    ) -> Self {
        Self {
            policy: Arc::new(RwLock::new(policy)),
            hooks,
            approval,
            store: None,
            session_id: None,
            parent_session_id: None,
        }
    }

    /// Replace the live `EffectivePolicy` (e.g. after `set_workspace` reloads workspace-scoped grants).
    pub fn update_policy(&self, policy: EffectivePolicy) {
        if let Ok(mut guard) = self.policy.write() {
            *guard = policy;
        }
    }

    /// Attach `Store` and `session_id` to enable live Plan Mode checks (`kv["plan_mode:{session_id}"]`)
    /// while a tool call is being evaluated.
    pub fn with_persistence(mut self, store: Store, session_id: impl Into<String>) -> Self {
        self.store = Some(store);
        self.session_id = Some(session_id.into());
        self
    }

    /// Attach an explicit parent conversation ID so subagents inherit parent session permission
    /// profiles, durable session grants, and plan mode live during execution.
    pub fn with_parent_session(mut self, parent_session_id: impl Into<String>) -> Self {
        let pid = parent_session_id.into();
        if !pid.trim().is_empty() {
            self.parent_session_id = Some(pid);
        }
        self
    }

    fn scope(&self) -> Result<nola_store::conversation_access::Scope, ToolExecutionResult> {
        match (&self.store, &self.session_id) {
            (Some(store), Some(id)) => nola_store::conversation_access::scope(store, id)
                .map_err(|e| ToolExecutionResult::err_structured("conversation_access_unavailable", e.to_string(), None)),
            _ => Ok(Default::default()),
        }
    }

    pub fn execute(
        &self,
        registry: &ToolRegistry,
        ctx: &ToolContext,
        tool_name: &str,
        raw_args: Value,
    ) -> MiddlewareOutcome {
        let mut reminders = Vec::new();

        // Stage 1: Normalize & resolve spec
        let Some(handler) = registry.get(tool_name) else {
            return MiddlewareOutcome {
                result: ToolExecutionResult::err_structured(
                    "unknown_tool",
                    format!("tool '{tool_name}' is not registered"),
                    None,
                ),
                reminders,
            };
        };
        let spec = handler.spec();
        let mut args = match raw_args {
            Value::Object(_) => raw_args,
            Value::Null => json!({}),
            other => json!({ "input": other }),
        };

        let mut approved_decision = None;
        // Stage 2: EffectivePolicy evaluation
        if let Some(blocked) = self.enforce_policy(registry, &spec, &args, ctx, &mut approved_decision) {
            return MiddlewareOutcome {
                result: blocked,
                reminders,
            };
        }

        // Stage 3: Trusted PreToolUse hooks (with mandatory policy + hook RE-CHECK on ModifyInput!)
        // Bounded to 3 rounds so mutually-modifying hooks cannot loop indefinitely.
        for round in 0..3 {
            let mut modified_this_round = false;
            let pre_decisions = self.hooks.run_event_cancellable(
                HookEvent::PreToolUse,
                tool_name,
                &args,
                ctx.cancel.as_deref(),
            );
            for dec in pre_decisions {
                match dec {
                    HookDecision::Allow => {}
                    HookDecision::Block { reason } => {
                        return MiddlewareOutcome {
                            result: ToolExecutionResult::err_structured(
                                "hook_blocked",
                                format!("PreToolUse hook blocked '{tool_name}': {reason}"),
                                None,
                            ),
                            reminders,
                        };
                    }
                    HookDecision::ModifyInput { input } => {
                        if input != args {
                            args = input;
                            modified_this_round = true;
                        }
                        // Security invariant: a hook-modified input MUST pass EffectivePolicy again!
                        if let Some(blocked) = self.enforce_policy(registry, &spec, &args, ctx, &mut approved_decision)
                        {
                            return MiddlewareOutcome {
                                result: blocked,
                                reminders,
                            };
                        }
                    }
                    HookDecision::InjectContext { text } => {
                        reminders.push(RuntimeReminder {
                            tag: "pre_hook".into(),
                            text,
                        });
                    }
                }
            }
            if !modified_this_round {
                break;
            }
            if round == 2 {
                // Final policy guard after maximum modification rounds
                if let Some(blocked) = self.enforce_policy(registry, &spec, &args, ctx, &mut approved_decision) {
                    return MiddlewareOutcome {
                        result: blocked,
                        reminders,
                    };
                }
            }
        }

        // Stage 4: Execute tool handler
        let (latest, has_persisted_profile) = self.effective_policy_snapshot_with_source(&ctx.workspace_root);
        let decision = latest.evaluate_with_store(&spec, &args, &ctx.workspace_root, self.store.as_ref());
        if decision.action == PermissionAction::Deny {
            return MiddlewareOutcome {
                result: ToolExecutionResult::err_structured(
                    if latest.plan_mode { "plan_mode_blocked" } else { "permission_denied" },
                    decision.reason, Some(json!({"domain": decision.domain}))),
                reminders,
            };
        }
        if decision.action == PermissionAction::Ask && approved_decision.as_ref() != Some(&decision) {
            return MiddlewareOutcome {
                result: ToolExecutionResult::err_structured("approval_required", decision.reason, None),
                reminders,
            };
        }
        let mut effective_ctx = ctx.clone();
        if has_persisted_profile {
            effective_ctx.permission_profile = latest.profile;
        }
        let is_shell_tool = matches!(tool_name, "bash" | "pty_exec");
        let require_escalated = is_shell_tool
            && args
                .get("require_escalated")
                .or_else(|| args.get("escalate"))
                .and_then(|v| v.as_bool())
                == Some(true);
        let external_cwd = is_shell_tool
            && args
                .get("cwd")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some_and(|cwd| {
                    let p = std::path::Path::new(cwd);
                    let joined = if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        ctx.workspace_root.join(p)
                    };
                    !nola_tools::path_within_workspace(
                        &ctx.workspace_root,
                        &nola_tools::canonicalize_nearest_ancestor(&joined),
                    )
                });
        if is_shell_tool
            && ((approved_decision.is_some() && (require_escalated || external_cwd))
                || (require_escalated
                    && !external_cwd
                    && (latest.allows_workspace_sandbox_escalation(&ctx.workspace_root)
                        || latest.allows_in_workspace_sandbox_escalation(&args, &ctx.workspace_root)
                        || latest.allows_readonly_remote_git_escalation(&args, &ctx.workspace_root)
                        || (latest.profile == PermissionProfile::WorkspaceAuto
                            && self.has_session_sandbox_escalation_grant(
                                tool_name,
                                &args,
                                &ctx.workspace_root,
                            )))))
        {
            effective_ctx.sandbox_mode = nola_tools::SandboxMode::Disabled;
            if approved_decision.is_some() && external_cwd {
                effective_ctx.permission_profile = PermissionProfile::AllowAll;
            }
        }
        let ran_sandboxed = is_shell_tool
            && nola_tools::sandbox::os_sandbox_would_apply(
                effective_ctx.sandbox_mode,
                effective_ctx.permission_profile,
            );
        let exec_scoped = |ctx_ref: &ToolContext| match self.scope() {
            Ok(scope) => registry.execute_with_capabilities(tool_name, ctx_ref, args.clone(), &scope.groups, &scope.bot),
            Err(error) => error,
        };
        let mut result = exec_scoped(&effective_ctx);

        // Sandbox-first -> Escalation on failure:
        // Under WorkspaceAuto, if a sandboxed shell/PTY command fails with an OS sandbox denial
        // signature, either auto-escalate if the user permanently granted workspace sandbox
        // escalation, or offer interactive approval to re-run outside the workspace OS sandbox.
        if ran_sandboxed
            && result.is_error
            && latest.profile == PermissionProfile::WorkspaceAuto
            && approved_decision.is_none()
            && !external_cwd
        {
            let err_text = extract_result_error_text(&result.payload);
            let cmd_str = args.get("command").and_then(Value::as_str);
            let cmd_sensitive = cmd_str
                .and_then(crate::policy::bash_command_sensitive_reason)
                .is_some();
            let cmd_dangerous = cmd_str
                .and_then(crate::policy::dangerous_shell_command_reason)
                .is_some();
            if !cmd_sensitive && !cmd_dangerous {
                if let Some(hint) = nola_tools::sandbox::detect_sandbox_denial_hint(&err_text) {
                    let escalation_approved = if latest
                        .allows_workspace_sandbox_escalation(&ctx.workspace_root)
                        || latest.allows_in_workspace_sandbox_escalation(&args, &ctx.workspace_root)
                        || self.has_session_sandbox_escalation_grant(
                            tool_name,
                            &args,
                            &ctx.workspace_root,
                        )
                    {
                        true
                    } else if let Some(approval_cb) = self.approval.as_ref() {
                        let escalation_reason = format!(
                            "Command failed inside workspace sandbox ({hint}). Run outside sandbox?"
                        );
                        request_approval(approval_cb, &ctx.workspace_root, &spec, &args, &escalation_reason)
                    } else {
                        false
                    };
                    if escalation_approved {
                        let mut escalated_ctx = effective_ctx.clone();
                        escalated_ctx.sandbox_mode = nola_tools::SandboxMode::Disabled;
                        result = exec_scoped(&escalated_ctx);
                    }
                }
            }
        }

        // Stage 5: Trusted PostToolUse hooks
        let post_payload = json!({
            "arguments": args,
            "is_error": result.is_error,
            "summary": result.payload.ui_summary(),
            "effects": result.effects,
        });
        for dec in self.hooks.run_event_cancellable(
            HookEvent::PostToolUse,
            tool_name,
            &post_payload,
            ctx.cancel.as_deref(),
        ) {
            if let HookDecision::InjectContext { text } = dec {
                reminders.push(RuntimeReminder {
                    tag: "post_hook".into(),
                    text,
                });
            }
        }

        // Stage 6: Return intact result + tail reminders
        MiddlewareOutcome { result, reminders }
    }

    fn read_session_meta_profile(
        store: &Store,
        sid: &str,
    ) -> Option<PermissionProfile> {
        let parse_strict_or_cautious = |value: &Value| {
            value
                .as_str()
                .and_then(|profile| PermissionProfile::parse_strict(profile).ok())
                .unwrap_or(PermissionProfile::Cautious)
        };
        for key in [format!("conv_meta:{sid}"), format!("session_meta:{sid}")] {
            match store.get_kv(&key) {
                Ok(Some(meta)) if meta.is_object() => {
                    if let Some(value) = meta
                        .get("permissionProfile")
                        .filter(|v| !v.is_null())
                        .or_else(|| meta.get("permission_profile").filter(|v| !v.is_null()))
                    {
                        return Some(parse_strict_or_cautious(value));
                    }
                }
                Ok(Some(Value::Null)) | Ok(None) => {}
                Ok(Some(_)) | Err(_) => return Some(PermissionProfile::Cautious),
            }
        }
        match store.get_kv(&format!("conv_perm:{sid}")) {
            Ok(Some(value)) if !value.is_null() => {
                return Some(parse_strict_or_cautious(&value));
            }
            Ok(Some(_)) | Ok(None) => {}
            Err(_) => return Some(PermissionProfile::Cautious),
        }
        match store.get_kv(&format!("conv_settings:{sid}")) {
            Ok(Some(Value::Null)) | Ok(None) => {}
            Ok(Some(raw)) => {
                let settings = match raw {
                    Value::String(ref s) if !s.trim().is_empty() => {
                        match serde_json::from_str::<Value>(s) {
                            Ok(parsed) => parsed,
                            Err(_) => return Some(PermissionProfile::Cautious),
                        }
                    }
                    Value::String(_) => Value::Null,
                    other => other,
                };
                if settings.is_object() {
                    for field in [
                        "permissionModeRawValue",
                        "permissionProfile",
                        "permission_profile",
                    ] {
                        if let Some(value) = settings
                            .get(field)
                            .filter(|v| !v.is_null() && v.as_str() != Some(""))
                        {
                            return Some(parse_strict_or_cautious(value));
                        }
                    }
                } else if !settings.is_null() {
                    return Some(PermissionProfile::Cautious);
                }
            }
            Err(_) => return Some(PermissionProfile::Cautious),
        }
        None
    }

    fn has_session_sandbox_escalation_grant(
        &self,
        tool_name: &str,
        args: &Value,
        workspace_root: &std::path::Path,
    ) -> bool {
        let (Some(store), Some(sid)) = (&self.store, &self.session_id) else {
            return false;
        };
        let mut chain: Vec<String> = vec![sid.clone()];
        let lineage_root = if let Some(ref pid) = self.parent_session_id {
            if !chain.contains(pid) {
                chain.push(pid.clone());
            }
            Some(pid.as_str())
        } else {
            sid.starts_with("sub_").then_some(sid.as_str())
        };
        if let Some(root) = lineage_root {
            if let Ok(ancestors) = nola_store::conversation_access::lineage(store, root) {
                for anc in ancestors {
                    if !chain.contains(&anc) {
                        chain.push(anc);
                    }
                }
            }
        }
        let escalate_pat = crate::policy::sandbox_escalate_resource_pattern(workspace_root);
        let cmd_trimmed = args
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let target_key = crate::policy::approval_target_key_for_workspace(
            tool_name,
            args,
            workspace_root,
        );
        for id in &chain {
            for grant in crate::policy::load_active_permission_grants(store, id, workspace_root) {
                if grant.session_id.is_none() || !grant.active {
                    continue;
                }
                if grant.rule.action != PermissionAction::Allow {
                    continue;
                }
                let pat = grant.rule.tool_pattern.as_str();
                if pat != tool_name && pat != "*" && !(pat == "bash" && tool_name == "pty_exec") {
                    continue;
                }
                match grant.rule.resource_pattern.as_deref() {
                    None | Some("*") => return true,
                    Some(rp) if rp == escalate_pat => return true,
                    Some(rp) => {
                        let raw_rp = rp.strip_prefix("exact:").unwrap_or(rp);
                        if raw_rp == target_key || cmd_trimmed.is_some_and(|c| raw_rp == c) {
                            return true;
                        }
                    }
                }
            }
        }
        false
    }

    /// Decide about a step that another agent program wants to take, by the rules for Nola's own tools.
    /// `Err` carries the reason for the program.
    pub fn permit(&self, spec: &ToolSpec, args: &Value, ctx: &ToolContext) -> Result<(), String> {
        let refusal = self.enforce_policy(&ToolRegistry::default(), spec, args, ctx, &mut None);
        refusal.map_or(Ok(()), |refusal| {
            let told = refusal.payload.to_model_value();
            Err(["message", "guidance"].iter().filter_map(|key| told[*key].as_str()).collect::<Vec<_>>().join(". "))
        })
    }

    fn effective_policy_snapshot(&self, workspace_root: &std::path::Path) -> EffectivePolicy {
        self.effective_policy_snapshot_with_source(workspace_root).0
    }

    fn effective_policy_snapshot_with_source(
        &self,
        workspace_root: &std::path::Path,
    ) -> (EffectivePolicy, bool) {
        let mut effective = self
            .policy
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone());
        let mut has_persisted_profile = false;
        if let (Some(store), Some(sid)) = (&self.store, &self.session_id) {
            let mut chain: Vec<String> = vec![sid.clone()];
            let lineage_root = if let Some(ref pid) = self.parent_session_id {
                if !chain.contains(pid) {
                    chain.push(pid.clone());
                }
                Some(pid.as_str())
            } else {
                sid.starts_with("sub_").then_some(sid.as_str())
            };
            if let Some(root) = lineage_root {
                if let Ok(ancestors) = nola_store::conversation_access::lineage(store, root) {
                    for anc in ancestors {
                        if !chain.contains(&anc) {
                            chain.push(anc);
                        }
                    }
                }
            }

            let unattended = self.approval.is_none();
            for id in &chain {
                if let Some(profile) = Self::read_session_meta_profile(store, id) {
                    if unattended {
                        // Unattended runs (IM gateway, scheduler, goals, workers) must only
                        // attenuate permissions, never escalate above the runner's ceiling.
                        effective.profile = match (effective.profile, profile) {
                            (nola_types::PermissionProfile::Cautious, _)
                            | (_, nola_types::PermissionProfile::Cautious) => nola_types::PermissionProfile::Cautious,
                            (nola_types::PermissionProfile::WorkspaceAuto, _)
                            | (_, nola_types::PermissionProfile::WorkspaceAuto) => nola_types::PermissionProfile::WorkspaceAuto,
                            (nola_types::PermissionProfile::AllowAll, nola_types::PermissionProfile::AllowAll) => nola_types::PermissionProfile::AllowAll,
                        };
                    } else {
                        effective.profile = profile;
                    }
                    has_persisted_profile = true;
                    break;
                }
            }
            // Strip previously loaded User-scope rules (durable grants & stored user rules)
            // before reloading fresh from Store, so mid-turn revocations take effect immediately.
            effective
                .rules
                .retain(|r| r.scope != nola_types::RuleScope::User);
            if !unattended {
                for id in &chain {
                    effective.apply_durable_grants(store, id, workspace_root);
                }
            }
            effective.apply_stored_user_rules(store);
            // A new limit counts at once.
            effective.apply_saved_limits(store);
            for id in &chain {
                let key = format!("plan_mode:{id}");
                if store.get_kv(&key).ok().flatten().is_some() {
                    effective.plan_mode = is_plan_mode(store, id);
                    break;
                }
            }
        }
        (effective, has_persisted_profile)
    }

    fn enforce_policy(
        &self,
        registry: &ToolRegistry,
        spec: &ToolSpec,
        args: &Value,
        ctx: &ToolContext,
        approved_decision: &mut Option<nola_types::PermissionDecision>,
    ) -> Option<ToolExecutionResult> {
        let workspace_root = ctx.workspace_root.as_path();
        *approved_decision = None;
        match self.scope() {
            Ok(scope) if !registry.bot_allows(&spec.schema.name, &scope.bot)
                || nola_types::conversation_access::spec_blocked(&scope.groups, spec) => {
                return Some(ToolExecutionResult::err_structured(
                    "conversation_access_denied",
                    "This tool is disabled for this conversation.",
                    None,
                ))
            }
            Err(error) => return Some(error),
            _ => {}
        }
        let effective = self.effective_policy_snapshot(workspace_root);
        let decision = effective.evaluate_with_store(spec, args, workspace_root, self.store.as_ref());
        match decision.action {
            PermissionAction::Allow => None,
            PermissionAction::Deny => {
                if decision
                    .reason
                    .starts_with("unable to determine target path(s)")
                {
                    let missing: Vec<String> = spec
                        .schema
                        .parameters
                        .get("required")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|k| k.as_str())
                                .filter(|k| {
                                    args.get(*k)
                                        .is_none_or(|v| v.is_null() || v.as_str() == Some(""))
                                })
                                .map(ToString::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    let msg = if missing.is_empty() {
                        format!(
                            "invalid arguments for '{}': {}",
                            spec.schema.name, decision.reason
                        )
                    } else {
                        format!(
                            "missing required parameter(s) [{}] for '{}': {}",
                            missing.join(", "),
                            spec.schema.name,
                            decision.reason
                        )
                    };
                    return Some(ToolExecutionResult::err_structured(
                        "invalid_arguments",
                        msg,
                        Some(json!({
                            "domain": decision.domain,
                            "missing_required": missing,
                        })),
                    ));
                }
                let code = if effective.plan_mode && decision.reason.starts_with("Plan Mode is active:") {
                    "plan_mode_blocked"
                } else {
                    "permission_denied"
                };
                Some(ToolExecutionResult::err_structured(
                    code,
                    decision.reason,
                    Some(json!({"domain": decision.domain})),
                ))
            }
            PermissionAction::Ask => {
                let approved = self.approval.as_ref().is_some_and(|cb| request_approval(cb, workspace_root, spec, args, &decision.reason));
                // Closing a pending approval during Stop is not a denial. Check
                // at the decision boundary, before any sibling can finish later.
                if ctx.cancel.as_deref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) {
                    return Some(ToolExecutionResult::err_structured("cancelled", "Approval cancelled", None));
                }
                if approved {
                    *approved_decision = Some(decision);
                    return None;
                }
                let reason = if self.approval.is_some() {
                    "user approval denied or unavailable"
                } else {
                    "user approval unavailable in non-interactive mode"
                };
                Some(ToolExecutionResult::err_structured(
                    "approval_required",
                    format!("{reason}: {}", decision.reason),
                    Some(json!({
                        "domain": decision.domain,
                        "tool": spec.schema.name,
                        "action": args.get("action").and_then(Value::as_str),
                        "executed": false,
                        "guidance": "This call did NOT run. Report that it was not performed because approval was not granted. Do not claim success, retry or bypass the decision."
                    })),
                ))
            }
        }
    }
}

fn extract_result_error_text(payload: &nola_types::ToolModelPayload) -> String {
    match payload {
        nola_types::ToolModelPayload::Text(text) => text.clone(),
        nola_types::ToolModelPayload::Structured {
            model_data,
            ui_summary,
        } => {
            let mut parts = Vec::new();
            for key in ["stderr", "stdout", "message", "output", "screen"] {
                if let Some(s) = model_data.get(key).and_then(Value::as_str) {
                    if !s.is_empty() {
                        parts.push(s);
                    }
                }
            }
            if !ui_summary.is_empty() {
                parts.push(ui_summary.as_str());
            }
            if parts.is_empty() {
                payload.to_model_string()
            } else {
                parts.join("\n")
            }
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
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

    fn blocked_groups(&self) -> Result<std::collections::BTreeSet<String>, ToolExecutionResult> {
        match (&self.store, &self.session_id) {
            (Some(store), Some(id)) => {
                nola_store::conversation_access::blocked(store, id).map_err(|e| {
                    ToolExecutionResult::err_structured(
                        "conversation_access_unavailable",
                        e.to_string(),
                        None,
                    )
                })
            }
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
        if let Some(blocked) = self.enforce_policy(&spec, &args, &ctx.workspace_root, &mut approved_decision) {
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
                        if let Some(blocked) = self.enforce_policy(&spec, &args, &ctx.workspace_root, &mut approved_decision)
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
                if let Some(blocked) = self.enforce_policy(&spec, &args, &ctx.workspace_root, &mut approved_decision) {
                    return MiddlewareOutcome {
                        result: blocked,
                        reminders,
                    };
                }
            }
        }

        // Stage 4: Execute tool handler
        let latest = self.effective_policy_snapshot(&ctx.workspace_root);
        let decision = latest.evaluate(&spec, &args, &ctx.workspace_root);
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
        let result = match self.blocked_groups() {
            Ok(groups) => registry.execute_scoped(tool_name, ctx, args.clone(), &groups),
            Err(error) => error,
        };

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

    fn effective_policy_snapshot(&self, workspace_root: &std::path::Path) -> EffectivePolicy {
        let mut effective = self
            .policy
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_else(|poisoned| poisoned.into_inner().clone());
        if let (Some(store), Some(sid)) = (&self.store, &self.session_id) {
            match store.get_kv(&format!("session_meta:{sid}")) {
                Ok(Some(meta)) if meta.is_object() => {
                    if let Some(value) = meta.get("permissionProfile").or_else(|| meta.get("permission_profile")) {
                        effective.profile = value.as_str()
                            .and_then(|profile| PermissionProfile::parse_strict(profile).ok())
                            .unwrap_or(PermissionProfile::Cautious);
                    }
                }
                Ok(Some(_)) | Err(_) => effective.profile = PermissionProfile::Cautious,
                Ok(None) => {}
            }
            effective.apply_durable_grants(store, sid, workspace_root);
            let key = format!("plan_mode:{sid}");
            if store.get_kv(&key).ok().flatten().is_some() {
                effective.plan_mode = is_plan_mode(store, sid);
            }
        }
        effective
    }

    fn enforce_policy(
        &self,
        spec: &ToolSpec,
        args: &Value,
        workspace_root: &std::path::Path,
        approved_decision: &mut Option<nola_types::PermissionDecision>,
    ) -> Option<ToolExecutionResult> {
        *approved_decision = None;
        match self.blocked_groups() {
            Ok(groups) if nola_types::conversation_access::spec_blocked(&groups, spec) => {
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
        let decision = effective.evaluate(spec, args, workspace_root);
        match decision.action {
            PermissionAction::Allow => None,
            PermissionAction::Deny => {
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
                let (approved, has_callback) = match self.approval.as_ref() {
                    Some(cb) => (cb(spec, args, &decision.reason), true),
                    None => (false, false),
                };
                if approved {
                    *approved_decision = Some(decision);
                    None
                } else if has_callback {
                    Some(ToolExecutionResult::err_structured(
                        "approval_required",
                        format!("user approval denied or unavailable: {}", decision.reason),
                        Some(json!({"domain": decision.domain})),
                    ))
                } else {
                    Some(ToolExecutionResult::err_structured(
                        "approval_required",
                        format!(
                            "user approval unavailable in non-interactive mode: {} (hint: run in an interactive TTY or pass --yes / --permission-profile allow_all)",
                            decision.reason
                        ),
                        Some(json!({
                            "domain": decision.domain,
                            "hint": "Run in an interactive TTY or pass --yes / --permission-profile allow_all"
                        })),
                    ))
                }
            }
        }
    }
}

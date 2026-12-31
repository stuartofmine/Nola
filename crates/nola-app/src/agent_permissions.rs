//! What the coding agents may do is decided here, by the rules for Nola's own tools. If a person
//! has to decide, the question goes to the same place as a question from Nola itself.
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, OnceLock};

use nola_engine::{ApprovalCallback, EffectivePolicy, HookRunner, ToolExecutionMiddleware, UserInputCallback};
use nola_store::Store;
use nola_tools::{ToolContext, ToolRegistry};
use nola_types::{CapabilityDomain, PermissionProfile, ToolSchema, ToolSpec, ToolTier};
use serde_json::{json, Value};

use crate::execution_backends::ExternalTurnPolicy;

pub(crate) const NOBODY_ANSWERS: &str = "Nobody answered. Decide yourself, go on, and say in your reply what you assumed.";
const PLAN_IS_READ: &str = "The person reads the plan in your reply and decides there. Give the plan as your reply and end your turn.";

pub(crate) struct AgentPermissions {
    rules: ToolExecutionMiddleware,
    question: Option<UserInputCallback>,
    context: ToolContext,
    profile: PermissionProfile,
    plan_mode: bool,
}

impl AgentPermissions {
    /// `approval` and `question` are `None` when nobody is there, as in a dispatched task.
    pub(crate) fn new(
        conversation: Option<(&Store, &str)>, workspace: &Path, policy: EffectivePolicy,
        approval: Option<ApprovalCallback>, question: Option<UserInputCallback>, cancel: &Arc<AtomicBool>,
    ) -> Self {
        let (profile, plan_mode) = (policy.profile, policy.plan_mode || policy.read_only);
        let mut rules = ToolExecutionMiddleware::new(policy, HookRunner::default(), approval);
        if let Some((store, id)) = conversation.filter(|(_, id)| !id.trim().is_empty()) {
            rules = rules.with_persistence(store.clone(), id.trim());
        }
        let context = ToolContext::new(workspace).with_cancel(Arc::clone(cancel));
        Self { rules, question, context, profile, plan_mode }
    }

    /// For work that nobody watches, on behalf of a conversation if there is one.
    pub(crate) fn unattended(
        store: &Store, conversation: Option<&str>, workspace: &Path, turn: &crate::turn_context::ResolvedTurnPolicy, cancel: &Arc<AtomicBool>,
    ) -> Self {
        let plan_mode = conversation.is_some_and(|id| crate::runtime_state::load_conversation_control_state(store, id).plan_mode);
        let home = crate::config::default_home_dir();
        let policy = crate::turn_context::hydrate_effective_policy(store, workspace, Some(&home), turn, turn.network_allowed, plan_mode);
        Self::new(conversation.map(|id| (store, id)), workspace, policy, None, None, cancel)
    }

    pub(crate) fn turn_policy(&self) -> ExternalTurnPolicy {
        ExternalTurnPolicy { permission_profile: self.profile, plan_mode: self.plan_mode }
    }

    fn permit(&self, tool: &str, args: &Value) -> Result<(), String> {
        self.rules.permit(&spec_of(tool), args, &self.context)
    }

    /// Whether somebody is there to answer a question.
    pub(crate) fn can_ask(&self) -> bool { self.question.is_some() }

    /// For an agent that names its steps in the way of Nola and has no sandbox of its own.
    pub(crate) fn may_do(&self, tool: &str, args: &Value) -> Result<(), String> {
        let mut args = args.clone();
        if tool == "bash" {
            let folder = &self.context.workspace_root;
            let cwd = args["cwd"].as_str().map_or_else(|| folder.clone(), |cwd| folder.join(cwd));
            let leaves = nola_engine::policy::shell_command_leaves_folder(args["command"].as_str().unwrap_or_default(), &cwd, folder);
            if leaves { args["require_escalated"] = json!(true); }
        }
        self.permit(tool, &args)
    }

    /// The end of a plan is the reply. The person decides there, and says so.
    pub(crate) fn may_leave_plan(&self) -> Result<(), String> {
        if self.plan_mode { Err(PLAN_IS_READ.into()) } else { Ok(()) }
    }

    pub(crate) fn ask(&self, question: &Value) -> Option<String> {
        let labels: Vec<String> = question["options"].as_array().into_iter().flatten()
            .filter_map(|option| option["label"].as_str().map(str::to_owned)).collect();
        // The answer is a label. What a label means belongs to the question.
        let meanings: Vec<String> = question["options"].as_array().into_iter().flatten().filter_map(|option| {
            let (label, meaning) = (option["label"].as_str()?, option["description"].as_str()?.trim());
            (!meaning.is_empty()).then(|| format!("{label} — {meaning}"))
        }).collect();
        let mut text = question["question"].as_str()?.to_owned();
        if !meanings.is_empty() { text = format!("{text}\n\n{}", meanings.join("\n")); }
        self.question.as_ref()?(&text, &labels)
    }

    /// The answer to a `can_use_tool` request of Claude Code.
    pub(crate) fn answer_claude(&self, request: &Value) -> Value {
        let (name, input) = (request["tool_name"].as_str().unwrap_or_default(), &request["input"]);
        let refuse = |reason: &str| json!({ "behavior": "deny", "message": reason });
        match name {
            "ExitPlanMode" => return refuse(PLAN_IS_READ),
            "AskUserQuestion" => {
                let mut answers = serde_json::Map::new();
                for question in input["questions"].as_array().into_iter().flatten() {
                    let Some(answer) = self.ask(question) else { return refuse(NOBODY_ANSWERS) };
                    answers.insert(question["question"].as_str().unwrap_or_default().into(), answer.into());
                }
                let mut answered = input.clone();
                answered["answers"] = answers.into();
                return json!({ "behavior": "allow", "updatedInput": answered });
            }
            _ => {}
        }
        // Claude Code runs commands without a sandbox and names the path that a command wants to leave the folder for.
        // Also run Nola's own shell workspace-escape check when blocked_path is absent.
        let mut leaves = request["blocked_path"].as_str().is_some_and(|path| {
            let path = nola_tools::canonicalize_nearest_ancestor(&self.context.workspace_root.join(path));
            !nola_tools::path_within_workspace(&self.context.workspace_root, &path)
        });
        if !leaves && matches!(name, "Bash" | "PowerShell" | "Monitor") {
            if let Some(cmd) = input["command"].as_str() {
                leaves = nola_engine::policy::shell_command_leaves_folder(cmd, &self.context.workspace_root, &self.context.workspace_root);
            }
        }
        let (tool, args) = nola_call(name, input, leaves);
        match self.permit(&tool, &args) {
            Ok(()) => json!({ "behavior": "allow", "updatedInput": input }),
            Err(reason) => refuse(&reason),
        }
    }

    /// The answer to a request of the Codex app-server. Every kind of request has a form of its own, and an
    /// answer in another form counts as a refusal. `changes` belong to the file change that is asked about.
    /// `None`: not something Nola can do.
    pub(crate) fn answer_codex(&self, method: &str, params: &Value, changes: Option<&Value>, nola_tools: bool) -> Option<Value> {
        let accepts = |decision: Result<(), String>| if decision.is_ok() { "accept" } else { "decline" };
        Some(match method {
            "item/commandExecution/requestApproval" => {
                let raw_command = params["command"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| {
                        params["command"].as_array().map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                    })
                    .unwrap_or_default();
                let command = crate::execution_backends::plain_command(&raw_command);
                // Beyond the first check of every command, Codex asks when a command has to leave its sandbox.
                let leaves = self.profile != PermissionProfile::Cautious || !params["reason"].is_null();
                json!({ "decision": accepts(self.permit("bash", &shell_args(&command, params["cwd"].as_str(), leaves))) })
            }
            "item/fileChange/requestApproval" => {
                let patch = patch_text(changes.unwrap_or(&Value::Null), params["grantRoot"].as_str());
                json!({ "decision": accepts(self.permit("apply_patch", &json!({ "patch": patch }))) })
            }
            "mcpServer/elicitation/request" => {
                let server = params["serverName"].as_str().unwrap_or_default();
                let is_call = params.pointer("/_meta/codex_approval_kind") == Some(&json!("mcp_tool_call"));
                let tool = params["message"].as_str().and_then(|text| text.split('"').nth(1)).unwrap_or("tool");
                let accept = is_call && if server == "nola" { nola_tools } else {
                    self.permit(&format!("mcp__{server}__{tool}"), params.pointer("/_meta/tool_params").unwrap_or(&Value::Null)).is_ok()
                };
                json!({ "action": if accept { "accept" } else { "decline" } })
            }
            "item/tool/requestUserInput" => {
                let mut answers = serde_json::Map::new();
                for question in params["questions"].as_array().into_iter().flatten() {
                    let Some(answer) = self.ask(question) else { break };
                    answers.insert(question["id"].as_str().unwrap_or_default().into(), json!({ "answers": [answer] }));
                }
                json!({ "answers": answers })
            }
            "item/permissions/requestApproval" => json!({ "permissions": {} }),
            "execCommandApproval" | "applyPatchApproval" => json!({ "decision": "denied" }),
            _ if method.to_ascii_lowercase().contains("approval") => json!({ "decision": "decline" }),
            _ => return None,
        })
    }
}

fn shell_args(command: &str, cwd: Option<&str>, leaves_sandbox: bool) -> Value {
    let mut args = json!({ "command": command });
    if let Some(cwd) = cwd { args["cwd"] = json!(cwd); }
    if leaves_sandbox { args["require_escalated"] = json!(true); }
    args
}

/// The call of Nola that does what this tool of Claude Code does.
fn nola_call(name: &str, input: &Value, leaves_folder: bool) -> (String, Value) {
    let file = |key: &str| {
        let mut args = input.clone();
        if let Some(path) = args.as_object_mut().and_then(|args| args.remove(key)) { args["path"] = path; }
        args
    };
    let (tool, args) = match name {
        "Read" | "NotebookRead" => ("read_file", file("file_path")),
        "Glob" | "LS" => ("glob", input.clone()),
        "Grep" => ("grep", input.clone()),
        "Write" => ("write_file", file("file_path")),
        "Edit" => ("edit_file", file("file_path")),
        "MultiEdit" => ("multi_edit_file", file("file_path")),
        "NotebookEdit" => {
            let mut args = file("notebook_path");
            args["action"] = json!("edit");
            ("notebook", args)
        }
        "Bash" | "PowerShell" | "Monitor" => {
            let leaves = leaves_folder || input["dangerouslyDisableSandbox"] == true;
            ("bash", shell_args(input["command"].as_str().unwrap_or_default(), None, leaves))
        }
        "WebFetch" => ("web_fetch", input.clone()),
        "WebSearch" => ("web_search", input.clone()),
        // Reading instructions changes nothing. What they lead to is asked about step by step.
        "Skill" => ("skill_load", input.clone()),
        other => (other, input.clone()),
    };
    (tool.into(), args)
}

fn spec_of(tool: &str) -> ToolSpec {
    static BUILT_IN: OnceLock<ToolRegistry> = OnceLock::new();
    if let Some(known) = BUILT_IN.get_or_init(ToolRegistry::with_builtin_tools).get(tool) { return known.spec(); }
    let domain = if tool.starts_with("mcp__") {
        CapabilityDomain::Mcp
    } else if matches!(tool, "generate_image" | "generate_video") {
        CapabilityDomain::Network
    } else {
        CapabilityDomain::System
    };
    ToolSpec {
        schema: ToolSchema { name: tool.into(), description: String::new(), parameters: json!({ "type": "object" }) },
        tier: ToolTier::Deferred, domain, read_only: tool == "skill_load",
    }
}

/// File changes of Codex as a patch that Nola's rules and the approval window can read.
fn patch_text(changes: &Value, folder: Option<&str>) -> String {
    let mut patch = String::from("*** Begin Patch\n");
    for change in changes.as_array().into_iter().flatten() {
        let (path, diff) = (change["path"].as_str().unwrap_or_default(), change["diff"].as_str().unwrap_or_default());
        match change.pointer("/kind/type").and_then(Value::as_str) {
            Some("add") => {
                patch.push_str(&format!("*** Add File: {path}\n"));
                for line in diff.lines() { patch.push_str(&format!("+{line}\n")); }
            }
            Some("delete") => patch.push_str(&format!("*** Delete File: {path}\n")),
            _ => {
                patch.push_str(&format!("*** Update File: {path}\n"));
                if let Some(to) = change.pointer("/kind/move_path").and_then(Value::as_str) { patch.push_str(&format!("*** Move to: {to}\n")); }
                patch.push_str(diff.trim_end());
                patch.push('\n');
            }
        }
    }
    // Asks for a whole folder outside the workspace.
    if let Some(folder) = folder { patch.push_str(&format!("*** Update File: {folder}\n")); }
    patch + "*** End Patch"
}

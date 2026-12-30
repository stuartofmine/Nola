// SPDX-License-Identifier: AGPL-3.0-only
//! Headless & host-bridge agent turn execution, streaming, and route override helpers.

use super::*;
use crate::json_args::JsonValueExt;
use crate::runtime_state::normalize_reasoning_effort;
use crate::turn_context::ChatAgent;

#[derive(Default)]
pub(super) struct HostRunOverrides {
    pub(super) locale: Option<String>,
    pub(super) session_id: Option<String>,
    pub(super) submission_id: Option<String>,
    pub(super) queued_user_command_id: Option<String>,
    pub(super) user_message_id: Option<String>,
    pub(super) assistant_message_id: Option<String>,
    pub(super) goal_control: Option<Value>,
    pub(super) goal_wake_id: Option<String>,
    pub(super) resume: Option<bool>,
    pub(super) connection_id: Option<String>,
    pub(super) model_id: Option<String>,
    pub(super) endpoint: Option<String>,
    pub(super) api_key: Option<String>,
    pub(super) protocol: Option<String>,
    pub(super) execution_backend: Option<String>,
    pub(super) execution_model: Option<String>,
    pub(super) external_session_id: Option<String>,
    pub(super) permission_profile: Option<PermissionProfile>,
    pub(super) plan_mode: Option<bool>,
    pub(super) memory_enabled: Option<bool>,
    pub(super) reasoning_effort: Option<String>,
    pub(super) temperature: Option<f64>,
    pub(super) top_p: Option<f64>,
    pub(super) top_k: Option<u32>,
    pub(super) generation: Option<nola_types::GenerationParams>,
    pub(super) max_output_tokens: Option<usize>,
    pub(super) max_iterations: Option<usize>,
    pub(super) context_window_tokens: Option<usize>,
    pub(super) image_input: Option<bool>,
    pub(super) reasoning_supported: Option<bool>,
    pub(super) tool_calls_supported: Option<bool>,
    pub(super) sampling_parameters: Option<bool>,
    pub(super) stream_reasoning: Option<bool>,
    pub(super) selected_experts: Vec<Value>,
    pub(super) expert_mentions: Vec<Value>,
    pub(super) context_components: Vec<Value>,
    pub(super) attachments: Vec<Value>,
    pub(super) automation_execution_lease: Option<Value>,
}

pub(super) fn extract_reasoning_effort_from_req(req: &Value) -> Option<String> {
    let budget = req.get("reasoning_selection").filter(|s| s["kind"] == "budget").and_then(|s| s["tokens"].as_u64());
    if let Some(tokens) = budget { return Some(format!("budget:{tokens}")); }
    req.str_non_empty(&["reasoning_effort", "reasoningEffort", "reasoning_tier", "reasoningTier"])
        .or_else(|| req.get("reasoning").and_then(|r| r.as_str().map(str::trim).filter(|s| !s.is_empty()).or_else(|| r.str_non_empty(&["effort", "value", "level"]))))
        .or_else(|| req.get("reasoning_selection").or_else(|| req.get("reasoningSelection")).and_then(|s| s.str_non_empty(&["effort", "value"])))
        .and_then(|raw| normalize_reasoning_effort(Some(raw)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HostPermissionDecision {
    pub(super) allow: bool,
    pub(super) allow_in_session: bool,
    pub(super) allow_always: bool,
}

fn is_allow_decision_str(d: &str) -> bool {
    matches!(
        d.trim().to_ascii_lowercase().as_str(),
        "allow" | "approve" | "approved" | "allow_once" | "allow_session"
            | "allow_conversation" | "allow_always" | "always" | "yes"
    )
}

pub(super) fn parse_permission_scope_is_always(msg: &Value) -> bool {
    msg.ptr_str(&["/scope", "/resolution/scope", "/grant_scope", "/grantScope"])
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "always" | "allow_always"))
        || msg.ptr_str(&["/decision", "/resolution/decision"])
            .is_some_and(|d| matches!(d.trim().to_ascii_lowercase().as_str(), "allow_always" | "always"))
}

pub(super) fn parse_permission_scope_is_session(msg: &Value) -> bool {
    msg.ptr_str(&["/scope", "/resolution/scope", "/grant_scope", "/grantScope"])
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "session" | "conversation" | "always" | "allow_session" | "allow_conversation" | "allow_always"))
        || msg.ptr_str(&["/decision", "/resolution/decision"])
            .is_some_and(|d| matches!(d.trim().to_ascii_lowercase().as_str(), "allow_session" | "allow_conversation" | "allow_always" | "always"))
        || msg.ptr_bool(&["/remember", "/resolution/remember", "/allow_in_session", "/allowInSession"]).unwrap_or(false)
}

pub(super) fn parse_permission_decision(msg: &Value) -> Option<HostPermissionDecision> {
    let allow = parse_permission_allow(msg)?;
    let allow_always = allow && parse_permission_scope_is_always(msg);
    Some(HostPermissionDecision { allow, allow_in_session: allow && (allow_always || parse_permission_scope_is_session(msg)), allow_always })
}

pub(super) fn parse_permission_allow(msg: &Value) -> Option<bool> {
    if let Some(b) = msg.bool_any(&["allow", "approved"]) { return Some(b); }
    if let Some(d) = msg.str_any(&["decision"]) { return Some(is_allow_decision_str(d)); }
    let res = msg.get("resolution")?;
    res.bool_any(&["allow", "approved"])
        .or_else(|| res.str_any(&["decision"]).map(is_allow_decision_str))
        .or_else(|| (res.str_any(&["type"]) == Some("intervention")).then_some(false))
}

pub(super) fn parse_user_input_answer(msg: &Value, req_id: Option<&str>) -> Option<Option<String>> {
    if msg.bool_any(&["cancelled", "canceled"]).unwrap_or(false) { return Some(None); }
    if let Some(s) = msg.str_any(&["answer", "response", "text", "value"]) { return Some(Some(s.to_string())); }
    let answers = msg.get("answers")?;
    if let Some(s) = answers.as_str() { return Some(Some(s.to_string())); }
    if let Some(map) = answers.as_object() {
        let v = req_id.and_then(|id| map.get(id)).or_else(|| map.values().next())?;
        return v.as_str().or_else(|| v.str_any(&["text", "answer", "value"])).map(|s| Some(s.to_string()));
    }
    let parts: Vec<String> = answers.as_array()?.iter()
        .filter_map(|i| i.as_str().or_else(|| i.str_any(&["text", "answer", "value"])).map(str::to_owned)).collect();
    (!parts.is_empty()).then(|| Some(parts.join("\n")))
}

fn print_retry(notice: &nola_llm::RetryNotice, locale: &str) {
    eprintln!("{}", crate::tui::reply_printer::for_stderr(&format!("\x1b[2m↻ {}\x1b[0m", notice.display_message(locale))));
}

pub(super) fn handle_run_subcommand(
    store: &Store, suite: &Arc<ModulesSuite>, db_path: &Path, workspace: &Path,
    home: &Option<PathBuf>, opts: &CliOptions, rest: &[String],
) -> Result<u8, String> {
    if opts.host_request_stdin {
        let mut raw = String::new();
        io::stdin().lock().read_line(&mut raw).map_err(|e| format!("failed to read host request from stdin: {e}"))?;
        let req: Value = serde_json::from_str(raw.trim()).map_err(|e| format!("invalid host request JSON on stdin: {e}"))?;

        if req.str_any(&["operation", "type"]).is_some_and(|op| op.eq_ignore_ascii_case("cancel")) {
            let sid = req.str_non_empty(&["conversation_id", "session_id", "conversationId"]).or(opts.session_id.as_deref()).unwrap_or("");
            if sid.is_empty() { return Err("cancel requires a session_id".into()); }
            let key = match req.str_any(&["expected_run_id"]) {
                Some(run) => format!("cancel_requested_run:{sid}:{run}"),
                None => format!("cancel_requested:{sid}"),
            };
            store.set_kv(&key, &json!({"cancel_requested": true, "requested_at_ms": now_ms()})).map_err(|e| e.to_string())?;
            println!("{}", json!({"ok": true, "cancel_requested": true, "cancelled": false, "session_id": sid}));
            let _ = io::stdout().flush();
            return Ok(0);
        }
        let goal_control = req.get("goal_control").filter(|v| !v.is_null());
        let goal_wake_id = req.str_non_empty(&["goal_wake_id"]);
        if (goal_wake_id.is_none() && !req["goal_wake_id"].is_null())
            || goal_control.is_some_and(|v| !v.is_object() || goal_wake_id.is_some()
                || v.str_non_empty(&["operationId", "operation_id"]).is_none()) {
            return Err("invalid_goal_control".into());
        }
        if req.str_any(&["operation", "type"]).is_some_and(|op| op.eq_ignore_ascii_case("goal_control"))
            || goal_control.is_some_and(|v| !matches!(v.str_non_empty(&["action"]), Some("start" | "resume"))) {
            let mut frame = req;
            if frame.str_non_empty(&["session_id", "conversation_id", "conversationId"]).is_none() {
                frame["session_id"] = json!(opts.session_id);
            }
            println!("{}", handle_host_goal_control_request(store, suite, &frame)?);
            let _ = io::stdout().flush();
            return Ok(0);
        }

        let prompt = req.str_any(&["prompt", "message", "user_message", "input", "text"]).map(ToString::to_string)
            .or_else(|| opts.prompt.clone())
            .or_else(|| (!rest.is_empty()).then(|| rest.join(" ")))
            .ok_or("host request missing 'prompt' or 'message'")?;
        let session_id = req.str_non_empty(&["conversation_id", "session_id", "conversationId"]).map(str::to_owned).or_else(|| opts.session_id.clone());
        let resume = req.bool_any(&["resume"]).or_else(|| session_id.as_deref().and_then(|id| store.get_session(id).ok().flatten()).map(|_| true));
        let mut connection_id = req.str_non_empty(&["connection_id", "connectionId"]).map(str::to_owned);
        let mut model_id = req.str_non_empty(&["model_id", "model", "modelId"]).map(str::to_owned);
        if let Some(pid) = req.str_non_empty(&["model_profile_id"]).filter(|p| p.starts_with("conn:") || p.starts_with("configured:conn:")) {
            let (id, name) = crate::conversation_model::profile_route(store, pid).ok_or("model_not_configured")?;
            if connection_id.as_ref().is_some_and(|c| c != &id) || model_id.as_ref().is_some_and(|m| m != &name) {
                return Err("model_not_configured".into());
            }
            connection_id = Some(id);
            model_id = Some(name);
        }
        let mc = req.val_any(&["model_capabilities", "modelCapabilities"]);
        let overrides = HostRunOverrides {
            session_id, resume, connection_id,
            goal_control: goal_control.cloned(),
            goal_wake_id: goal_wake_id.map(str::to_owned),
            submission_id: req.str_non_empty(&["submission_id", "run_id"]).map(str::to_owned),
            queued_user_command_id: req["queued_user_command_id"].as_str().map(str::to_owned),
            user_message_id: req.str_non_empty(&["user_message_id"]).map(str::to_owned),
            assistant_message_id: req.str_non_empty(&["assistant_message_id"]).map(str::to_owned),
            model_id,
            endpoint: req.str_non_empty(&["endpoint", "base_url", "baseURL"]).map(str::to_owned),
            api_key: req.str_any(&["api_key", "apiKey", "credential"]).map(str::to_owned),
            protocol: req.str_any(&["model_protocol", "modelProtocol", "protocol", "wire_protocol", "wireProtocol"]).map(str::to_owned),
            execution_backend: req.str_non_empty(&["execution_backend", "executionBackend", "backend_id", "backendId"]).map(str::to_owned),
            execution_model: req.str_non_empty(&["execution_model", "executionModel"]).map(str::to_owned),
            external_session_id: req.str_non_empty(&["external_session_id", "externalSessionId"]).map(str::to_owned),
            permission_profile: crate::runtime_state::request_permission_profile(&req)?,
            plan_mode: req.bool_any(&["plan_mode", "planMode"]),
            memory_enabled: req.bool_any(&["memory_enabled", "memoryEnabled", "auto_recall_memory"]).or_else(|| {
                std::env::var("NOLA_LONG_TERM_MEMORY_ENABLED").ok().and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                    "1" | "true" | "yes" | "on" => Some(true),
                    "0" | "false" | "no" | "off" => Some(false),
                    _ => None,
                })
            }),
            reasoning_effort: extract_reasoning_effort_from_req(&req),
            temperature: req.f64_any(&["temperature"]),
            top_p: req.f64_any(&["top_p", "topP"]),
            top_k: req.u64_any(&["top_k", "topK"]).filter(|&n| n >= 1).and_then(|n| u32::try_from(n).ok()),
            generation: match req.get("generation_options").filter(|v| v.is_object()) {
                Some(options) => Some(crate::core_llm_bridge::generation_params(options)?),
                None => None,
            },
            max_output_tokens: req.u64_any(&["max_output_tokens", "maxOutputTokens"]).map(|n| n as usize),
            max_iterations: req.u64_any(&["max_iterations", "maxIterations"]).map(|n| n as usize),
            context_window_tokens: req.u64_any(&["context_window_tokens", "contextWindowTokens", "context_window"]).map(|n| n as usize),
            image_input: mc.and_then(|c| c.bool_any(&["vision_input", "image_input", "imageInput"])).or_else(|| req.bool_any(&["vision_input"])),
            reasoning_supported: mc.and_then(|c| c.bool_any(&["reasoning"])),
            tool_calls_supported: mc.and_then(|c| c.bool_any(&["native_tool_calls", "tool_calls", "toolCalls"])),
            sampling_parameters: mc.and_then(|c| c.bool_any(&["sampling_parameters", "samplingParameters"])),
            stream_reasoning: mc.and_then(|c| c.bool_any(&["stream_reasoning", "streamReasoning"])),
            selected_experts: req.arr_any(&["selected_experts", "selectedExperts"]).cloned().unwrap_or_default(),
            expert_mentions: req.arr_any(&["expert_mentions", "expertMentions"]).cloned().unwrap_or_default(),
            context_components: req.arr_any(&["context_components", "contextComponents"]).cloned().unwrap_or_default(),
            attachments: req.arr_any(&["attachments"]).cloned().unwrap_or_default(),
            locale: req.str_non_empty(&["locale"]).map(ToOwned::to_owned),
            automation_execution_lease: req.get("automation_execution_lease").filter(|v| v.is_object()).cloned(),
        };
        return execute_agent_turn(store, suite, db_path, workspace, home, opts, &prompt, Some(overrides));
    }

    // `-` names the standard input, on its own or next to an instruction.
    let words: Vec<&str> = rest.iter().map(String::as_str).filter(|word| *word != "-").collect();
    let wait = words.len() < rest.len();
    let typed = opts.prompt.clone().unwrap_or_else(|| words.join(" "));
    let prompt = if typed.trim().is_empty() {
        if io::stdin().is_terminal() { return Err("no prompt provided for `nola run`".into()); }
        let input = read_piped_input()?;
        if input.trim().is_empty() { return Err("no prompt provided for `nola run`".into()); }
        input
    } else {
        let input = if wait || piped_input_is_ready() { read_piped_input()? } else { String::new() };
        if input.trim().is_empty() { typed } else { format!("{typed}\n\n<stdin>\n{}\n</stdin>", input.trim_end()) }
    };
    execute_agent_turn(store, suite, db_path, workspace, home, opts, &prompt, None)
}

fn read_piped_input() -> Result<String, String> {
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    let mut raw = Vec::new();
    io::stdin().take(MAX_BYTES + 1).read_to_end(&mut raw).map_err(|e| format!("failed to read stdin: {e}"))?;
    if raw.len() as u64 > MAX_BYTES { return Err(format!("stdin exceeds {} MiB limit", MAX_BYTES / (1024 * 1024))); }
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

/// Whether text was piped in next to an instruction, as in `git diff | nola run "explain"`.
///
/// Programs often start Nola with a pipe that they never write to or close, so
/// this waits only briefly. `-` waits for as long as it takes.
#[cfg(unix)]
fn piped_input_is_ready() -> bool {
    use std::os::{fd::AsRawFd, unix::fs::FileTypeExt};
    let fd = io::stdin().as_raw_fd();
    let piped = fs::metadata("/dev/stdin").is_ok_and(|m| m.is_file() || m.file_type().is_fifo());
    let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    // SAFETY: `poll` is one valid descriptor entry for the duration of the call.
    piped && unsafe { libc::poll(&mut poll, 1, 1_000) } > 0
}

#[cfg(not(unix))]
fn piped_input_is_ready() -> bool { false }

pub(super) fn resolve_effective_network_allowed(
    opts: &CliOptions, cfg: &AppliedConfig, sec_policy: &crate::security_policy::SecurityPolicySnapshot,
) -> bool {
    resolve_network_allowed(opts, cfg)
        && sec_policy.tool_policy.domain_policies.network != crate::security_policy::ToolDomainDecision::Deny
}

fn enrich_route_from_overrides_and_catalog(
    store: &Store, cfg: &AppliedConfig, opts: &CliOptions,
    overrides: Option<&HostRunOverrides>, route: &mut ModelRouteConfig,
) {
    if let Some(ov) = overrides {
        if let Some(v) = ov.temperature { route.temperature = Some(v); }
        if let Some(v) = ov.top_p { route.top_p = Some(v); }
        if let Some(v) = ov.top_k { route.top_k = Some(v); }
        // The app sends the values of the conversation and leaves out what is off, so they replace the model's.
        if let Some(v) = &ov.generation { route.generation = v.clone(); }
        if let Some(v) = ov.max_output_tokens { route.max_output_tokens = Some(v); }
        if let Some(v) = ov.context_window_tokens { route.context_window = v; }
        if let Some(v) = ov.image_input { route.capabilities.image_input = v; }
        if let Some(v) = ov.reasoning_supported { route.capabilities.reasoning = v; }
        if let Some(v) = ov.tool_calls_supported { route.capabilities.tool_calls = v; }
        if let Some(sp) = ov.sampling_parameters {
            route.capabilities.sampling_parameters = sp;
            if !sp { route.temperature = None; route.top_p = None; route.top_k = None; }
        }
        if let Some(v) = ov.stream_reasoning { route.capabilities.stream_reasoning = v; }
    }
    if !route.capabilities.image_input && overrides.and_then(|o| o.image_input).is_none() {
        let ep_norm = route.endpoint.trim_end_matches('/');
        'scan: for c in store.list_module_records::<Value>("model_connection").unwrap_or_default() {
            if !ep_norm.is_empty() && c.str_or(&["base_url", "endpoint"], "").trim_end_matches('/') != ep_norm { continue; }
            for m in c.pointer("/catalog/models").and_then(Value::as_array).into_iter().flatten() {
                if m.str_or(&["model_id", "id"], "") == route.model {
                    let cat_img = m.pointer("/execution_capabilities/imageInput")
                        .or_else(|| m.pointer("/execution_capabilities/image_input")).and_then(Value::as_bool).unwrap_or(false)
                        || m.arr_any(&["modalities"]).is_some_and(|a| a.iter().any(|x| x.as_str() == Some("image")));
                    if cat_img { route.capabilities.image_input = true; }
                    break 'scan;
                }
            }
        }
        if !route.capabilities.image_input
            && !cfg.llm.connections.iter().any(|c| c.models.iter().any(|m| m.id == route.model && m.capabilities.is_some()))
            && crate::web_api::infer_model_capabilities(&route.model, None).image_input
        {
            route.capabilities.image_input = true;
        }
    }
    if nola_llm::normalized_wire_reasoning_effort(route.reasoning_effort.as_deref()).is_some() {
        route.capabilities.reasoning = true;
    }
    if opts.no_tools { route.capabilities.tool_calls = false; }
    crate::config::ensure_fresh_route_credentials(store, route);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_agent_turn(
    store: &Store, suite: &Arc<ModulesSuite>, db_path: &Path, workspace: &Path,
    home: &Option<PathBuf>, opts: &CliOptions, prompt: &str, overrides: Option<HostRunOverrides>,
) -> Result<u8, String> {
    let explicit_config_path = opts.config_file.clone()
        .or_else(|| std::env::var("NOLA_CONFIG").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(PathBuf::from));
    let cfg = match &explicit_config_path {
        Some(p) => crate::config::load_config_from_file(p, store)?,
        None => load_active_config(store),
    };
    let is_eval = std::env::var("NOLA_BENCHMARK_TOKEN").is_ok();
    let explicit_memory_override = if is_eval {
        Some(false)
    } else {
        overrides.as_ref().and_then(|o| o.memory_enabled).or_else(|| {
            std::env::var("NOLA_LONG_TERM_MEMORY_ENABLED").ok().and_then(|v| match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "yes" | "on" => Some(true),
                "0" | "false" | "no" | "off" => Some(false),
                _ => None,
            })
        })
    };
    let initial_turn_policy = crate::turn_context::resolve_turn_policy(store, &cfg, None, explicit_memory_override, None);
    let mut session_id = overrides.as_ref().and_then(|o| o.session_id.clone()).or_else(|| opts.session_id.clone());
    let mut resume = overrides.as_ref().and_then(|o| o.resume)
        .unwrap_or(opts.resume || opts.continue_last || opts.session_id.is_some());
    if session_id.is_none() && opts.continue_last {
        let git_root = crate::tui::detect_git_root_for_resume(workspace);
        if let Some(last) = crate::tui::pick_best_resume_session(store, workspace, git_root.as_deref()) {
            session_id = Some(last.id);
            resume = true;
        } else {
            resume = false;
        }
    }
    let effective_session_id = session_id.unwrap_or_else(new_id);
    if !opts.host_request_stdin && opts.session_id.is_some() {
        if store.get_session(&effective_session_id).ok().flatten().is_some()
            && !store.is_user_conversation_session(&effective_session_id).unwrap_or(true)
        {
            return Err(TuiLocale::from_env_or_override(opts.lang.as_deref(), None).pick([
                "That session belongs to an automation or internal task and cannot be resumed directly in CLI chat.",
                "该会话属于自动化执行或内部子任务，不能在命令行对话中直接续接。",
                "該對話屬於自動化執行或內部子任務，無法在命令列對話中直接續接。",
                "このセッションは自動化または内部タスク用のため、CLI チャットで直接再開できません。",
                "이 세션은 자동화 또는 내부 작업용이므로 CLI 대화에서 직접 이어갈 수 없습니다.",
                "Diese Sitzung gehört zu einer Automation oder internen Aufgabe und kann hier nicht fortgesetzt werden.",
                "Esta sesión pertenece a una automatización o tarea interna y no puede reanudarse aquí.",
                "Cette session appartient à une automatisation ou tâche interne et ne peut pas être reprise ici.",
                "Эта сессия принадлежит автоматизации или внутренней задаче и не может быть продолжена здесь.", "Essa sessão pertence a uma automação ou tarefa interna e não pode ser retomada diretamente no chat CLI.", "تنتمي تلك الجلسة إلى أتمتة أو مهمة داخلية ولا يمكن استئنافها مباشرة في دردشة CLI.", "Questa sessione appartiene a un'automazione o a un'attività interna e non può essere ripresa direttamente nella chat CLI.", "वह सत्र किसी ऑटोमेशन या आंतरिक कार्य से संबंधित है और उसे सीधे CLI चैट में फिर से शुरू नहीं किया जा सकता।", "Sesi tersebut milik otomasi atau tugas internal dan tidak dapat dilanjutkan langsung di obrolan CLI.",
            ]).into());
        }
    }
    let wanted_agent = overrides.as_ref().and_then(|o| o.execution_backend.as_deref()).or(opts.backend.as_deref()).map(str::trim);
    if let Some(name) = opts.backend.as_deref().map(str::trim) {
        if !name.eq_ignore_ascii_case("nola") && !crate::execution_backends::is_external_backend(Some(name)) {
            let known: Vec<&str> = nola_types::SUPPORTED_EXTERNAL_AGENTS.iter().map(|agent| agent.canonical_id).collect();
            return Err(format!("unknown --backend '{name}' (expected nola, {})", known.join(", ")));
        }
    }
    let wanted_model = overrides.as_ref().and_then(|o| o.execution_model.as_deref()).or(opts.model.as_deref());
    let agent = match wanted_agent {
        Some(name) => ChatAgent::named(name, wanted_model),
        // Another app that hosts the turn has read the chat itself.
        None if opts.host_request_stdin => None,
        None => ChatAgent::of(store, &effective_session_id)
            .map(|agent| ChatAgent { model: wanted_model.map(str::to_owned).or(agent.model), id: agent.id }),
    };
    let is_external_backend_override = agent.is_some();
    if is_external_backend_override {
        crate::turn_context::ensure_external_agent_allowed(&initial_turn_policy)?;
    }
    if let Some(bot) = crate::bot_conversation::conversation_bot_record(store, &effective_session_id) {
        if !bot.enabled {
            return Err("bot_paused".into());
        }
    }
    let _turn_permit = crate::continuity::TurnPermit::reserve(store, &effective_session_id)
        .map_err(|(_, message)| message)?;
    let mut route = if let Some(agent) = &agent {
        crate::turn_context::external_backend_route(
            agent.id.clone(),
            agent.model.clone().unwrap_or_default(),
            overrides.as_ref().and_then(|o| o.reasoning_effort.clone()).or_else(|| opts.reasoning_effort.clone()),
        )
    } else {
        resolve_route_with_overrides(&cfg, opts, overrides.as_ref(), Some((store, &effective_session_id)))
            .map_err(|error| {
                if (error == "model_not_configured" || error.starts_with("no model configured"))
                    && !opts.json_mode
                    && !opts.host_request_stdin
                {
                    TuiLocale::from_env_or_override(opts.lang.as_deref(), None)
                        .model_error_or_onboarding(!cfg.llm.connections.is_empty())
                        .into()
                } else { error }
            })?
    };
    enrich_route_from_overrides_and_catalog(store, &cfg, opts, overrides.as_ref(), &mut route);

    let queued_text = overrides.as_ref().and_then(|o| o.queued_user_command_id.as_deref())
        .map(|id| nola_modules::a2ui::queued_ui_action_text(store, &format!("agent_cmd_queue:{effective_session_id}"), id))
        .transpose()?;
    let prompt = queued_text.as_deref().unwrap_or(prompt);

    let explicit_profile = overrides.as_ref().and_then(|o| o.permission_profile).or_else(|| resolve_explicit_cli_profile(opts));
    let network_allowed = if opts.network_policy.is_some() {
        resolve_effective_network_allowed(opts, &cfg, &initial_turn_policy.security_policy)
    } else {
        initial_turn_policy.network_allowed
    };

    let loaded = explicit_profile.is_none()
        .then(|| EffectivePolicy::load(workspace, home.as_deref(), false, None, network_allowed));
    let initial = loaded.as_ref().map(|policy| policy.profile)
        .filter(|&profile| profile != PermissionProfile::default());
    let turn_policy = crate::turn_context::resolve_session_turn_policy(
        store, &cfg, &effective_session_id, explicit_memory_override, initial, explicit_profile,
    ).map_err(|error| error.to_string())?;
    let profile = turn_policy.effective_permission_profile;
    let workspace_trusted = profile == PermissionProfile::AllowAll;
    let mut policy = loaded.filter(|policy| !workspace_trusted && policy.profile == profile)
        .unwrap_or_else(|| EffectivePolicy::load(workspace, home.as_deref(), workspace_trusted, Some(profile), network_allowed));
    crate::web_api::apply_store_user_permission_rules(store, &mut policy);
    policy.apply_saved_limits(store);

    let fallbacks = fallback_resolver(&cfg);
    let mut http_caller = crate::config::http_model_caller(300).map_err(|e| e.user_friendly_message())?
        .with_fallbacks(fallbacks.clone());
    let retry_locale = crate::tui::tool_locale(overrides.as_ref().and_then(|ov| ov.locale.as_deref()).or(opts.lang.as_deref()));
    let (for_script, for_host) = (opts.json_mode, opts.host_request_stdin);
    http_caller = http_caller.with_retry_notice(move |notice| {
        let event = if for_host { notice.to_event(retry_locale) }
            else if for_script { json!(AgentEvent::ModelRetry(notice)) }
            else { return print_retry(&notice, retry_locale); };
        println!("{event}");
        let _ = io::stdout().flush();
    });
    let caller: Arc<dyn ModelCaller> = Arc::new(http_caller);
    let has_plan_mode_component = overrides.as_ref().is_some_and(|ov| ov.context_components.iter().any(|c| {
        c.str_any(&["kind"]).is_some_and(|k| k.eq_ignore_ascii_case("plan_mode"))
            || c.str_any(&["id"]).is_some_and(|id| id.contains("plan-mode") || id.contains("plan_mode"))
    }));
    let effective_plan_mode = overrides.as_ref().and_then(|ov| ov.plan_mode)
        .unwrap_or_else(|| has_plan_mode_component || nola_engine::is_plan_mode(store, &effective_session_id));
    if effective_plan_mode {
        policy = policy.with_plan_mode(true);
    }
    policy.read_only = opts.read_only;

    let active_toolsets = crate::runtime_state::load_conversation_control_state(store, &effective_session_id).active_toolset_ids;
    let mut registry = if opts.no_tools {
        ToolRegistry::default()
    } else {
        let mut r = suite.tool_registry();
        if opts.no_skills { for name in ["skill_load", "skill_skip", "github_skill"] { r.unregister(name); } }
        crate::orchestrator::tools::register_orchestration_tools(&mut r, store.clone());
        r
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&cancel));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&cancel));
    let hooks = crate::web_api::load_configured_hooks(store, workspace, home.as_deref(), workspace_trusted);

    if opts.debug {
        eprintln!(
            "[nola:debug] connection={} model={} protocol={} endpoint={} reasoning_effort={:?} profile={:?} tools={} fallbacks={} session={:?} resume={}",
            route.connection_id, route.model, route.protocol.as_str(), route.endpoint, route.reasoning_effort,
            profile, !opts.no_tools, fallbacks.as_ref().map_or(0, |r| r(&route).len()), effective_session_id, resume
        );
    }

    let json_mode = opts.json_mode || opts.host_request_stdin;
    let interactive_tty = !cfg!(test)
        && io::stdin().is_terminal()
        && io::stderr().is_terminal()
        && !opts.host_request_stdin
        && !json_mode;
    let planning = Arc::new(PlanningState::default());
    let stdout_lock = Arc::new(Mutex::new(()));

    let approval_cb: Option<ApprovalCallback> = if opts.host_request_stdin {
        let host_runtime = crate::shared_conversation_runtime();
        let host_interactions = host_runtime.interactions();
        let stdin_closed = Arc::new(AtomicBool::new(false));
        spawn_host_stdin_reader(
            Arc::clone(&host_runtime), Arc::clone(&host_interactions), effective_session_id.clone(),
            Arc::clone(&stdin_closed), Arc::clone(&cancel), store.clone(), Arc::clone(suite), Arc::clone(&stdout_lock),
        );
        #[cfg(target_os = "macos")]
        if !opts.no_tools {
            if let Some(base_computer) = registry.get("computer") {
                registry.register(Arc::new(MacHostComputerProxyTool {
                    spec: base_computer.spec(), hub: Arc::clone(&host_interactions),
                    session_id: effective_session_id.clone(), stdout_lock: Arc::clone(&stdout_lock),
                    stdin_closed: Arc::clone(&stdin_closed), cancel: Arc::clone(&cancel),
                }));
            }
        }
        let (out_lock_ap, sid_ap) = (Arc::clone(&stdout_lock), effective_session_id.clone());
        let approval = crate::turn_context::build_hub_approval_callback(
            store.clone(), Arc::clone(&host_interactions), effective_session_id.clone(),
            overrides.as_ref().and_then(|o| o.submission_id.clone()), workspace.to_path_buf(), String::new(),
            Duration::from_secs(300), Arc::clone(&cancel), Some(Arc::clone(&stdin_closed)),
            move |p| {
                let _g = out_lock_ap.lock().unwrap();
                println!("{}", json!({
                    "type": "permission_requested", "request_id": p.request_id, "call_id": p.request_id,
                    "tool": p.tool_name, "tool_name": p.tool_name, "resource": p.target_key,
                    "reason": p.reason, "risk_level": p.meta.risk_level, "allow_session_grant": p.meta.allow_session_grant,
                    "target_preview": p.meta.target_preview, "suggested_prefix": p.meta.suggested_prefix,
                    "arguments": p.review_args, "session_id": sid_ap
                }));
                let _ = io::stdout().flush();
                true
            },
            |_, _, _, _| {},
        );
        let (out_lock_ui, sid_ui) = (Arc::clone(&stdout_lock), effective_session_id.clone());
        let user_input_cb: UserInputCallback = crate::turn_context::build_hub_question_callback(
            Arc::clone(&host_interactions), effective_session_id.clone(), None, Duration::from_secs(300),
            true, Arc::clone(&cancel), Some(Arc::clone(&stdin_closed)),
            move |req_id, question, options| {
                let _g = out_lock_ui.lock().unwrap();
                println!("{}", json!({"type": "user_question", "request_id": req_id, "question": question, "options": options, "session_id": sid_ui}));
                let _ = io::stdout().flush();
            },
            |_, _, _| {},
        );
        planning.set_user_input_callback(Some(user_input_cb));
        Some(approval)
    } else if interactive_tty {
        let cancel_q = Arc::clone(&cancel);
        planning.set_user_input_callback(Some(Arc::new(move |q, opts| {
            crate::tui::prompt_question_line_mode_cancellable(q, opts, &cancel_q)
        })));
        Some(crate::tui::build_line_mode_approval_callback(store.clone(), effective_session_id.clone(), workspace.to_path_buf(), Arc::clone(&cancel)))
    } else {
        None
    };

    let atif_recorder = opts.atif_trajectory.as_ref().map(|p| -> Result<_, String> {
        reject_if_symlink(p)?;
        Ok(nola_engine::AtifRecorder::new_root(p, &effective_session_id, env!("CARGO_PKG_VERSION"), &route.model))
    }).transpose()?;

    if !opts.no_tools {
        register_planning_tools(store.clone(), &planning, &mut registry);
        let discovered_mcp_tools = crate::tool_catalog::local_mcp(suite, &mut registry, db_path, &effective_session_id);
        crate::execution_backends::ensure_external_expert_runner_registered();
        let mut sb = SubagentManager::new(store.clone(), Arc::clone(&caller)).with_source_delivery_check(crate::check_source_delivery);
        if let Some(ref rec) = atif_recorder { sb = sb.with_atif_recorder(Arc::clone(rec)); }
        let subagents = Arc::new(sb);
        let _ = subagents.reconcile_orphaned_tasks();
        subagents.configure_parent(route.clone(), policy.clone());
        subagents.configure_runtime(hooks.clone(), Some(Arc::clone(&cancel)));
        subagents.set_approval_callback(approval_cb.clone());
        subagents.set_tool_factory(Some(crate::build_subagent_tool_factory(suite, discovered_mcp_tools, active_toolsets.clone())));
        register_subagent_tools(&subagents, &mut registry);
        crate::register_media_generation_tools(&mut registry, Arc::new(store.clone()), db_path.parent().map(Path::to_path_buf));
        nola_engine::register_cluster_tools(subagents.cluster_bus(), subagents.cluster_blackboard(), "", effective_session_id.clone(), &mut registry);
    }

    let mut ctx = ToolContext::new(workspace);
    ctx.locale = crate::tui::tool_locale(opts.lang.as_deref());
    ctx.output_store = Arc::new(OutputStore::new(PathBuf::from(format!("{}.outputs", db_path.display()))));
    ctx.network_allowed = network_allowed;
    ctx.interactive_user_input = opts.host_request_stdin || interactive_tty;
    ctx.permission_profile = profile;
    ctx.sandbox_mode = SandboxMode::from_env();

    let cloud = caller.discloses_externally(&route);
    nola_modules::custom_tools::apply_active_toolsets(store, &mut registry, &active_toolsets);
    let execution = if let Some(ov) = overrides.as_ref().filter(|o| o.goal_control.is_some() || o.goal_wake_id.is_some()) {
        if !opts.host_request_stdin || ov.session_id.is_none() || is_external_backend_override
            || ov.queued_user_command_id.is_some() || ov.automation_execution_lease.is_some() || opts.no_tools {
            return Err("invalid_goal_control".into());
        }
        let run = ov.submission_id.as_deref().ok_or("invalid_goal_control")?;
        let assistant = ov.assistant_message_id.as_deref().ok_or("invalid_goal_control")?;
        let result = crate::conversation_goals::step_device(
            store, suite, &effective_session_id, &json!({"control": ov.goal_control}),
        ).map_err(|(_, message)| message)?;
        let instruction = &result["instruction"];
        if ov.goal_wake_id.as_ref().is_some_and(|id| result["goal_projection"]["active"]["id"] != id.as_str()) {
            return Err("goal_ownership_mismatch".into());
        }
        if instruction["type"] != "execute_goal" {
            emit_compact_json_line(&json!({"type":"goal_control_result","session_id":effective_session_id,"ok":true,"result":result}));
            return Ok(0);
        }
        let lease = crate::conversation_goals::begin_device_execution(
            store, &effective_session_id, run, assistant, instruction, workspace, Arc::clone(&cancel),
        )?;
        lease.register(&mut registry);
        Some(lease)
    } else { None };
    let objective = execution.as_ref().map(|lease| lease.objective().to_owned());
    let prompt = objective.as_deref().unwrap_or(prompt);
    let attachment_reads = !is_external_backend_override && registry.get("read_file").is_some();
    let mut engine = crate::turn_context::conversation_engine(store.clone(), Arc::new(registry), caller);
    if let Some(ref rec) = atif_recorder { engine = engine.with_atif_recorder(Arc::clone(rec)); }

    let json_schema: Option<Value> = opts.json_schema.as_ref().map(|raw| {
        let text = if Path::new(raw).is_file() { fs::read_to_string(raw).map_err(|e| e.to_string())? } else { raw.clone() };
        serde_json::from_str(&text).map_err(|e| format!("invalid --json-schema: {e}"))
    }).transpose()?;

    let mut frozen_blocks = crate::config::frozen_system_blocks_with_options(workspace, &cfg, !opts.no_tools, opts.host_request_stdin);
    if let Some(lease) = &execution {
        frozen_blocks.push(lease.instructions());
    } else if let Some(block) = crate::web_api::conversation_goal_block(store, &effective_session_id) {
        frozen_blocks.push(block);
    }
    if let Some(block) = crate::web_api::conversation_knowledge_block(store, &effective_session_id) {
        frozen_blocks.push(block);
    }
    frozen_blocks.extend(nola_modules::source_access::conversation_source_blocks(store, &effective_session_id, cloud));
    if let Some(block) = crate::web_api::available_subagent_experts_block(suite) {
        frozen_blocks.push(block);
    }
    let effective_lang = opts.lang.clone().or_else(|| std::env::var("NOLA_LANG").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    if let Some(ref lang) = effective_lang {
        frozen_blocks.push(nola_types::FrozenSystemBlock { id: "host_locale".into(), text: format!("Preferred response language/locale: {lang}") });
    }
    let mut input = crate::turn_attachments::TurnAttachments::prepare(
        Vec::new(), overrides.as_ref().map_or(&[][..], |ov| ov.attachments.as_slice()),
        &|mime| if is_external_backend_override { mime != "application/pdf" } else { nola_llm::takes_media(&route, mime) }, true,
    );
    append_expert_and_host_context_blocks(store, prompt, overrides.as_ref(), &mut frozen_blocks, &mut input)?;
    if !opts.allowed_dirs.is_empty() || !opts.skill_dirs.is_empty() || opts.no_skills || !opts.github_skills.is_empty() {
        let mut lines = Vec::new();
        if !opts.allowed_dirs.is_empty() {
            lines.push(format!("Allowed directories: {}", opts.allowed_dirs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")));
        }
        if opts.no_skills {
            lines.push("Skills disabled by --no-skills.".into());
        } else {
            if !opts.skill_dirs.is_empty() {
                lines.push(format!("Extra skill directories: {}", opts.skill_dirs.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")));
            }
            if !opts.github_skills.is_empty() { lines.push(format!("Requested GitHub skills: {}", opts.github_skills.join(", "))); }
        }
        frozen_blocks.push(nola_types::FrozenSystemBlock { id: "host_resource_hints".into(), text: lines.join("\n") });
    }

    let max_steps = overrides.as_ref().and_then(|o| o.max_iterations).or(opts.max_steps).or(cfg.max_iterations).unwrap_or(0);
    let (route_endpoint, route_model) = (route.endpoint.clone(), route.model.clone());
    let run_cfg = AgentRunConfig {
        session_id: Some(effective_session_id.clone()), resume, route, frozen_system_blocks: frozen_blocks,
        host_capabilities: HostCapabilities { interactive_user_input: opts.host_request_stdin || interactive_tty, network_allowed },
        policy, hooks, approval: approval_cb, max_steps, force_tool_set: opts.force_tool_set,
        stream: true, json_schema, cancel: Arc::clone(&cancel), auto_recall_memory: turn_policy.auto_recall_memory, inbox: None,
    };

    if opts.host_request_stdin && overrides.as_ref().is_some_and(|o| o.submission_id.is_some() && o.assistant_message_id.is_some()) {
        return run_canonical_mac_host_turn(
            store, workspace, opts, prompt, overrides.as_ref().unwrap(), &effective_session_id,
            &route_endpoint, &route_model, overrides.as_ref().and_then(|o| o.locale.as_deref()).or(effective_lang.as_deref()),
            attachment_reads, &mut ctx, input, planning.user_input_callback_for_session(&effective_session_id), engine, run_cfg, cancel, stdout_lock, execution,
        );
    }

    store.append_event(&effective_session_id, "chat_user", json!({"content": prompt}), nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE)
        .map_err(|e| e.to_string())?;
    let effective_prompt = input.render(prompt, attachment_reads.then_some(&mut ctx));
    let out_lock_ev = Arc::clone(&stdout_lock);
    let pin_new_model = !is_external_backend_override && (
        opts.model.as_deref().is_some_and(|name| !name.trim().is_empty())
        || opts.profile.as_deref().is_some_and(|name| PermissionProfile::parse(name).is_none())
    );
    let mut printer = crate::tui::reply_printer::ReplyPrinter::new();
    let shown = printer.shows_reply();
    let mut rows = (!json_mode).then(|| crate::tui::reply_printer::ToolRows::new(crate::tui::i18n::TuiLocale::from_env_or_override(effective_lang.as_deref(), None), workspace)).flatten();
    let emit_cli_event = |ev: AgentEvent| {
        if json_mode {
            if let Ok(line) = serde_json::to_string(&ev) {
                let _g = out_lock_ev.lock().unwrap();
                println!("{line}");
                let _ = io::stdout().flush();
            }
            return;
        }
        match ev {
            AgentEvent::TextDelta { delta } => {
                if let Some(rows) = rows.as_mut() { rows.before_text(&delta); }
                printer.push(&delta);
            }
            AgentEvent::StreamReset => {
                printer.reset();
                let Some(rows) = rows.as_mut() else { return };
                rows.clear();
                let label = crate::tui::i18n::TuiLocale::from_env_or_override(effective_lang.as_deref(), None).pick([
                    "↻ Retrying response stream…", "↻ 正在重试响应流…", "↻ 正在重試回應串流…",
                    "↻ 応答ストリームを再試行しています…", "↻ 응답 스트림을 다시 시도하는 중…",
                    "↻ Antwort-Stream wird erneut versucht…", "↻ Reintentando flujo de respuesta…",
                    "↻ Nouvelle tentative du flux de réponse…", "↻ Повторная попытка потока ответа…", "↻ Tentando novamente o stream de resposta…", "↻ جارٍ إعادة محاولة بث الاستجابة…", "↻ Nuovo tentativo per il flusso di risposta…", "↻ प्रतिक्रिया स्ट्रीम पुनः प्रयास हो रहा है…", "↻ Mencoba ulang aliran respons…",
                ]);
                eprintln!("\n\x1b[2m{label}\x1b[0m");
            }
            AgentEvent::ModelRetry(notice) => print_retry(&notice, crate::tui::tool_locale(effective_lang.as_deref())),
            AgentEvent::ToolStarted { call_id, name, arguments, .. } => if let Some(rows) = rows.as_mut() {
                printer.finish();
                rows.started(call_id, name, &arguments);
            },
            AgentEvent::ToolFinished { call_id, name, is_error, cancelled, summary, .. } => {
                if let Some(rows) = rows.as_mut() {
                    printer.finish();
                    rows.finished(&call_id, &name, is_error, cancelled, &summary);
                } else if name == "computer" && (is_error || summary.starts_with('⚠')) {
                    let message: String = summary.chars().filter(|c| !c.is_control()).take(800).collect();
                    eprintln!("computer · {message}");
                }
            }
            _ => {}
        }
    };
    if opts.backend.is_some() || (agent.is_some() && opts.model.is_some()) { ChatAgent::choose(store, &effective_session_id, agent.as_ref()); }
    let res = if let Some(agent) = &agent {
        crate::turn_context::run_agent_turn_in_terminal(
            store, &effective_session_id, agent, &effective_prompt, prompt, workspace,
            overrides.as_ref().and_then(|o| o.external_session_id.as_deref()), run_cfg,
            planning.user_input_callback_for_session(&effective_session_id),
            None, json_mode, emit_cli_event,
        )
    } else {
        engine.run_with_model_selection(&ctx, &effective_prompt, input.media, run_cfg, None, pin_new_model, emit_cli_event)
    };
    printer.finish();
    drop(rows);
    let res = res.map_err(|e| {
        let message = crate::reasons::told(e, crate::tui::i18n::TuiLocale::from_env_or_override(effective_lang.as_deref(), None)).user_message;
        let _ = store.append_event(&effective_session_id, "turn_failed", json!({
            "type": "turn_failed", "session_id": effective_session_id, "error": message,
        }), nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE);
        message
    })?;

    ctx.pty.close_all();
    ctx.shell.close_for_conversation(&ctx.session_id);
    if let Some(ref out_path) = opts.output_file { write_turn_output_file(out_path, &res.final_text)?; }
    if !json_mode && !res.final_text.is_empty() {
        let text = if shown { "" } else { &res.final_text };
        let end = if res.final_text.ends_with('\n') || printer.is_formatted() { "" } else { "\n" };
        let mut out = io::stdout().lock();
        let _ = write!(out, "{text}{end}").and_then(|()| out.flush());
    }
    if !json_mode {
        let locale = crate::tui::i18n::TuiLocale::from_env_or_override(effective_lang.as_deref(), None);
        if let Some(note) = crate::orchestrator::still_working(store, &effective_session_id, locale) { eprintln!("{note}"); }
    }
    if res.cancelled { return Ok(130); }
    if let Some(reason) = res.stop_reason.as_deref() {
        eprintln!("{}", crate::tui::incomplete_turn_notice(reason, effective_lang.as_deref()));
        return Ok(1);
    }
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
fn spawn_host_stdin_reader(
    rt_reader: Arc<nola_engine::ConversationRuntime>,
    hub_reader: Arc<nola_engine::InteractionHub>,
    sid_reader: String,
    closed_reader: Arc<AtomicBool>,
    cancel_reader: Arc<AtomicBool>,
    store_reader: Store,
    suite_reader: Arc<ModulesSuite>,
    stdout_lock_reader: Arc<Mutex<()>>,
) {
    std::thread::spawn(move || {
        let single_pending = |req_id: Option<&str>, pred: fn(&nola_engine::PendingInteractionView) -> bool| {
            req_id.map(str::to_owned).or_else(|| {
                let m: Vec<_> = hub_reader.pending_for_conversation(&sid_reader).into_iter().filter(pred).collect();
                (m.len() == 1).then(|| m[0].request_id().to_string())
            })
        };
        let resolve_approval = |req_id: Option<&str>, decision: HostPermissionDecision| {
            let Some(id) = single_pending(req_id, |v| matches!(v, nola_engine::PendingInteractionView::Approval { .. })) else { return };
            let scope = if decision.allow_always { "always" } else if decision.allow_in_session { "session" } else { "once" };
            let resolution = nola_engine::ApprovalResolution::from_allow_and_scope(decision.allow, scope);
            if !hub_reader.resolve_approval(&sid_reader, &id, resolution) && resolution.grants_session() {
                let _ = hub_reader.resolve_approval(&sid_reader, &id, nola_engine::ApprovalResolution::AllowOnce);
            }
        };
        let resolve_question = |req_id: Option<&str>, answer: Option<String>| {
            if let Some(id) = single_pending(req_id, |v| matches!(v, nola_engine::PendingInteractionView::UserQuestion { .. })) {
                let _ = hub_reader.resolve_question(Some(&sid_reader), &id, answer);
            }
        };

        for line in io::stdin().lock().lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() { continue; }
            let Ok(msg) = serde_json::from_str::<Value>(trimmed) else { continue };
            let msg_type = msg.str_or(&["type", "kind", "operation"], "").trim().to_ascii_lowercase();
            let req_id = msg.str_non_empty(&["request_id", "requestId", "id"]).map(ToString::to_string);
            match msg_type.as_str() {
                "permission_response" | "approval_response" | "permission_decision" | "authorization" => {
                    resolve_approval(req_id.as_deref(), parse_permission_decision(&msg).unwrap_or(HostPermissionDecision {
                        allow: false, allow_in_session: false, allow_always: false,
                    }));
                }
                "user_input_response" | "user_question_response" | "user_answer" => {
                    resolve_question(req_id.as_deref(), parse_user_input_answer(&msg, req_id.as_deref()).flatten());
                }
                "device_tool_result" => if let Some(id) = req_id.as_deref() {
                    let _ = hub_reader.resolve_device_tool(Some(&sid_reader), id, msg.clone());
                },
                "cancel" => { cancel_reader.store(true, Ordering::SeqCst); let _ = rt_reader.request_cancel(&sid_reader); }
                "permission_profile_update" => {
                    if let Some(raw_profile) = msg.get("permission_profile").and_then(Value::as_str) {
                        if let Ok(parsed) = nola_types::PermissionProfile::parse_strict(raw_profile) {
                            let target_conv = msg
                                .get("conversation_id")
                                .and_then(Value::as_str)
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or(&sid_reader);
                            let _ = crate::runtime_state::override_permission_profile_for_turn(&store_reader, target_conv, parsed);
                        }
                    }
                }
                "slash_command_execute" => {
                    // The per-run pipe only accepts guidance for its admitted owner.
                    let result = crate::slash_commands::guide_host_turn(&store_reader, &sid_reader, &msg);
                    let _g = stdout_lock_reader.lock().unwrap_or_else(|e| e.into_inner());
                    emit_compact_json_line(&json!({
                        "type": "slash_command_result", "request_id": req_id, "result": result,
                        "conversation_id": sid_reader, "run_id": msg["run_id"],
                    }));
                }
                "goal_control" => {
                    let handled = if msg.str_non_empty(&["session_id", "conversation_id"])
                        .is_some_and(|id| nola_types::same_session_id(id, &sid_reader)) {
                        handle_host_goal_control_request(&store_reader, &suite_reader, &msg)
                    } else {
                        Err("goal_ownership_mismatch".to_owned())
                    };
                    let resp = match handled {
                        Ok(mut v) => {
                            if let Some(obj) = v.as_object_mut() {
                                obj.insert("type".into(), json!("goal_control_result"));
                                if let Some(ref rid) = req_id { obj.insert("request_id".into(), json!(rid)); }
                            }
                            v
                        }
                        Err(err) => json!({"type": "goal_control_result", "ok": false, "request_id": req_id, "error": err}),
                    };
                    let _g = stdout_lock_reader.lock().unwrap();
                    emit_compact_json_line(&resp);
                }
                _ => {
                    if let Some(decision) = parse_permission_decision(&msg) { resolve_approval(req_id.as_deref(), decision); }
                    else if let Some(answer) = parse_user_input_answer(&msg, req_id.as_deref()) { resolve_question(req_id.as_deref(), answer); }
                }
            }
        }
        closed_reader.store(true, Ordering::SeqCst);
        hub_reader.cancel_conversation(&sid_reader, false);
    });
}

#[allow(clippy::too_many_arguments)]
fn run_canonical_mac_host_turn(
    store: &Store, workspace: &Path, opts: &CliOptions, prompt: &str, ov: &HostRunOverrides,
    conv_id: &str, route_endpoint: &str, route_model: &str, effective_lang: Option<&str>,
    attachment_reads: bool, ctx: &mut ToolContext, input: crate::turn_attachments::TurnAttachments,
    questions: Option<UserInputCallback>,
    engine: AgentEngine, run_cfg: AgentRunConfig, cancel: Arc<AtomicBool>, stdout_lock: Arc<Mutex<()>>,
    execution: Option<nola_modules::goal_worker::GoalExecution>,
) -> Result<u8, String> {
    let run_id = ov.submission_id.clone().unwrap();
    let assistant_msg_id = ov.assistant_message_id.clone().unwrap();
    let source_host_id = crate::web_api::ensure_host_id(store);
    let exact_key = format!("exact_run_invocation:{conv_id}:{run_id}");
    let host_invocation_snapshot = json!({
        "primary": {
            "model_id": run_cfg.route.model, "endpoint": run_cfg.route.endpoint,
            "protocol": format!("{:?}", run_cfg.route.protocol),
            "image_input": run_cfg.route.capabilities.image_input,
            "reasoning": run_cfg.route.capabilities.reasoning,
            "tool_calls": run_cfg.route.capabilities.tool_calls
        },
        "generation": {
            "reasoning_effort": run_cfg.route.reasoning_effort,
            "temperature": run_cfg.route.temperature,
            "max_output_tokens": run_cfg.route.max_output_tokens
        },
        "permission_mode": run_cfg.policy.profile.as_str(),
        "plan_mode": run_cfg.policy.plan_mode
    });
    let inv_digest = nola_types::sha256_hex(format!("{conv_id}:{run_id}:{assistant_msg_id}").as_bytes());
    let automation_occ_id = ov.automation_execution_lease.as_ref()
        .and_then(|l| l.str_non_empty(&["occurrence_id"]))
        .map(ToString::to_string);
    let owner_key = format!("current_run:{conv_id}");
    store.with_write_tx(|tx| {
        if let Some(owner) = tx.get_kv(&owner_key)?.filter(|o| !o.is_null()) {
            let prev = owner["run_id"].as_str().unwrap_or_default();
            let seal = tx.get_kv(&format!("run_terminal:{prev}"))?;
            if seal.as_ref().is_none_or(|t| t["conversation_id"] != conv_id || t["run_id"] != prev) {
                return Err(nola_store::StoreError::Other("conversation_busy".into()));
            }
        }
        if let Some(command) = &ov.queued_user_command_id {
            if command != &run_id { return Err(nola_store::StoreError::Other("queued action identity mismatch".into())); }
            nola_modules::a2ui::consume_ui_action(tx, &format!("agent_cmd_queue:{conv_id}"), command, Some(prompt), None)?;
        }
        if let (Some(occ_id), Some(lease)) = (automation_occ_id.as_deref(), ov.automation_execution_lease.as_ref()) {
            let run = tx.get_module_record::<Value>("automation_run", occ_id)?.unwrap_or_default();
            if run["status"] != "running"
                || run["definition_revision"] != lease["definition_revision"]
                || run["worker_id"] != lease["worker_id"]
                || run["lease_token"] != lease["lease_token"]
                || lease.str_non_empty(&["lease_token"]).is_none()
                || run["lease_until_ms"].as_i64().unwrap_or_default() <= now_ms()
            {
                return Err(nola_store::StoreError::Other("Automation lease is no longer valid".into()));
            }
            let akey = format!("automation_exec_state:{occ_id}");
            let mut state = tx.get_kv(&akey)?.unwrap_or_else(|| json!({}));
            if !state["binding"].is_null() {
                return Err(nola_store::StoreError::Other("Automation occurrence already bound".into()));
            }
            let user_msg_id = ov.user_message_id.clone().unwrap_or_else(|| format!("{run_id}:user"));
            state["identity"] = json!({
                "conversation_id": conv_id, "submission_id": run_id,
                "user_message_id": user_msg_id, "assistant_message_id": assistant_msg_id
            });
            state["binding"] = json!({
                "occurrence_id": occ_id, "definition_revision": run["definition_revision"],
                "conversation_id": conv_id, "submission_id": run_id, "run_id": run_id,
                "assistant_message_id": assistant_msg_id, "invocation_config_digest": inv_digest,
                "bound_at_ms": now_ms()
            });
            tx.set_kv(&akey, &state)?;
        }
        tx.set_kv(&owner_key, &json!({
            "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_msg_id,
            "kind": "conversation", "status": "running", "host_worker_pid": std::process::id(),
            "host_worker_birth": crate::daemon::host_worker_birth(std::process::id()), "started_at_ms": now_ms()
        }))
    }).map_err(|e| e.to_string())?;

    let ckpt_sha = nola_types::sha256_hex(format!("checkpoint:{conv_id}:{run_id}").as_bytes());
    let core_session_id = match store.get_kv(&exact_key).ok().flatten() {
        Some(mut inv) => {
            let csid = inv.str_non_empty(&["core_session_id"]).map(ToString::to_string).unwrap_or_else(|| conv_id.to_string());
            let needs_host = inv.get("host_invocation").and_then(Value::as_object).is_none_or(|o| o.is_empty());
            if inv.get("checkpoint_sha256").is_none_or(Value::is_null) || needs_host {
                if let Some(obj) = inv.as_object_mut() {
                    obj.insert("core_session_id".into(), json!(csid));
                    if needs_host { obj.insert("host_invocation".into(), host_invocation_snapshot); }
                    if obj.get("checkpoint_sha256").is_none_or(Value::is_null) {
                        obj.insert("checkpoint_revision".into(), json!(1i64));
                        obj.insert("checkpoint_event_cursor".into(), json!(0i64));
                        obj.insert("checkpoint_sha256".into(), json!(ckpt_sha));
                    }
                }
                let _ = store.set_kv(&exact_key, &inv);
            }
            csid
        }
        None => {
            let _ = store.set_kv(&exact_key, &json!({
                "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_msg_id,
                "invocation_config_digest": inv_digest,
                "status": "running", "host_invocation": host_invocation_snapshot, "core_session_id": conv_id,
                "checkpoint_revision": 1i64, "checkpoint_event_cursor": 0i64, "checkpoint_sha256": ckpt_sha, "created_at_ms": now_ms()
            }));
            conv_id.to_string()
        }
    };

    let (trace_id, trace_seq) = (format!("trace-{run_id}"), std::sync::atomic::AtomicU64::new(0));
    let emit_line = |val: &Value| {
        if let Ok(line) = serde_json::to_string(val) {
            let _g = stdout_lock.lock().unwrap();
            println!("{line}");
            let _ = io::stdout().flush();
        }
    };
    emit_line(&json!({"type": "submission_admitted", "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_msg_id}));
    let emit_trace = |kind: &str, status: &str, span_id: Option<&str>, payload: Value| -> u64 {
        let seq = trace_seq.fetch_add(1, Ordering::SeqCst) + 1;
        emit_line(&json!({
            "type": kind, "canonical_run_id": run_id,
            "trace": {
                "schema_version": 1, "trace_id": trace_id, "run_id": run_id, "conversation_id": conv_id,
                "message_id": assistant_msg_id, "turn_id": run_id, "event_id": format!("{run_id}:ev:{seq}"),
                "sequence": seq, "emitted_at": crate::web_api::ms_to_rfc3339(now_ms()),
                "kind": kind, "span_id": span_id, "parent_span_id": Value::Null,
                "status": status, "visibility": "public", "payload": payload
            }
        }));
        seq
    };

    let (mut compactions, mut tool_count, mut recorded_surfaces) = (Vec::new(), 0usize, Vec::<Value>::new());
    let ui_owner = nola_modules::a2ui::UiSurfaceOwner {
        authority_id: crate::web_api::ensure_source_store_epoch(store), conversation_id: conv_id.to_string(),
        participant_id: "assistant".into(), context_id: "conversation".into(),
        originating_run_id: run_id.clone(), message_id: assistant_msg_id.clone(), part_id: String::new(),
    };
    let ui_surface_prefix = format!(
        "ui_{}",
        run_id.trim_start_matches("run-").chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect::<String>()
    );
    let mut ui_compiler = nola_modules::intelligent_ui::StreamingUiCompiler::with_surface_prefix(ui_surface_prefix.clone());
    let (mut visible_text_acc, mut committed_visible_text_len) = (String::new(), 0usize);

    if !prompt.trim().is_empty() {
        let now = now_ms();
        let user_msg_id = ov.user_message_id.clone().unwrap_or_else(|| format!("{run_id}:user"));
        store.with_write_tx(|tx| {
            if tx.conversation_deleted(conv_id)? {
                return Err(nola_store::StoreError::Other("conversation_deleted".into()));
            }
            if tx.get_session(conv_id)?.is_none() {
                tx.upsert_session(&nola_types::Session {
                    id: conv_id.to_string(), title: prompt.trim().chars().take(60).collect(),
                    workspace_root: workspace.to_string_lossy().to_string(),
                    model_connection: None, model_id: None, created_at_ms: now, updated_at_ms: now,
                })?;
            }
            // append_event already touches the session inside this transaction.
            tx.append_event(conv_id, "chat_user", json!({"id": user_msg_id, "message_id": user_msg_id, "content": prompt}), 50_000)
        }).map_err(|e| e.to_string())?;
    }
    let effective_prompt = input.render(prompt, attachment_reads.then_some(ctx));
    let mut journal_pub = crate::daemon::live_journal::LiveJournalPublisher::new(
        json!({
            "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_msg_id,
            "session_id": core_session_id, "created_at_ms": now_ms(),
            "automation_occurrence_id": automation_occ_id,
            "journal_identity": crate::daemon::journal_identity_value(store, conv_id, &run_id, &assistant_msg_id),
            "journal_seq": 0u64, "sequence": 1u64, "status": "running"
        }),
        source_host_id.clone(), 0, Some(workspace.to_path_buf()),
    );
    let host_runtime = crate::shared_conversation_runtime();
    host_runtime.begin_turn(conv_id, run_id.clone(), run_cfg.route.model.clone(), Arc::clone(&cancel));

    let emit_streaming_ui_output = |out: nola_modules::intelligent_ui::StreamingUiOutput,
                                    visible_text_acc: &mut String,
                                    journal_pub: &mut crate::daemon::live_journal::LiveJournalPublisher,
                                    recorded_surfaces: &mut Vec<Value>| {
        if !out.visible_text_delta.is_empty() {
            visible_text_acc.push_str(&out.visible_text_delta);
            let filtered = AgentEvent::TextDelta { delta: out.visible_text_delta.clone() };
            host_runtime.apply_event(conv_id, &filtered);
            for j in journal_pub.on_agent_event(store, &filtered) { emit_line(&j); }
            emit_line(&json!({"type": "text_delta", "delta": out.visible_text_delta, "session_id": conv_id}));
        }
        for update in out.updates {
            let result = if update.is_delete {
                nola_modules::a2ui::delete_ui_surface(store, conv_id, &update.surface_id)
            } else {
                nola_modules::a2ui::render_ui_surface_for_owner(store, ui_owner.clone(), &update.spec)
            };
            if let Ok(Some(snap)) = result {
                if let Ok(val) = serde_json::to_value(&snap) {
                    host_runtime.record_ui_surface(conv_id, val.clone());
                    for j in journal_pub.publish_ui_surface(store, &snap) { emit_line(&j); }
                    let sid = snap.identity.surface_id.as_str();
                    if let Some(ex) = recorded_surfaces.iter_mut().find(|s| s.pointer("/identity/surface_id").and_then(Value::as_str) == Some(sid)) {
                        *ex = val.clone();
                    } else {
                        recorded_surfaces.push(val.clone());
                    }
                    emit_line(&json!({"type": "ui_surface", "session_id": conv_id, "snapshot": val}));
                }
            }
        }
    };

    let on_event = |mut ev: AgentEvent| {
        if let Some(lease) = &execution { lease.observe(&ev); }
        match &ev {
            AgentEvent::StreamReset => {
                ui_compiler = nola_modules::intelligent_ui::StreamingUiCompiler::with_surface_prefix(ui_surface_prefix.clone());
                visible_text_acc.truncate(committed_visible_text_len.min(visible_text_acc.len()));
            }
            AgentEvent::TextDelta { delta } => {
                emit_streaming_ui_output(ui_compiler.push_delta(delta), &mut visible_text_acc, &mut journal_pub, &mut recorded_surfaces);
                return;
            }
            AgentEvent::ToolStarted { .. } => {
                emit_streaming_ui_output(ui_compiler.finish(), &mut visible_text_acc, &mut journal_pub, &mut recorded_surfaces);
                committed_visible_text_len = visible_text_acc.len();
            }
            AgentEvent::TurnCompleted { final_text, .. } => {
                if visible_text_acc.is_empty() && ui_compiler.surface_count() == 0
                    && ui_compiler.active_surface_id().is_none() && !final_text.is_empty()
                {
                    emit_streaming_ui_output(ui_compiler.push_delta(final_text), &mut visible_text_acc, &mut journal_pub, &mut recorded_surfaces);
                }
                emit_streaming_ui_output(ui_compiler.finish(), &mut visible_text_acc, &mut journal_pub, &mut recorded_surfaces);
            }
            _ => {}
        }
        if let AgentEvent::TurnCompleted { final_text, .. } = &mut ev {
            if ui_compiler.surface_count() > 0 || !visible_text_acc.is_empty() { final_text.clone_from(&visible_text_acc); }
        }
        host_runtime.apply_event(conv_id, &ev);
        for j in journal_pub.on_agent_event(store, &ev) { emit_line(&j); }
        match ev {
            AgentEvent::SessionStarted { .. } => { emit_trace("run.started", "running", None, json!({})); }
            AgentEvent::StreamReset => emit_line(&json!({"type": "stream_reset", "session_id": conv_id})),
            AgentEvent::ModelRetry(ref notice) => emit_line(&notice.to_event(crate::tui::tool_locale(ov.locale.as_deref()))),
            AgentEvent::ReasoningDelta { ref delta } if !delta.is_empty() => {
                emit_line(&json!({"type": "reasoning_delta", "delta": delta, "session_id": conv_id}));
            }
            AgentEvent::ToolStarted { ref call_id, ref name, .. } => {
                tool_count += 1;
                emit_trace("tool.started", "running", Some(call_id), json!({"call_id": call_id, "tool_name": name}));
            }
            AgentEvent::ToolFinished { ref call_id, ref name, is_error, ref summary, cancelled, .. } => {
                let state = if cancelled { "cancelled" } else if is_error { "failed" } else { "completed" };
                emit_trace("tool.completed", state, Some(call_id),
                    json!({"call_id": call_id, "tool_name": name, "summary": summary}));
            }
            AgentEvent::Compacted { tokens_before, tokens_after, .. } => {
                let pos = tool_count + compactions.len();
                let call_id = format!("compaction:{}", compactions.len() + 1);
                let now = now_ms();
                compactions.push((pos, json!({
                    "id": call_id, "call_id": call_id, "name": "context.compacted",
                    "arguments": {"tokens_before": tokens_before, "tokens_after": tokens_after},
                    "is_error": false, "summary": format!("{tokens_before} -> {tokens_after} tokens"),
                    "started_at_ms": now, "finished_at_ms": now
                })));
                emit_trace("context.compacted", "completed", None, json!({"summary": format!("Context compacted ({tokens_before} -> {tokens_after} tokens)")}));
            }
            _ => {}
        }
    };

    let turn_execution_backend = ov.execution_backend.as_deref();
    let is_external_turn = crate::execution_backends::is_external_backend(turn_execution_backend);
    let mut external_reported_model = ov.execution_model.clone();
    let max_steps = run_cfg.max_steps;
    let run_res = if is_external_turn {
        let ext_backend = turn_execution_backend.unwrap_or("codex");
        let norm_effort = normalize_reasoning_effort(run_cfg.route.reasoning_effort.as_deref());
        let permissions = crate::agent_permissions::AgentPermissions::new(
            Some((store, conv_id)), workspace, run_cfg.policy, run_cfg.approval, questions, &cancel,
        );
        crate::turn_context::run_external_agent_as_engine_turn(
            store, conv_id, ext_backend, &effective_prompt,
            if run_cfg.auto_recall_memory { prompt } else { "" }, workspace, ov.execution_model.as_deref(),
            norm_effort.as_deref(), ov.external_session_id.as_deref(), &permissions, &cancel, false, on_event,
            |sid| emit_line(&json!({"type": "status", "title": ext_backend, "detail": "external_session_started", "text": sid, "session_id": conv_id})),
        ).map(|(res, model)| { if model.is_some() { external_reported_model = model; } res })
    } else {
        engine.run_identified(ctx, &effective_prompt, input.media, run_cfg, Some(&run_id), on_event)
    };
    let run_res = match execution.map(|lease| lease.finish(&run_res, max_steps)) {
        Some(Err(error)) if run_res.is_ok() =>
            Err(nola_engine::AgentError::Store(nola_store::StoreError::Other(error))),
        _ => run_res,
    };
    let effective_attribution_model = if is_external_turn {
        external_reported_model.as_deref()
    } else {
        (!route_model.is_empty()).then_some(route_model)
    };
    ctx.pty.close_all();

    let transcript = |turn: nola_engine::CompletedTurnArtifact| {
        let mut tools: Vec<Value> = turn.tool_calls.iter().map(|t| {
            let mut v = t.to_legacy_web_json();
            v["id"] = json!(t.call_id);
            v["call_id"] = json!(t.call_id);
            v["is_error"] = json!(t.is_error);
            v
        }).collect();
        for (index, notice) in compactions { tools.insert(index.min(tools.len()), notice); }
        (turn.text, turn.reasoning, tools)
    };

    match run_res {
        Ok(res) => {
            emit_streaming_ui_output(ui_compiler.finish(), &mut visible_text_acc, &mut journal_pub, &mut recorded_surfaces);
            let eff_text = if ui_compiler.surface_count() > 0 || !visible_text_acc.is_empty() { visible_text_acc.as_str() } else { res.final_text.as_str() };
            let Some(artifact) = host_runtime.finish_turn_ok(conv_id, eff_text, res.usage.clone(), res.cancelled) else { return Ok(1) };
            let was_cancelled = artifact.cancelled;
            let reply_progress = artifact.reply_progress;
            let (final_text, acc_reasoning, recorded_tools) = transcript(artifact);
            let status = nola_engine::runtime::turn_completion_status(
                was_cancelled, res.stop_reason.as_deref(), &final_text, !recorded_surfaces.is_empty(),
            );
            let incomplete = status == "incomplete";
            let finished_journal = journal_pub.finish_parts(store, status, &final_text, &acc_reasoning, false);
            if !was_cancelled || !final_text.is_empty() || !acc_reasoning.is_empty() || !recorded_tools.is_empty() || !recorded_surfaces.is_empty() {
                let mut payload = json!({
                    "id": assistant_msg_id, "message_id": assistant_msg_id, "content": final_text,
                    "reasoning": acc_reasoning, "status": status, "stop_reason": res.stop_reason,
                    "cancelled": was_cancelled, "toolCalls": recorded_tools, "uiSurfaces": recorded_surfaces, "usage": res.usage
                });
                if let Some(progress) = reply_progress.filter(|_| status == "completed") {
                    payload["reply_progress"] = json!(progress);
                }
                crate::turn_context::apply_reply_attribution_fields(&mut payload, effective_attribution_model, false, turn_execution_backend, None, None);
                store.append_event(conv_id, "chat_assistant", payload, 50_000).map_err(|e| e.to_string())?;
            }
            emit_line(&json!({"type": "assistant_journal_committed_v1", "session_id": conv_id, "source_host_id": source_host_id, "through": finished_journal.latest_cursor}));
            let seq = emit_trace(if was_cancelled { "run.cancelled" } else if incomplete { "run.incomplete" } else { "run.completed" }, status, None, json!({}));
            journal_pub.run_state["status"] = json!(status);
            journal_pub.run_state["sequence"] = json!(seq);
            emit_line(&build_committed_context_usage_event(store, conv_id, &run_id, seq.min(i64::MAX as u64) as i64, &res.usage));
            let seal = crate::daemon::build_and_store_terminal_seal(store, &journal_pub.run_state, &finished_journal.final_text_part_id).map_err(|e| e.to_string())?;
            emit_line(&json!({"type": "assistant_run_terminal_committed_v1", "session_id": conv_id, "source_host_id": source_host_id, "run_id": run_id, "seal_digest": seal["seal_digest"]}));
            if was_cancelled {
                emit_line(&json!({"type": "turn_cancelled", "protocol_version": 1, "session_id": core_session_id, "turn_id": run_id, "canonical_run_id": run_id, "cursor": seq, "revision": seq, "reason": "cancelled_by_user"}));
                return Ok(0);
            }
            let mut terminal_event = json!({
                "type": if incomplete { "turn_failed" } else { "turn_completed" }, "protocol_version": 1,
                "session_id": core_session_id, "turn_id": run_id, "canonical_run_id": run_id, "cursor": seq, "revision": seq, "usage": res.usage
            });
            if incomplete {
                let reason = res.stop_reason.as_deref().unwrap_or("incomplete");
                terminal_event["code"] = json!(reason);
                terminal_event["reason"] = json!(crate::tui::incomplete_turn_notice(reason, effective_lang));
            }
            emit_line(&terminal_event);
            if let Some(ref out_path) = opts.output_file { write_turn_output_file(out_path, &final_text)?; }
            Ok(u8::from(incomplete))
        }
        Err(e) => {
            let err_msg = format_user_facing_run_error(&e.user_friendly_message(), route_endpoint);
            let err_msg = crate::reasons::explain(&err_msg, crate::tui::i18n::TuiLocale::from_env_or_override(effective_lang, None));
            let was_cancelled = cancel.load(Ordering::Relaxed) || matches!(e, nola_engine::AgentError::Cancelled);
            let artifact = if was_cancelled {
                host_runtime.finish_turn_ok(conv_id, "", Default::default(), true)
            } else {
                host_runtime.finish_turn_error(conv_id, err_msg.clone())
            };
            let Some(artifact) = artifact else { return Ok(1) };
            let was_cancelled = artifact.cancelled;
            let (acc_text, acc_reasoning, recorded_tools) = transcript(artifact);
            let status = if was_cancelled { "cancelled" } else { "failed" };
            let finished_err = journal_pub.finish_parts(store, status, &acc_text, &acc_reasoning, false);
            if !acc_text.is_empty() || !acc_reasoning.is_empty() || !recorded_tools.is_empty() || !recorded_surfaces.is_empty() {
                let mut err_payload = json!({
                    "id": assistant_msg_id, "message_id": assistant_msg_id, "content": acc_text,
                    "reasoning": acc_reasoning, "toolCalls": recorded_tools, "uiSurfaces": recorded_surfaces, "status": status
                });
                crate::turn_context::apply_reply_attribution_fields(&mut err_payload, effective_attribution_model, false, turn_execution_backend, None, None);
                let _ = store.append_event(conv_id, "chat_assistant", err_payload, 50_000);
            }
            let _ = store.append_event(conv_id, "run_error", json!({"run_id": run_id, "assistant_message_id": assistant_msg_id, "status": status, "error": err_msg}), 50_000);
            let seq = trace_seq.fetch_add(1, Ordering::SeqCst) + 1;
            journal_pub.run_state["status"] = json!(status);
            journal_pub.run_state["sequence"] = json!(seq);
            journal_pub.run_state["error"] = json!({"code": "run_failed", "message": err_msg});
            let seal = crate::daemon::build_and_store_terminal_seal(store, &journal_pub.run_state, &finished_err.final_text_part_id).map_err(|e| e.to_string())?;
            emit_line(&json!({"type": "assistant_run_terminal_committed_v1", "session_id": conv_id, "source_host_id": source_host_id, "run_id": run_id, "seal_digest": seal["seal_digest"]}));
            emit_line(&json!({"type": if was_cancelled { "turn_cancelled" } else { "turn_failed" }, "protocol_version": 1, "session_id": core_session_id, "turn_id": run_id, "canonical_run_id": run_id, "cursor": seq, "revision": seq, "reason": err_msg}));
            Err(err_msg)
        }
    }
}

fn write_turn_output_file(out_path: &Path, text: &str) -> Result<(), String> {
    reject_if_symlink(out_path)?;
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(out_path, text).map_err(|e| format!("failed to write --output '{}': {e}", out_path.display()))
}

pub(super) fn append_expert_and_host_context_blocks(
    store: &Store, prompt: &str, overrides: Option<&HostRunOverrides>,
    frozen_blocks: &mut Vec<nola_types::FrozenSystemBlock>, input: &mut crate::turn_attachments::TurnAttachments,
) -> Result<(), String> {
    let selections = overrides.into_iter().flat_map(|ov| ov.selected_experts.iter().chain(&ov.expert_mentions));
    frozen_blocks.extend(crate::turn_context::expert_blocks(store, selections, prompt, true)?);
    let Some(ov) = overrides else { return Ok(()) };
    let mut ctx_parts = Vec::new();
    for comp in &ov.context_components {
        let (kind, id) = (comp.str_or(&["kind"], "context"), comp.str_or(&["id"], ""));
        if comp.get("context_system_source").is_some() || kind == "main_expert_selection" || id == "nola.main-expert-selection" {
            continue;
        }
        let title = comp.pointer("/source/title").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or(kind);
        let content_text = match comp.get("content") {
            Some(Value::String(s)) => s.trim().to_string(),
            Some(other) if !other.is_null() => other.to_string(),
            _ => continue,
        };
        if content_text.is_empty() { continue; }
        if kind == "attachment" && comp.get("context_source_id").is_none() {
            input.add_document(title, content_text);
            continue;
        }
        let clipped = if kind == "attachment" {
            crate::turn_attachments::document_context(&content_text, None)
        } else {
            content_text.chars().take(4_000).collect()
        };
        let text = format!("[{title}]\n{clipped}");
        if let Some(source) = comp.get("context_source_id") {
            if let Some(source_id) = source.as_str().filter(|s| !s.is_empty()) {
                frozen_blocks.push(nola_types::FrozenSystemBlock::from_conversation_source(source_id, text));
            }
        } else if (kind == "platform_data" && id.starts_with("platform:")) || (kind == "web_retrieval" && id.starts_with("web:")) {
            frozen_blocks.push(nola_types::FrozenSystemBlock::from_conversation_source(id, text));
        } else {
            ctx_parts.push(text);
        }
    }
    if !ctx_parts.is_empty() {
        frozen_blocks.push(nola_types::FrozenSystemBlock { id: "host_context_components".into(), text: ctx_parts.join("\n\n") });
    }
    Ok(())
}

pub(super) fn format_user_facing_run_error(raw: &str, endpoint: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let ep_lower = endpoint.to_ascii_lowercase();
    let is_local_block = ["no route to host", "os error 65", "ehostunreach", "local network prohibited"].iter().any(|k| lower.contains(k));
    let is_lan = ["://192.168.", "://10.", "://172.", ".local"].iter().any(|k| ep_lower.contains(k));
    if is_local_block && is_lan {
        return crate::tui::i18n::TuiLocale::detect().fmt(
            [
                "Unable to connect to the LAN model service ({0}): macOS blocked local network access (No route to host / os error 65). Please allow Nola in System Settings → Privacy & Security → Local Network, or verify the LAN service is running and try again.\n\nOriginal error: {1}",
                "无法连接到局域网模型服务（{0}）：macOS 阻止了本地网络访问（No route to host / os error 65）。请在「系统设置 → 隐私与安全性 → 本地网络」中允许 Nola，或确认局域网服务已启动后重试。\n\n原始错误：{1}",
                "無法連線至區域網路模型服務（{0}）：macOS 封鎖了區域網路存取（No route to host / os error 65）。請在「系統設定 → 隱私權與安全性 → 區域網路」中允許 Nola，或確認區域網路服務已啟動後重試。\n\n原始錯誤：{1}",
                "LAN モデルサービス（{0}）に接続できません：macOS によりローカルネットワークアクセスがブロックされました（No route to host / os error 65）。「システム設定 → プライバシーとセキュリティ → ローカルネットワーク」で Nola を許可するか、LAN サービスが起動していることを確認して再試行してください。\n\n元のエラー：{1}",
                "LAN 모델 서비스({0})에 연결할 수 없습니다: macOS가 로컬 네트워크 접근을 차단했습니다(No route to host / os error 65). '시스템 설정 → 개인정보 보호 및 보안 → 로컬 네트워크'에서 Nola를 허용하거나 LAN 서비스가 실행 중인지 확인한 후 다시 시도하세요.\n\n원본 오류: {1}",
                "Verbindung zum LAN-Modelldienst ({0}) fehlgeschlagen: macOS hat den Zugriff auf das lokale Netzwerk blockiert (No route to host / os error 65). Bitte erlaube Nola unter Systemeinstellungen → Datenschutz & Sicherheit → Lokales Netzwerk oder prüfe, ob der LAN-Dienst läuft, und versuche es erneut.\n\nUrsprünglicher Fehler: {1}",
                "No se pudo conectar al servicio de modelos LAN ({0}): macOS bloqueó el acceso a la red local (No route to host / os error 65). Permite a Nola en Ajustes del Sistema → Privacidad y seguridad → Red local, o verifica que el servicio LAN esté activo e inténtalo de nuevo.\n\nError original: {1}",
                "Impossible de se connecter au service de modèle LAN ({0}) : macOS a bloqué l'accès au réseau local (No route to host / os error 65). Autorisez Nola dans Réglages Système → Confidentialité et sécurité → Réseau local, ou vérifiez que le service LAN est démarré puis réessayez.\n\nErreur d'origine : {1}",
                "Не удалось подключиться к локальному сервису модели ({0}): macOS заблокировала доступ к локальной сети (No route to host / os error 65). Разрешите Nola в «Системные настройки → Конфиденциальность и безопасность → Локальная сеть» или убедитесь, что сервис запущен, и повторите попытку.\n\nИсходная ошибка: {1}", "Não foi possível conectar ao serviço de modelo na LAN ({0}): o macOS bloqueou o acesso à rede local (No route to host / os error 65). Permita o Nola em Ajustes do Sistema → Privacidade e Segurança → Rede Local, ou verifique se o serviço na LAN está em execução e tente novamente.\n\nErro original: {1}", "تعذّر الاتصال بخدمة النموذج على الشبكة المحلية ({0}): حظر macOS الوصول إلى الشبكة المحلية (No route to host / os error 65). يُرجى السماح لـ Nola في إعدادات النظام ← الخصوصية والأمان ← الشبكة المحلية، أو التحقّق من أن خدمة الشبكة المحلية قيد التشغيل ثم المحاولة مرة أخرى.\n\nالخطأ الأصلي: {1}", "Impossibile connettersi al servizio del modello in LAN ({0}): macOS ha bloccato l'accesso alla rete locale (No route to host / os error 65). Consenti Nola in Impostazioni di Sistema → Privacy e sicurezza → Rete locale, oppure verifica che il servizio LAN sia in esecuzione e riprova.\n\nErrore originale: {1}", "LAN मॉडल सेवा ({0}) से कनेक्ट करने में असमर्थ: macOS ने लोकल नेटवर्क एक्सेस को ब्लॉक कर दिया है (No route to host / os error 65)। कृपया System Settings → Privacy & Security → Local Network में Nola को अनुमति दें, या जांचें कि LAN सेवा चल रही है और फिर प्रयास करें।\n\nमूल त्रुटि: {1}", "Tidak dapat terhubung ke layanan model LAN ({0}): macOS memblokir akses jaringan lokal (No route to host / os error 65). Izinkan Nola di Pengaturan Sistem → Privasi & Keamanan → Jaringan Lokal, atau pastikan layanan LAN sedang berjalan lalu coba lagi.\n\nKesalahan asli: {1}",
            ],
            &[("{0}", endpoint), ("{1}", raw)],
        );
    }
    raw.to_string()
}

pub(super) fn resolve_route_with_overrides(
    cfg: &AppliedConfig, opts: &CliOptions, overrides: Option<&HostRunOverrides>,
    conversation: Option<(&Store, &str)>,
) -> Result<ModelRouteConfig, String> {
    let mut connection = overrides.and_then(|o| o.connection_id.as_deref()).filter(|v| !v.trim().is_empty());
    if let Some(name) = opts.profile.as_deref().filter(|n| PermissionProfile::parse(n).is_none()) {
        let profile = if let Some(c) = cfg.connection(name) { c } else {
            let mut matches = cfg.connection_extras.iter().filter(|(_, ex)| ex.name.as_deref() == Some(name))
                .filter_map(|(id, _)| cfg.connection(id));
            let c = matches.next().ok_or("model_not_configured")?;
            if matches.next().is_some() { return Err("model_not_configured".into()); }
            c
        };
        if connection.is_some_and(|id| id != profile.id) { return Err("model_not_configured".into()); }
        connection = Some(profile.id.as_str());
    }
    let model = overrides.and_then(|o| o.model_id.as_deref()).or(opts.model.as_deref()).map(str::trim).filter(|m| !m.is_empty());
    let endpoint = overrides.and_then(|o| o.endpoint.as_deref()).or(opts.endpoint.as_deref()).map(str::trim).filter(|ep| !ep.is_empty());
    // A qualified name is still a binding when an endpoint override is supplied.
    let qualified = match (conversation, model) {
        (Some((store, _)), Some(name)) if endpoint.is_some() && name.contains(':') =>
            crate::config::explicit_model(store, cfg, name)?,
        _ => None,
    };
    let model = if let Some((id, name)) = &qualified {
        if connection.is_some_and(|other| other != id) { return Err("model_not_configured".into()); }
        connection = Some(id.as_str());
        Some(name.as_str())
    } else { model };
    let mut route = match (endpoint, model, conversation) {
        // A native endpoint with its own credential is independent of accounts
        // that happen to use the same URL. Do not inherit their keys or headers.
        (Some(ep), Some(name), _) if connection.is_none()
            && overrides.and_then(|o| o.api_key.as_deref()).is_some_and(|k| !k.is_empty()) =>
        {
            crate::config::ConnectionConfig { id: "host".into(), endpoint: ep.into(), ..Default::default() }
                .declared_route(name, cfg.network_policy.as_deref() != Some("deny"))
        }
        (Some(ep), Some(name), _) => cfg.endpoint_route(ep, name, connection)?,
        (Some(ep), None, _) => cfg.endpoint_route(ep, &cfg.selected_route(connection, None)?.model, connection)?,
        (None, _, Some((store, id))) if connection.is_none() => {
            let session = store.get_session(id).map_err(|e| e.to_string())?;
            let current = crate::conversation_model::stored_route(store, cfg, session.as_ref());
            match model {
                None => current?,
                Some(name) if session.as_ref().is_some_and(|s| s.model_id.as_deref() == Some(name)
                    || current.as_ref().is_ok_and(|r| r.model == name)) => current?,
                Some(name) => crate::config::explicit_route(store, cfg, name)?,
            }
        }
        (None, _, _) => cfg.selected_route(connection, model)?,
    };
    if let Some((store, _)) = conversation {
        if let Some(id) = connection.filter(|id| cfg.connection(id).is_none()) {
            if crate::config::removed_connection(store, id)? { return Err("model_not_configured".into()); }
        }
        crate::config::check_model_binding(store, &route.connection_id, &route.endpoint, &route.model)?;
    }
    if let Some(key) = overrides.and_then(|o| o.api_key.as_ref()) { route.api_key.clone_from(key); }
    if let Some(protocol) = overrides.and_then(|o| o.protocol.as_deref()).and_then(ModelProtocol::parse) { route.protocol = protocol; }
    if let Some(effort) = overrides.and_then(|o| o.reasoning_effort.as_deref()).or(opts.reasoning_effort.as_deref()).filter(|v| !v.trim().is_empty()) {
        route.reasoning_effort = Some(effort.to_owned());
    }
    if nola_llm::normalized_wire_reasoning_effort(route.reasoning_effort.as_deref()).is_some() { route.capabilities.reasoning = true; }
    Ok(route)
}

pub(crate) fn build_committed_context_usage_event(
    store: &Store, conv_id: &str, run_id: &str, rev: i64, turn_usage: &nola_types::TokenUsage,
) -> Value {
    let mut event = crate::daemon::context::build_context_usage_json(store, conv_id, rev);
    let used_tokens = event["used_tokens"].as_u64().unwrap_or(0);
    let cached_input = event["cache_read_tokens"].as_u64().unwrap_or(turn_usage.cache_read_tokens);
    let cache_write = event["cache_write_tokens"].as_u64().unwrap_or(turn_usage.cache_write_tokens);
    let usage_reported = event["usage_reported"].as_bool().unwrap_or(turn_usage.usage_reported);
    if let Some(obj) = event.as_object_mut() {
        for (k, v) in [
            ("type", json!("context_usage")), ("detail", json!("context_usage_committed")),
            ("session_id", json!(conv_id)), ("canonical_run_id", json!(run_id)),
            ("context_used_tokens", json!(used_tokens)), ("cached_input_tokens", json!(cached_input)),
            ("cached_input_tokens_reported", json!(usage_reported)),
            ("cache_write_input_tokens", json!(cache_write)),
            ("cache_write_input_tokens_reported", json!(usage_reported)),
        ] {
            obj.insert(k.into(), v);
        }
    }
    event
}

#[cfg(target_os = "macos")]
struct MacHostComputerProxyTool {
    spec: nola_types::ToolSpec,
    hub: Arc<nola_engine::InteractionHub>,
    session_id: String,
    stdout_lock: Arc<Mutex<()>>,
    stdin_closed: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
}

#[cfg(target_os = "macos")]
impl nola_tools::ToolHandler for MacHostComputerProxyTool {
    fn spec(&self) -> nola_types::ToolSpec { self.spec.clone() }

    fn execute(&self, ctx: &nola_tools::ToolContext, args: Value) -> nola_types::ToolExecutionResult {
        let is_cancelled = || self.stdin_closed.load(Ordering::SeqCst)
            || self.cancel.load(Ordering::SeqCst)
            || ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::SeqCst));
        if is_cancelled() {
            return nola_types::ToolExecutionResult::err_structured("cancelled", "computer action cancelled", None);
        }
        // Share routing with CLI, Web and daemon. The signed Nola app remains
        // the fallback for native operations, with its own TCC permissions.
        if let Some(result) = nola_tools::computer::try_codex(ctx, &args, is_cancelled) {
            return result;
        }
        let req_id = format!("mac_comp_{}", nola_types::new_id());
        let user_supplied_path = args.str_any(&["path"]).is_some_and(|s| !s.trim().is_empty());
        let max_width = args.u64_any(&["max_width"]).map(|v| v as u32).unwrap_or(1280);
        let rx = self.hub.register_device_tool(
            req_id.clone(), self.session_id.clone(), "computer".into(), "computer_use".into(),
            args.clone(), Some("nola-mac-app".into()), Some(nola_types::now_ms() + 60_000),
        );
        {
            let _g = self.stdout_lock.lock().unwrap();
            emit_compact_json_line(&json!({
                "type": "device_tool_request", "request_id": req_id,
                "session_id": self.session_id, "tool_name": "computer", "arguments": args,
            }));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let reply = loop {
            if is_cancelled() {
                let _ = self.hub.resolve_device_tool(Some(&self.session_id), &req_id, json!({"is_error": true, "display": "cancelled"}));
                return nola_types::ToolExecutionResult::err_structured("cancelled", "computer action cancelled", None);
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                let _ = self.hub.resolve_device_tool(Some(&self.session_id), &req_id, json!({"is_error": true, "display": "timeout"}));
                return nola_types::ToolExecutionResult::err_structured("computer_timeout", "macOS native computer bridge timed out waiting for Nola.app response", None);
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(120))) {
                Ok(v) => break v,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return nola_types::ToolExecutionResult::err_structured("computer_disconnected", "macOS native computer bridge disconnected", None);
                }
            }
        };
        let display = reply.str_any(&["display"]).unwrap_or("Computer action completed").to_string();
        let mut output = reply.get("output").cloned().unwrap_or_else(|| json!({}));
        let media = nola_tools::computer::attach_screenshot_media_from_output(&mut output, max_width, !user_supplied_path);
        if reply.bool_any(&["is_error"]).unwrap_or(false) {
            let msg = output.str_non_empty(&["error"]).unwrap_or(&display).to_string();
            return nola_types::ToolExecutionResult::err_structured("computer_error", msg, None);
        }
        let mut res = nola_types::ToolExecutionResult::ok_structured(output, display);
        res.media = media;
        res
    }
}

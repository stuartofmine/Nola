// SPDX-License-Identifier: Apache-2.0
//! Headless & host-bridge agent turn execution, streaming, and route override helpers.

use crate::json_args::JsonValueExt;
use super::*;

#[derive(Default)]
pub(super) struct HostRunOverrides {
    pub(super) session_id: Option<String>,
    pub(super) submission_id: Option<String>,
    pub(super) queued_user_command_id: Option<String>,
    pub(super) user_message_id: Option<String>,
    pub(super) assistant_message_id: Option<String>,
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
    pub(super) reasoning_effort: Option<String>,
    pub(super) temperature: Option<f64>,
    pub(super) top_p: Option<f64>,
    pub(super) top_k: Option<u32>,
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
}

fn normalize_reasoning_effort(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("automatic") {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub(super) fn extract_reasoning_effort_from_req(req: &Value) -> Option<String> {
    if let Some(s) = req.str_non_empty(&["reasoning_effort", "reasoningEffort", "reasoning_tier", "reasoningTier"])
    {
        return normalize_reasoning_effort(s);
    }
    if let Some(r) = req.get("reasoning") {
        if let Some(s) = r.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return normalize_reasoning_effort(s);
        }
        if let Some(s) = r.str_non_empty(&["effort", "value", "level"])
        {
            return normalize_reasoning_effort(s);
        }
    }
    if let Some(sel) = req
        .get("reasoning_selection")
        .or_else(|| req.get("reasoningSelection"))
    {
        if let Some(s) = sel.str_non_empty(&["effort", "value"])
        {
            return normalize_reasoning_effort(s);
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HostPermissionDecision {
    pub(super) allow: bool,
    pub(super) allow_in_session: bool,
    pub(super) allow_always: bool,
}

pub(super) fn parse_permission_scope_is_always(msg: &Value) -> bool {
    let scope_is_always = msg
        .get("scope")
        .or_else(|| msg.pointer("/resolution/scope"))
        .or_else(|| msg.get("grant_scope"))
        .or_else(|| msg.get("grantScope"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "always" | "allow_always"));
    if scope_is_always {
        return true;
    }
    msg.get("decision")
        .or_else(|| msg.pointer("/resolution/decision"))
        .and_then(|v| v.as_str())
        .is_some_and(|d| matches!(d.trim().to_ascii_lowercase().as_str(), "allow_always" | "always"))
}

pub(super) fn parse_permission_scope_is_session(msg: &Value) -> bool {
    let scope_is_session = msg
        .get("scope")
        .or_else(|| msg.pointer("/resolution/scope"))
        .or_else(|| msg.get("grant_scope"))
        .or_else(|| msg.get("grantScope"))
        .and_then(|v| v.as_str())
        .map(|s| {
            matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "session"
                    | "conversation"
                    | "always"
                    | "allow_session"
                    | "allow_conversation"
                    | "allow_always"
            )
        })
        .unwrap_or(false);
    if scope_is_session {
        return true;
    }
    let decision_is_session = msg
        .get("decision")
        .or_else(|| msg.pointer("/resolution/decision"))
        .and_then(|v| v.as_str())
        .map(|d| {
            matches!(
                d.trim().to_ascii_lowercase().as_str(),
                "allow_session" | "allow_conversation" | "allow_always" | "always"
            )
        })
        .unwrap_or(false);
    if decision_is_session {
        return true;
    }
    msg.get("remember")
        .or_else(|| msg.pointer("/resolution/remember"))
        .or_else(|| msg.get("allow_in_session"))
        .or_else(|| msg.get("allowInSession"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

pub(super) fn parse_permission_decision(msg: &Value) -> Option<HostPermissionDecision> {
    let allow = parse_permission_allow(msg)?;
    let allow_always = allow && parse_permission_scope_is_always(msg);
    let allow_in_session = allow && (allow_always || parse_permission_scope_is_session(msg));
    Some(HostPermissionDecision {
        allow,
        allow_in_session,
        allow_always,
    })
}

pub(super) fn parse_permission_allow(msg: &Value) -> Option<bool> {
    if let Some(b) = msg.bool_any(&["allow", "approved"])
    {
        return Some(b);
    }
    if let Some(d) = msg.str_any(&["decision"]) {
        return Some(matches!(
            d.trim().to_ascii_lowercase().as_str(),
            "allow"
                | "approve"
                | "approved"
                | "allow_once"
                | "allow_session"
                | "allow_conversation"
                | "allow_always"
                | "always"
                | "yes"
        ));
    }
    if let Some(res) = msg.get("resolution") {
        if let Some(b) = res.bool_any(&["allow", "approved"])
        {
            return Some(b);
        }
        if let Some(d) = res.str_any(&["decision"]) {
            return Some(matches!(
                d.trim().to_ascii_lowercase().as_str(),
                "allow"
                    | "approve"
                    | "approved"
                    | "allow_once"
                    | "allow_session"
                    | "allow_conversation"
                    | "allow_always"
                    | "always"
                    | "yes"
            ));
        }
        if res.str_any(&["type"]) == Some("intervention") {
            return Some(false);
        }
    }
    None
}

pub(super) fn parse_user_input_answer(msg: &Value, req_id: Option<&str>) -> Option<Option<String>> {
    let cancelled = msg.bool_any(&["cancelled", "canceled"])
        .unwrap_or(false);
    if cancelled {
        return Some(None);
    }
    if let Some(s) = msg.str_any(&["answer", "response", "text", "value"])
    {
        return Some(Some(s.to_string()));
    }
    if let Some(answers) = msg.get("answers") {
        if let Some(s) = answers.as_str() {
            return Some(Some(s.to_string()));
        }
        if let Some(map) = answers.as_object() {
            let found = req_id
                .and_then(|id| map.get(id))
                .or_else(|| map.values().next());
            if let Some(v) = found {
                if let Some(s) = v.as_str() {
                    return Some(Some(s.to_string()));
                }
                if let Some(s) = v.str_any(&["text", "answer", "value"])
                {
                    return Some(Some(s.to_string()));
                }
            }
        }
        if let Some(arr) = answers.as_array() {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|item| {
                    item.as_str()
                        .or_else(|| item.str_any(&["text"]))
                        .or_else(|| item.str_any(&["answer"]))
                        .or_else(|| item.str_any(&["value"]))
                        .map(ToString::to_string)
                })
                .collect();
            if !parts.is_empty() {
                return Some(Some(parts.join("\n")));
            }
        }
    }
    None
}

pub(super) fn handle_run_subcommand(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    db_path: &Path,
    workspace: &Path,
    home: &Option<PathBuf>,
    opts: &CliOptions,
    rest: &[String],
) -> Result<u8, String> {
    if opts.host_request_stdin {
        let mut raw = String::new();
        io::stdin()
            .lock()
            .read_line(&mut raw)
            .map_err(|e| format!("failed to read host request from stdin: {e}"))?;
        let req: Value = serde_json::from_str(raw.trim())
            .map_err(|e| format!("invalid host request JSON on stdin: {e}"))?;

        if req.str_any(&["operation", "type"])
            .is_some_and(|op| op.eq_ignore_ascii_case("cancel"))
        {
            let sid = req.str_any(&["conversation_id", "session_id", "conversationId"])
                .filter(|s| !s.trim().is_empty())
                .or(opts.session_id.as_deref())
                .unwrap_or("");
            if sid.is_empty() {
                return Err("cancel requires a session_id".into());
            }
            let key = match req.str_any(&["expected_run_id"]) {
                Some(run) => format!("cancel_requested_run:{sid}:{run}"),
                None => format!("cancel_requested:{sid}"),
            };
            store
                .set_kv(
                    &key,
                    &json!({"cancel_requested": true, "requested_at_ms": now_ms()}),
                )
                .map_err(|e| e.to_string())?;
            println!(
                "{}",
                json!({"ok": true, "cancel_requested": true, "cancelled": false, "session_id": sid})
            );
            let _ = io::stdout().flush();
            return Ok(0);
        }

        if req.str_any(&["operation", "type"])
            .is_some_and(|op| op.eq_ignore_ascii_case("goal_control"))
        {
            let receipt = handle_host_goal_control_request(store, suite, &req)?;
            println!("{receipt}");
            let _ = io::stdout().flush();
            return Ok(0);
        }

        let prompt = req.str_any(&["prompt", "message", "user_message", "input", "text"])
            .map(ToString::to_string)
            .or_else(|| opts.prompt.clone())
            .or_else(|| (!rest.is_empty()).then(|| rest.join(" ")))
            .ok_or("host request missing 'prompt' or 'message'")?;
        let session_id = req.str_any(&["conversation_id", "session_id", "conversationId"])
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string)
            .or_else(|| opts.session_id.clone());
        let resume = req.bool_any(&["resume"]).or_else(|| {
            session_id
                .as_deref()
                .and_then(|id| store.get_session(id).ok().flatten())
                .map(|_| true)
        });
        let model_id = req.str_any(&["model_id", "model", "modelId"])
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        let endpoint = req.str_any(&["endpoint", "base_url", "baseURL"])
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        let api_key = req.str_any(&["api_key", "apiKey", "credential"])
            .map(ToString::to_string);
        let protocol = req.str_any(&["model_protocol", "modelProtocol", "protocol", "wire_protocol", "wireProtocol"])
            .map(ToString::to_string);
        let permission_profile = req.str_any(&["permission_profile", "permissionProfile"])
            .and_then(|s| PermissionProfile::parse_strict(s).ok());
        let reasoning_effort = extract_reasoning_effort_from_req(&req);
        let temperature = req.get("temperature").and_then(|v| v.as_f64());
        let top_p = req
            .get("top_p")
            .or_else(|| req.get("topP"))
            .and_then(|v| v.as_f64());
        let top_k = req.u64_any(&["top_k", "topK"])
            .filter(|&n| n >= 1)
            .and_then(|n| u32::try_from(n).ok());
        let max_output_tokens = req.u64_any(&["max_output_tokens", "maxOutputTokens"])
            .map(|n| n as usize);
        let max_iterations = req.u64_any(&["max_iterations", "maxIterations"])
            .map(|n| n as usize);
        let context_window_tokens = req.u64_any(&["context_window_tokens", "contextWindowTokens", "context_window"])
            .map(|n| n as usize);

        let submission_id = req.str_any(&["submission_id", "run_id"])
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        let user_message_id = req.str_any(&["user_message_id"])
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        let assistant_message_id = req.str_any(&["assistant_message_id"])
            .filter(|s| !s.trim().is_empty())
            .map(ToString::to_string);
        let connection_id = req.str_non_empty(&["connection_id", "connectionId"])
            .map(ToString::to_string)
            .or_else(|| {
                req.str_any(&["model_profile_id"])
                    .and_then(|pid| pid.strip_prefix("conn:"))
                    .and_then(|rest| rest.split(':').next())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            });
        let execution_backend = req
            .str_non_empty(&["execution_backend", "executionBackend", "backend_id", "backendId"])
            .map(ToString::to_string);
        let execution_model = req
            .str_non_empty(&["execution_model", "executionModel"])
            .map(ToString::to_string);
        let external_session_id = req
            .str_non_empty(&["external_session_id", "externalSessionId"])
            .map(ToString::to_string);
        let selected_experts = req.arr_any(&["selected_experts", "selectedExperts"])
            .cloned()
            .unwrap_or_default();
        let expert_mentions = req.arr_any(&["expert_mentions", "expertMentions"])
            .cloned()
            .unwrap_or_default();
        let context_components = req.arr_any(&["context_components", "contextComponents"])
            .cloned()
            .unwrap_or_default();
        let attachments = req.arr_any(&["attachments"])
            .cloned()
            .unwrap_or_default();
        let mc = req
            .get("model_capabilities")
            .or_else(|| req.get("modelCapabilities"));
        let image_input = mc
            .and_then(|c| {
                c.bool_any(&["vision_input", "image_input", "imageInput"])
            })
            .or_else(|| req.bool_any(&["vision_input"]));
        let reasoning_supported = mc.and_then(|c| c.bool_any(&["reasoning"]));
        let tool_calls_supported = mc.and_then(|c| {
            c.bool_any(&["native_tool_calls", "tool_calls", "toolCalls"])
        });
        let sampling_parameters = mc.and_then(|c| {
            c.bool_any(&["sampling_parameters", "samplingParameters"])
        });
        let stream_reasoning = mc.and_then(|c| {
            c.bool_any(&["stream_reasoning", "streamReasoning"])
        });
        let overrides = HostRunOverrides {
            session_id,
            submission_id,
            queued_user_command_id: req["queued_user_command_id"].as_str().map(str::to_owned),
            user_message_id,
            assistant_message_id,
            resume,
            connection_id,
            model_id,
            endpoint,
            api_key,
            protocol,
            execution_backend,
            execution_model,
            external_session_id,
            permission_profile,
            reasoning_effort,
            temperature,
            top_p,
            top_k,
            max_output_tokens,
            max_iterations,
            context_window_tokens,
            image_input,
            reasoning_supported,
            tool_calls_supported,
            sampling_parameters,
            stream_reasoning,
            selected_experts,
            expert_mentions,
            context_components,
            attachments,
        };
        return execute_agent_turn(
            store,
            suite,
            db_path,
            workspace,
            home,
            opts,
            &prompt,
            Some(overrides),
        );
    }

    let prompt = if let Some(p) = &opts.prompt {
        p.clone()
    } else if !rest.is_empty() {
        rest.join(" ")
    } else if !io::stdin().is_terminal() {
        let mut buf = String::new();
        io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read stdin: {e}"))?;
        if buf.trim().is_empty() {
            return Err("no prompt provided for `nola run`".into());
        }
        buf
    } else {
        return Err("no prompt provided for `nola run`".into());
    };

    execute_agent_turn(store, suite, db_path, workspace, home, opts, &prompt, None)
}

pub(super) fn resolve_effective_network_allowed(
    opts: &CliOptions,
    cfg: &AppliedConfig,
    sec_policy: &crate::security_policy::SecurityPolicySnapshot,
) -> bool {
    resolve_network_allowed(opts, cfg)
        && sec_policy.tool_policy.domain_policies.network
            != crate::security_policy::ToolDomainDecision::Deny
}

#[allow(clippy::too_many_arguments)]
pub(super) fn execute_agent_turn(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    db_path: &Path,
    workspace: &Path,
    home: &Option<PathBuf>,
    opts: &CliOptions,
    prompt: &str,
    overrides: Option<HostRunOverrides>,
) -> Result<u8, String> {
    let explicit_config_path = opts.config_file.clone().or_else(|| {
        std::env::var("NOLA_CONFIG")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    });
    let cfg = if let Some(ref cfg_path) = explicit_config_path {
        crate::config::load_config_from_file(cfg_path, store)?
    } else {
        load_active_config(store)
    };
    let is_eval = std::env::var("NOLA_BENCHMARK_TOKEN").is_ok();
    let initial_turn_policy = crate::turn_context::resolve_turn_policy(
        store,
        &cfg,
        None,
        is_eval.then_some(false),
        None,
    );
    let is_external_backend_override = crate::execution_backends::is_external_backend(
        overrides.as_ref().and_then(|o| o.execution_backend.as_deref()),
    );
    if is_external_backend_override {
        crate::turn_context::ensure_external_agent_allowed(&initial_turn_policy)?;
    }
    let mut route = if is_external_backend_override {
        let backend_id = overrides
            .as_ref()
            .and_then(|o| o.execution_backend.clone())
            .unwrap_or_else(|| "external".to_string());
        let ext_model = overrides
            .as_ref()
            .and_then(|o| o.execution_model.clone())
            .unwrap_or_default();
        nola_types::ModelRouteConfig {
            connection_id: backend_id,
            endpoint: String::new(),
            protocol: nola_types::ModelProtocol::OpenAiChat,
            model: ext_model,
            api_key: String::new(),
            context_window: 128_000,
            compact_threshold_tokens: None,
            max_output_tokens: None,
            temperature: None,
            top_p: None,
            top_k: None,
            capabilities: nola_types::ModelCapabilities::default(),
            reasoning_effort: overrides
                .as_ref()
                .and_then(|o| o.reasoning_effort.clone())
                .or_else(|| opts.reasoning_effort.clone()),
            prompt_cache_key: None,
        }
    } else {
        resolve_route_with_overrides(&cfg, opts, overrides.as_ref())?
    };

    if let Some(ref ov) = overrides {
        if let Some(temp) = ov.temperature {
            route.temperature = Some(temp);
        }
        if let Some(tp) = ov.top_p {
            route.top_p = Some(tp);
        }
        if let Some(tk) = ov.top_k {
            route.top_k = Some(tk);
        }
        if let Some(max_out) = ov.max_output_tokens {
            route.max_output_tokens = Some(max_out);
        }
        if let Some(cw) = ov.context_window_tokens {
            route.context_window = cw;
        }
        if let Some(img) = ov.image_input {
            route.capabilities.image_input = img;
        }
        if let Some(rs) = ov.reasoning_supported {
            route.capabilities.reasoning = rs;
        }
        if let Some(tc) = ov.tool_calls_supported {
            route.capabilities.tool_calls = tc;
        }
        if let Some(sp) = ov.sampling_parameters {
            route.capabilities.sampling_parameters = sp;
            if !sp {
                route.temperature = None;
                route.top_p = None;
                route.top_k = None;
            }
        }
        if let Some(sr) = ov.stream_reasoning {
            route.capabilities.stream_reasoning = sr;
        }
    }
    // Enrich missing capabilities (e.g. image_input / reasoning) from discovered model_connection catalog
    if !route.capabilities.image_input {
        if let Ok(conns) = store.list_module_records::<Value>("model_connection") {
            let ep_norm = route.endpoint.trim_end_matches('/');
            'conn_scan: for c in &conns {
                let c_ep = c.str_or(&["base_url", "endpoint"], "")
                    .trim_end_matches('/');
                if !ep_norm.is_empty() && c_ep != ep_norm {
                    continue;
                }
                if let Some(models) = c.pointer("/catalog/models").and_then(|v| v.as_array()) {
                    for m in models {
                        let mid = m.str_or(&["model_id", "id"], "");
                        if mid == route.model {
                            let explicit_img = overrides.as_ref().and_then(|o| o.image_input);
                            if explicit_img.is_none() {
                                let cat_img = m
                                    .pointer("/execution_capabilities/imageInput")
                                    .or_else(|| m.pointer("/execution_capabilities/image_input"))
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false)
                                    || m.arr_any(&["modalities"]).is_some_and(
                                        |arr| arr.iter().any(|x| x.as_str() == Some("image")),
                                    );
                                if cat_img {
                                    route.capabilities.image_input = true;
                                }
                            }
                            break 'conn_scan;
                        }
                    }
                }
            }
        }
    }
    // If neither explicit override, config declaration, nor discovered catalog declared
    // `image_input`, align with `web_api::infer_model_capabilities` (which is what the
    // settings API advertises to Web/iOS clients; unknown models still default to `false`).
    if !route.capabilities.image_input
        && overrides.as_ref().and_then(|o| o.image_input).is_none()
        && !cfg.llm.connections.iter().any(|c| {
            c.models
                .iter()
                .any(|m| m.id == route.model && m.capabilities.is_some())
        })
    {
        let inferred = crate::web_api::infer_model_capabilities(&route.model, None);
        if inferred.image_input {
            route.capabilities.image_input = true;
        }
    }
    if nola_llm::normalized_wire_reasoning_effort(route.reasoning_effort.as_deref()).is_some() {
        route.capabilities.reasoning = true;
    }
    if opts.no_tools {
        route.capabilities.tool_calls = false;
    }
    if route.protocol == nola_types::ModelProtocol::SiwcResponses && route.api_key.trim().is_empty() {
        if let Ok(vault) = nola_store::Vault::open(default_vault_path(db_path)) {
            let acct_key = route
                .connection_id
                .strip_prefix("siwc-")
                .map(|id| format!("siwc_access_token:{id}"));
            let tok = acct_key
                .as_deref()
                .and_then(|k| vault.get_secret(k).ok().flatten())
                .or_else(|| vault.get_secret("siwc_access_token").ok().flatten());
            if let Some(t) = tok.filter(|s| !s.trim().is_empty()) {
                route.api_key = t;
            }
        }
    }

    let mut session_id = overrides
        .as_ref()
        .and_then(|o| o.session_id.clone())
        .or_else(|| opts.session_id.clone());
    let mut resume = overrides
        .as_ref()
        .and_then(|o| o.resume)
        .unwrap_or(opts.resume || opts.continue_last || opts.session_id.is_some());
    if session_id.is_none() && opts.continue_last {
        let git_root = crate::tui::detect_git_root_for_resume(workspace);
        if let Some(last) =
            crate::tui::pick_best_resume_session(store, workspace, git_root.as_deref())
        {
            session_id = Some(last.id);
            resume = true;
        } else {
            resume = false;
        }
    }
    let effective_session_id = session_id.unwrap_or_else(new_id);
    let queued_text = overrides.as_ref().and_then(|o| o.queued_user_command_id.as_deref())
        .map(|id| nola_modules::a2ui::queued_ui_action_text(store, &format!("agent_cmd_queue:{effective_session_id}"), id))
        .transpose()?;
    let prompt = queued_text.as_deref().unwrap_or(prompt);


    let explicit_profile = overrides
        .as_ref()
        .and_then(|o| o.permission_profile)
        .or_else(|| resolve_explicit_cli_profile(opts));
    let network_allowed = if opts.network_policy.is_some() {
        resolve_effective_network_allowed(opts, &cfg, &initial_turn_policy.security_policy)
    } else {
        initial_turn_policy.network_allowed
    };

    let (turn_policy, profile, workspace_trusted, mut policy) =
        if let Some(explicit) = explicit_profile {
            let _ = crate::runtime_state::override_permission_profile_for_turn(
                store,
                &effective_session_id,
                explicit,
            )
            .map_err(|error| error.to_string())?;
            let turn_policy = crate::turn_context::resolve_turn_policy(
                store,
                &cfg,
                Some(&effective_session_id),
                is_eval.then_some(false),
                Some(explicit),
            );
            let profile = turn_policy.effective_permission_profile;
            let workspace_trusted = profile == PermissionProfile::AllowAll;
            let policy = EffectivePolicy::load(
                workspace,
                home.as_deref(),
                workspace_trusted,
                Some(profile),
                network_allowed,
            );
            (turn_policy, profile, workspace_trusted, policy)
        } else {
            // Load user settings (~/.nola/settings.json) with cli_profile=None so user settings
            // permission_profile is NOT overwritten back to Cautious!
            let mut loaded = EffectivePolicy::load(
                workspace,
                home.as_deref(),
                false,
                None,
                network_allowed,
            );
            let initial = if loaded.profile != PermissionProfile::default() {
                loaded.profile
            } else {
                initial_turn_policy.effective_permission_profile
            };
            let _ = crate::runtime_state::permission_profile_for_turn(
                store,
                &effective_session_id,
                initial,
            )
            .map_err(|error| error.to_string())?;
            let turn_policy = crate::turn_context::resolve_turn_policy(
                store,
                &cfg,
                Some(&effective_session_id),
                is_eval.then_some(false),
                None,
            );
            let profile = turn_policy.effective_permission_profile;
            let workspace_trusted = profile == PermissionProfile::AllowAll;
            if workspace_trusted || profile != loaded.profile {
                loaded = EffectivePolicy::load(
                    workspace,
                    home.as_deref(),
                    workspace_trusted,
                    Some(profile),
                    network_allowed,
                );
            }
            (turn_policy, profile, workspace_trusted, loaded)
        };
    crate::web_api::apply_store_user_permission_rules(store, &mut policy);
    crate::turn_context::apply_local_dev_tools_policy(
        &mut policy,
        turn_policy.enable_local_dev_tools,
    );

    let fallbacks = resolve_fallback_routes(&cfg);
    let show_cli_retry_notice =
        !opts.json_mode && !opts.host_request_stdin && io::stderr().is_terminal();
    let mut http_caller = crate::config::http_model_caller(300)
        .map_err(|e| e.user_friendly_message())?
        .with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route)
        .with_fallbacks(fallbacks);
    if show_cli_retry_notice {
        http_caller = http_caller.with_retry_notice(|notice| {
            eprintln!("\x1b[2m↻ {}\x1b[0m", notice.display_message());
        });
    }
    let caller: Arc<dyn ModelCaller> = Arc::new(http_caller);
    if overrides.as_ref().is_some_and(|ov| {
        ov.context_components.iter().any(|c| {
            c.str_any(&["kind"])
                .is_some_and(|k| k.eq_ignore_ascii_case("plan_mode"))
                || c.str_any(&["id"])
                    .is_some_and(|id| id.contains("plan-mode") || id.contains("plan_mode"))
        })
    }) {
        policy = policy.with_plan_mode(true);
    }

    let active_toolsets = crate::runtime_state::load_conversation_control_state(
        store,
        &effective_session_id,
    ).active_toolset_ids;
    let mut registry = if opts.no_tools {
        ToolRegistry::default()
    } else {
        let mut r = ToolRegistry::with_builtin_tools();
        suite.register_tools(&mut r);
        crate::orchestrator::tools::register_orchestration_tools(&mut r, store.clone());
        r
    };

    let cancel = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&cancel));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&cancel));
    let hooks = HookRunner::load(workspace, home.as_deref(), workspace_trusted);

    if opts.debug {
        let fallback_count = resolve_fallback_routes(&cfg).len();
        eprintln!(
            "[nola:debug] connection={} model={} protocol={} endpoint={} reasoning_effort={:?} profile={:?} tools={} fallbacks={} session={:?} resume={}",
            route.connection_id,
            route.model,
            route.protocol.as_str(),
            route.endpoint,
            route.reasoning_effort,
            profile,
            !opts.no_tools,
            fallback_count,
            effective_session_id,
            resume
        );
    }

    let supports_a2ui = opts.host_request_stdin;
    if !opts.no_tools {
        if supports_a2ui {
            let authority_id = crate::web_api::ensure_source_store_epoch(store);
            let turn_run_id = overrides
                .as_ref()
                .and_then(|o| o.submission_id.as_deref());
            let turn_msg_id = overrides
                .as_ref()
                .and_then(|o| o.assistant_message_id.as_deref());
            register_a2ui_tools(
                suite,
                &mut registry,
                &authority_id,
                &effective_session_id,
                turn_run_id,
                turn_msg_id,
            );
        } else {
            // Headless CLI / plain `--json` runs have no interactive A2UI renderer;
            // match TUI by stripping `render_ui_surface` / `delete_ui_surface` schemas.
            registry.unregister("render_ui_surface");
            registry.unregister("delete_ui_surface");
        }
    }

    let json_mode = opts.json_mode || opts.host_request_stdin;
    let interactive_tty =
        !cfg!(test) && io::stdin().is_terminal() && !opts.host_request_stdin && !json_mode;

    let planning = Arc::new(PlanningState::default());
    let stdout_lock = Arc::new(Mutex::new(()));

    let approval_cb: Option<ApprovalCallback> = if opts.host_request_stdin {
        let host_runtime = crate::shared_conversation_runtime();
        let host_interactions = host_runtime.interactions();
        let stdin_closed = Arc::new(AtomicBool::new(false));

        // Spawn background stdin reader routing incoming host decision JSON lines
        // directly into the single authoritative `InteractionHub`.
        let rt_reader = Arc::clone(&host_runtime);
        let hub_reader = Arc::clone(&host_interactions);
        let sid_reader = effective_session_id.clone();
        let closed_reader = Arc::clone(&stdin_closed);
        let cancel_reader = Arc::clone(&cancel);
        let store_reader = store.clone();
        let suite_reader = Arc::clone(suite);
        let stdout_lock_reader = Arc::clone(&stdout_lock);
        std::thread::spawn(move || {
            let resolve_host_approval =
                |hub: &nola_engine::InteractionHub,
                 conv_id: &str,
                 req_id: Option<&str>,
                 decision: HostPermissionDecision| {
                    let target_id = req_id.map(ToString::to_string).or_else(|| {
                        let approvals: Vec<_> = hub
                            .pending_for_conversation(conv_id)
                            .into_iter()
                            .filter(|v| matches!(v, nola_engine::PendingInteractionView::Approval { .. }))
                            .collect();
                        if approvals.len() == 1 {
                            Some(approvals[0].request_id().to_string())
                        } else {
                            None
                        }
                    });
                    if let Some(id) = target_id {
                        let scope = if decision.allow_always {
                            "always"
                        } else if decision.allow_in_session {
                            "session"
                        } else {
                            "once"
                        };
                        let resolution = nola_engine::ApprovalResolution::from_allow_and_scope(
                            decision.allow,
                            scope,
                        );
                        let pending_info =
                            if resolution == nola_engine::ApprovalResolution::AllowAlways {
                                hub.peek_approval_with_reason(conv_id, &id)
                            } else {
                                None
                            };
                        let resolved = hub.resolve_approval(conv_id, &id, resolution);
                        if resolved {
                            if let Some((tool_name, tool_args, reason, true)) = pending_info {
                                let ws = store_reader
                                    .get_session(conv_id)
                                    .ok()
                                    .flatten()
                                    .map(|s| std::path::PathBuf::from(&s.workspace_root))
                                    .filter(|p| p.is_dir())
                                    .unwrap_or_else(|| suite_reader.workspace_root.clone());
                                let active_profile =
                                    crate::web_api::effective_conversation_permission_profile(
                                        &store_reader,
                                        conv_id,
                                    );
                                crate::web_api::persist_always_allow_rule_with_context(
                                    &store_reader,
                                    &ws,
                                    &tool_name,
                                    &tool_args,
                                    &reason,
                                    active_profile,
                                );
                            }
                        } else if matches!(
                            resolution,
                            nola_engine::ApprovalResolution::AllowSession
                                | nola_engine::ApprovalResolution::AllowAlways
                        ) {
                            let _ = hub.resolve_approval(
                                conv_id,
                                &id,
                                nola_engine::ApprovalResolution::AllowOnce,
                            );
                        }
                    }
                };
            let resolve_host_question =
                |hub: &nola_engine::InteractionHub,
                 conv_id: &str,
                 req_id: Option<&str>,
                 answer: Option<String>| {
                    let target_id = req_id.map(ToString::to_string).or_else(|| {
                        let questions: Vec<_> = hub
                            .pending_for_conversation(conv_id)
                            .into_iter()
                            .filter(|v| matches!(v, nola_engine::PendingInteractionView::UserQuestion { .. }))
                            .collect();
                        if questions.len() == 1 {
                            Some(questions[0].request_id().to_string())
                        } else {
                            None
                        }
                    });
                    if let Some(id) = target_id {
                        let _ = hub.resolve_question(Some(conv_id), &id, answer);
                    }
                };

            let stdin = io::stdin();
            for line_res in stdin.lock().lines() {
                let Ok(line) = line_res else {
                    break;
                };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(msg) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                let msg_type = msg.str_or(&["type", "kind", "operation"], "")
                    .trim()
                    .to_ascii_lowercase();
                let req_id = msg.str_non_empty(&["request_id", "requestId", "id"])
                    .map(ToString::to_string);
                match msg_type.as_str() {
                    "permission_response"
                    | "approval_response"
                    | "permission_decision"
                    | "authorization" => {
                        let decision =
                            parse_permission_decision(&msg).unwrap_or(HostPermissionDecision {
                                allow: false,
                                allow_in_session: false,
                                allow_always: false,
                            });
                        resolve_host_approval(
                            &hub_reader,
                            &sid_reader,
                            req_id.as_deref(),
                            decision,
                        );
                    }
                    "user_input_response" | "user_question_response" | "user_answer" => {
                        let answer = parse_user_input_answer(&msg, req_id.as_deref()).flatten();
                        resolve_host_question(&hub_reader, &sid_reader, req_id.as_deref(), answer);
                    }
                    "device_tool_result" => {
                        if let Some(id) = req_id.as_deref() {
                            let _ = hub_reader.resolve_device_tool(Some(&sid_reader), id, msg.clone());
                        }
                    }
                    "cancel" => {
                        cancel_reader.store(true, Ordering::SeqCst);
                        let _ = rt_reader.request_cancel(&sid_reader);
                    }
                    "goal_control" => {
                        let action = msg
                            .get("action")
                            .or_else(|| msg.pointer("/payload/action"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_ascii_lowercase();
                        if matches!(action.as_str(), "pause" | "cancel") {
                            cancel_reader.store(true, Ordering::SeqCst);
                            let _ = rt_reader.request_cancel(&sid_reader);
                        }
                        let resp = match handle_host_goal_control_request(
                            &store_reader,
                            &suite_reader,
                            &msg,
                        ) {
                            Ok(mut v) => {
                                if let Some(obj) = v.as_object_mut() {
                                    obj.insert("type".into(), json!("goal_control_result"));
                                    if let Some(ref rid) = req_id {
                                        obj.insert("request_id".into(), json!(rid));
                                    }
                                }
                                v
                            }
                            Err(err) => json!({
                                "type": "goal_control_result",
                                "ok": false,
                                "request_id": req_id,
                                "error": err
                            }),
                        };
                        let _g = stdout_lock_reader.lock().unwrap();
                        emit_compact_json_line(&resp);
                    }
                    _ => {
                        // Accept macOS legacy / untyped control frames (e.g. `decision` / `resolution` or `answer`)
                        if let Some(decision) = parse_permission_decision(&msg) {
                            resolve_host_approval(
                                &hub_reader,
                                &sid_reader,
                                req_id.as_deref(),
                                decision,
                            );
                        } else if let Some(answer) =
                            parse_user_input_answer(&msg, req_id.as_deref())
                        {
                            resolve_host_question(
                                &hub_reader,
                                &sid_reader,
                                req_id.as_deref(),
                                answer,
                            );
                        }
                    }
                }
            }
            closed_reader.store(true, Ordering::SeqCst);
            hub_reader.cancel_conversation(&sid_reader, false);
        });

        let hub_ap = Arc::clone(&host_interactions);
        #[cfg(target_os = "macos")]
        if !opts.no_tools {
            if let Some(base_computer) = registry.get("computer") {
                let computer_spec = base_computer.spec();
                registry.register(Arc::new(MacHostComputerProxyTool {
                    spec: computer_spec,
                    hub: Arc::clone(&host_interactions),
                    session_id: effective_session_id.clone(),
                    stdout_lock: Arc::clone(&stdout_lock),
                    stdin_closed: Arc::clone(&stdin_closed),
                    cancel: Arc::clone(&cancel),
                }));
            }
        }
        let store_ap = store.clone();
        let closed_ap = Arc::clone(&stdin_closed);
        let cancel_ap = Arc::clone(&cancel);
        let out_lock_ap = Arc::clone(&stdout_lock);
        let sid_ap = effective_session_id.clone();
        let run_id_ap = overrides.as_ref().and_then(|o| o.submission_id.clone());
        let ws_ap = workspace.to_path_buf();
        let approval: ApprovalCallback = Arc::new(move |spec, args, reason| {
            if closed_ap.load(Ordering::SeqCst) || cancel_ap.load(Ordering::SeqCst) {
                return false;
            }
            let resource = nola_engine::approval_target_key_for_workspace(
                &spec.schema.name,
                args,
                &ws_ap,
            );
            let active_profile =
                crate::web_api::effective_conversation_permission_profile(&store_ap, &sid_ap);
            let approval_meta = nola_engine::classify_approval_metadata_for_profile(
                &spec.schema.name,
                args,
                reason,
                active_profile,
            );
            if approval_meta.allow_session_grant
                && hub_ap.has_session_grant(&sid_ap, &spec.schema.name, &resource)
            {
                return true;
            }
            let req_id = new_id();
            let mut review_args = args.clone();
            nola_llm::PrivacyRedactor::redact_json_value(&mut review_args);
            let rx = hub_ap.register_approval_for_run_with_profile(
                req_id.clone(),
                sid_ap.clone(),
                run_id_ap.clone(),
                spec.schema.name.clone(),
                resource.clone(),
                reason.to_string(),
                args.clone(),
                now_ms() + 300_000,
                active_profile,
            );
            {
                let _g = out_lock_ap.lock().unwrap();
                println!(
                    "{}",
                    json!({
                        "type": "permission_requested",
                        "request_id": req_id,
                        "call_id": req_id,
                        "tool": spec.schema.name,
                        "tool_name": spec.schema.name,
                        "resource": resource,
                        "reason": reason,
                        "risk_level": approval_meta.risk_level,
                        "allow_session_grant": approval_meta.allow_session_grant,
                        "target_preview": approval_meta.target_preview,
                        "suggested_prefix": approval_meta.suggested_prefix,
                        "arguments": review_args,
                        "session_id": sid_ap
                    })
                );
                let _ = io::stdout().flush();
            }
            let deadline = Instant::now() + Duration::from_secs(300);
            let allow = loop {
                if cancel_ap.load(Ordering::SeqCst) || closed_ap.load(Ordering::SeqCst) {
                    break false;
                }
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(allowed) => break allowed,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if Instant::now() >= deadline {
                            break false;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break false,
                }
            };
            let _ = hub_ap.remove_interaction(&sid_ap, &req_id);
            if allow
                && approval_meta.allow_session_grant
                && hub_ap.has_session_grant(&sid_ap, &spec.schema.name, &resource)
            {
                let _ = nola_engine::policy::persist_session_target_approval(
                    &store_ap,
                    &sid_ap,
                    &ws_ap,
                    &spec.schema.name,
                    args,
                );
            }
            allow
        });

        let hub_ui = Arc::clone(&host_interactions);
        let closed_ui = Arc::clone(&stdin_closed);
        let cancel_ui = Arc::clone(&cancel);
        let out_lock_ui = Arc::clone(&stdout_lock);
        let sid_ui = effective_session_id.clone();
        let user_input_cb: UserInputCallback = Arc::new(move |question, options| {
            if closed_ui.load(Ordering::SeqCst) || cancel_ui.load(Ordering::SeqCst) {
                return None;
            }
            let req_id = new_id();
            let rx = hub_ui.register_question(
                req_id.clone(),
                sid_ui.clone(),
                question.to_string(),
                options.to_vec(),
                Some(now_ms() + 300_000),
            );
            {
                let _g = out_lock_ui.lock().unwrap();
                println!(
                    "{}",
                    json!({
                        "type": "user_question",
                        "request_id": req_id,
                        "question": question,
                        "options": options,
                        "session_id": sid_ui
                    })
                );
                let _ = io::stdout().flush();
            }
            let deadline = Instant::now() + Duration::from_secs(300);
            let answer = loop {
                if cancel_ui.load(Ordering::SeqCst) || closed_ui.load(Ordering::SeqCst) {
                    break None;
                }
                match rx.recv_timeout(Duration::from_millis(100)) {
                    Ok(ans) => break ans,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if Instant::now() >= deadline {
                            break None;
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                }
            };
            let _ = hub_ui.remove_interaction(&sid_ui, &req_id);
            answer
        });
        planning.set_user_input_callback(Some(user_input_cb));

        Some(approval)
    } else if interactive_tty {
        planning.set_user_input_callback(Some(Arc::new(|question, options| {
            crate::tui::prompt_question_line_mode(question, options)
        })));
        Some(crate::tui::build_line_mode_approval_callback(
            store.clone(),
            effective_session_id.clone(),
            workspace.to_path_buf(),
            Arc::clone(&cancel),
        ))
    } else {
        None
    };

    let atif_recorder = if let Some(ref atif_path) = opts.atif_trajectory {
        reject_if_symlink(atif_path)?;
        Some(nola_engine::AtifRecorder::new_root(
            atif_path,
            &effective_session_id,
            env!("CARGO_PKG_VERSION"),
            &route.model,
        ))
    } else {
        None
    };

    if !opts.no_tools {
        register_planning_tools(store.clone(), &planning, &mut registry);

        let mut discovered_mcp_tools: Vec<Arc<dyn ToolHandler>> = Vec::new();
        if let Ok(servers) = effective_mcp_servers(&store, workspace) {
            let vault = Vault::open(default_vault_path(db_path)).ok().map(Arc::new);
            let mcp = Arc::new(McpManager::new(vault));
            for srv in servers.into_iter().filter(|s| s.enabled) {
                if let Ok(tools) = mcp.discover_tools(&srv) {
                    for t in tools {
                        discovered_mcp_tools.push(Arc::clone(&t));
                        registry.register(t);
                    }
                }
            }
        }

        let mut subagents_builder = SubagentManager::new(store.clone(), Arc::clone(&caller))
            .with_source_delivery_check(crate::check_source_delivery);
        if let Some(ref rec) = atif_recorder {
            subagents_builder = subagents_builder.with_atif_recorder(Arc::clone(rec));
        }
        let subagents = Arc::new(subagents_builder);
        let _ = subagents.reconcile_orphaned_tasks();
        subagents.configure_parent(route.clone(), policy.clone());
        subagents.configure_runtime(hooks.clone(), Some(Arc::clone(&cancel)));
        subagents.set_approval_callback(approval_cb.clone());
        subagents.set_tool_factory(Some(crate::build_subagent_tool_factory(
            suite,
            discovered_mcp_tools,
            active_toolsets.clone(),
        )));
        register_subagent_tools(&subagents, &mut registry);
    }

    let mut ctx = ToolContext::new(workspace);
    ctx.locale = crate::tui::tool_locale(opts.lang.as_deref());
    ctx.output_store = Arc::new(OutputStore::new(PathBuf::from(format!(
        "{}.outputs",
        db_path.display()
    ))));
    ctx.network_allowed = network_allowed;
    ctx.interactive_user_input = opts.host_request_stdin || interactive_tty;
    ctx.permission_profile = profile;
    ctx.sandbox_mode = SandboxMode::from_env();

    let cloud = caller.discloses_externally(&route);
    nola_modules::custom_tools::apply_active_toolsets(store, &mut registry, &active_toolsets);
    let mut engine = AgentEngine::new(store.clone(), Arc::new(registry), caller)
        .with_source_delivery_check(crate::check_source_delivery);
    if let Some(ref rec) = atif_recorder {
        engine = engine.with_atif_recorder(Arc::clone(rec));
    }

    let json_schema: Option<Value> = match &opts.json_schema {
        Some(raw) => {
            let text = if Path::new(raw).is_file() {
                fs::read_to_string(raw).map_err(|e| e.to_string())?
            } else {
                raw.clone()
            };
            Some(serde_json::from_str(&text).map_err(|e| format!("invalid --json-schema: {e}"))?)
        }
        None => None,
    };

    let mut frozen_blocks = crate::config::frozen_system_blocks_with_options(
        workspace,
        &cfg,
        !opts.no_tools,
        supports_a2ui,
    );
    frozen_blocks.extend(nola_modules::source_access::conversation_source_blocks(store, &effective_session_id, cloud));
    let effective_lang = opts.lang.clone().or_else(|| {
        std::env::var("NOLA_LANG")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    });
    if let Some(ref lang) = effective_lang {
        frozen_blocks.push(nola_types::FrozenSystemBlock {
            id: "host_locale".into(),
            text: format!("Preferred response language/locale: {lang}"),
        });
    }
    // Inject saved ExpertPeer directory and resolve any @expert mentions or selected_experts
    // so Nola immediately recognizes user-created experts without probing SQLite or files.
    append_expert_and_host_context_blocks(store, prompt, overrides.as_ref(), &mut frozen_blocks);
    if !opts.allowed_dirs.is_empty()
        || !opts.skill_dirs.is_empty()
        || opts.no_skills
        || !opts.github_skills.is_empty()
    {
        let mut lines = Vec::new();
        if !opts.allowed_dirs.is_empty() {
            let dirs: Vec<String> = opts
                .allowed_dirs
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            lines.push(format!("Allowed directories: {}", dirs.join(", ")));
        }
        if opts.no_skills {
            lines.push("Skills disabled by --no-skills.".to_string());
        } else {
            if !opts.skill_dirs.is_empty() {
                let dirs: Vec<String> = opts
                    .skill_dirs
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect();
                lines.push(format!("Extra skill directories: {}", dirs.join(", ")));
            }
            if !opts.github_skills.is_empty() {
                lines.push(format!(
                    "Requested GitHub skills: {}",
                    opts.github_skills.join(", ")
                ));
            }
        }
        frozen_blocks.push(nola_types::FrozenSystemBlock {
            id: "host_resource_hints".into(),
            text: lines.join("\n"),
        });
    }

    let max_steps = overrides
        .as_ref()
        .and_then(|o| o.max_iterations)
        .or(opts.max_steps)
        .or(cfg.max_iterations)
        .unwrap_or(0);

    let route_endpoint = route.endpoint.clone();
    let route_model = route.model.clone();
    let turn_execution_backend = overrides
        .as_ref()
        .and_then(|o| o.execution_backend.clone());
    let turn_execution_model = overrides
        .as_ref()
        .and_then(|o| o.execution_model.clone());
    let turn_external_session_id = overrides
        .as_ref()
        .and_then(|o| o.external_session_id.clone());
    let is_external_turn =
        crate::execution_backends::is_external_backend(turn_execution_backend.as_deref());
    let mut external_reported_model: Option<String> = turn_execution_model.clone();
    let run_cfg = AgentRunConfig {
        session_id: Some(effective_session_id.clone()),
        resume,
        route,
        frozen_system_blocks: frozen_blocks,
        host_capabilities: HostCapabilities {
            interactive_user_input: opts.host_request_stdin || interactive_tty,
            network_allowed,
        },
        policy,
        hooks,
        approval: approval_cb,
        max_steps,
        force_tool_set: opts.force_tool_set,
        stream: true,
        json_schema,
        cancel: Arc::clone(&cancel),
        auto_recall_memory: turn_policy.auto_recall_memory,
        inbox: None,
    };

    let out_lock_ev = Arc::clone(&stdout_lock);
    let mut live_session_id = effective_session_id.clone();
    let canonical_mac_host = opts.host_request_stdin
        && overrides
            .as_ref()
            .is_some_and(|o| o.submission_id.is_some() && o.assistant_message_id.is_some());

    if canonical_mac_host {
        let ov = overrides.as_ref().unwrap();
        let conv_id = effective_session_id.clone();
        let run_id = ov.submission_id.clone().unwrap();
        let assistant_msg_id = ov.assistant_message_id.clone().unwrap();
        let source_host_id = crate::web_api::ensure_host_id(store);
        let exact_key = format!("exact_run_invocation:{conv_id}:{run_id}");
        let host_invocation_snapshot = json!({
            "primary": {
                "model_id": run_cfg.route.model,
                "endpoint": run_cfg.route.endpoint,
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
            "permission_mode": match run_cfg.policy.profile {
                PermissionProfile::WorkspaceAuto => "workspace_auto",
                PermissionProfile::AllowAll => "allow_all",
                PermissionProfile::Cautious => "cautious",
            },
            "plan_mode": run_cfg.policy.plan_mode
        });
        // The App and its model worker have independent lifetimes. Admit the owner
        // durably before publishing it to the client or starting another model call.
        let owner_key = format!("current_run:{conv_id}");
        store.with_write_tx(|tx| {
            if let Some(owner) = tx.get_kv(&owner_key)?.filter(|owner| !owner.is_null()) {
                let previous = owner["run_id"].as_str().unwrap_or_default();
                let seal = tx.get_kv(&format!("run_terminal:{previous}"))?;
                if seal.as_ref().is_none_or(|t| t["conversation_id"] != conv_id || t["run_id"] != previous) {
                    return Err(nola_store::StoreError::Other("conversation_busy".into()));
                }
            }
            if let Some(command) = &ov.queued_user_command_id {
                if command != &run_id {
                    return Err(nola_store::StoreError::Other("queued action identity mismatch".into()));
                }
                nola_modules::a2ui::consume_ui_action(tx, &format!("agent_cmd_queue:{conv_id}"), command, Some(prompt), None)?;
            }
            tx.set_kv(&owner_key, &json!({
                "conversation_id":conv_id,"run_id":run_id,"assistant_message_id":assistant_msg_id,
                "kind":"conversation","status":"running","host_worker_pid":std::process::id(),
                "host_worker_birth":crate::daemon::host_worker_birth(std::process::id()),"started_at_ms":now_ms()
            }))
        }).map_err(|e| e.to_string())?;
        let core_session_id = match store.get_kv(&exact_key).ok().flatten() {
            Some(mut inv) => {
                let csid = inv.str_any(&["core_session_id"])
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| conv_id.clone());
                let needs_host_inv = inv
                    .get("host_invocation")
                    .and_then(|v| v.as_object())
                    .is_none_or(|o| o.is_empty());
                if inv.get("checkpoint_sha256").is_none_or(|v| v.is_null()) || needs_host_inv {
                    if let Some(obj) = inv.as_object_mut() {
                        obj.insert("core_session_id".into(), json!(csid));
                        if needs_host_inv {
                            obj.insert("host_invocation".into(), host_invocation_snapshot.clone());
                        }
                        if obj.get("checkpoint_sha256").is_none_or(|v| v.is_null()) {
                            obj.insert("checkpoint_revision".into(), json!(1i64));
                            obj.insert("checkpoint_event_cursor".into(), json!(0i64));
                            obj.insert(
                                "checkpoint_sha256".into(),
                                json!(nola_types::sha256_hex(
                                    format!("checkpoint:{conv_id}:{run_id}").as_bytes()
                                )),
                            );
                        }
                    }
                    let _ = store.set_kv(&exact_key, &inv);
                }
                csid
            }
            None => {
                let digest = nola_types::sha256_hex(
                    format!("{conv_id}:{run_id}:{assistant_msg_id}").as_bytes(),
                );
                let ckpt_sha =
                    nola_types::sha256_hex(format!("checkpoint:{conv_id}:{run_id}").as_bytes());
                let inv = json!({
                    "conversation_id": conv_id,
                    "run_id": run_id,
                    "assistant_message_id": assistant_msg_id,
                    "invocation_config_digest": digest,
                    "status": "running",
                    "host_invocation": host_invocation_snapshot,
                    "core_session_id": conv_id,
                    "checkpoint_revision": 1i64,
                    "checkpoint_event_cursor": 0i64,
                    "checkpoint_sha256": ckpt_sha,
                    "created_at_ms": now_ms()
                });
                let _ = store.set_kv(&exact_key, &inv);
                conv_id.clone()
            }
        };
        let trace_id = format!("trace-{run_id}");
        let trace_seq = std::sync::atomic::AtomicU64::new(0);
        let emit_line = |val: &Value| {
            if let Ok(line) = serde_json::to_string(val) {
                let _g = out_lock_ev.lock().unwrap();
                println!("{line}");
                let _ = io::stdout().flush();
            }
        };
        // Immediately notify MacLocalAgentRuntime that this canonical Run has been admitted
        // so mid-stream cancellation (Stop button) and session recovery are live from token 0.
        emit_line(&json!({
            "type": "submission_admitted",
            "conversation_id": conv_id,
            "run_id": run_id,
            "assistant_message_id": assistant_msg_id
        }));
        let emit_trace = |kind: &str, status: &str, span_id: Option<&str>, payload: Value| -> u64 {
            let seq = trace_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let frame = json!({
                "type": kind,
                "canonical_run_id": run_id,
                "trace": {
                    "schema_version": 1,
                    "trace_id": trace_id,
                    "run_id": run_id,
                    "conversation_id": conv_id,
                    "message_id": assistant_msg_id,
                    "turn_id": run_id,
                    "event_id": format!("{run_id}:ev:{seq}"),
                    "sequence": seq,
                    "emitted_at": crate::web_api::ms_to_rfc3339(now_ms()),
                    "kind": kind,
                    "span_id": span_id,
                    "parent_span_id": Value::Null,
                    "status": status,
                    "visibility": "public",
                    "payload": payload
                }
            });
            emit_line(&frame);
            seq
        };
        // The runtime owns partial output, retries and tool completion. Keep only
        // the extra CLI presentation rows and arguments needed for surface lookup.
        let mut compactions = Vec::new();
        let mut tool_count = 0;
        let mut surface_arguments = std::collections::HashMap::new();
        let mut recorded_surfaces: Vec<Value> = Vec::new();
        let run_state = json!({
            "conversation_id": conv_id,
            "run_id": run_id,
            "assistant_message_id": assistant_msg_id,
            "session_id": core_session_id,
            "created_at_ms": now_ms(),
            "journal_identity": crate::daemon::journal_identity_value(
                store,
                &conv_id,
                &run_id,
                &assistant_msg_id,
            ),
            "journal_seq": 0u64,
            "sequence": 1u64,
            "status": "running"
        });
        if !prompt.trim().is_empty() {
            let user_msg_id = ov
                .user_message_id
                .clone()
                .unwrap_or_else(|| format!("{run_id}:user"));
            let _ = store.append_event(
                &conv_id,
                "chat_user",
                json!({
                    "id": user_msg_id,
                    "message_id": user_msg_id,
                    "content": prompt
                }),
                now_ms(),
            );
        }
        let effective_prompt = format_turn_prompt_with_attachments(prompt, overrides.as_ref());
        let mut journal_pub = crate::daemon::live_journal::LiveJournalPublisher::new(
            run_state,
            source_host_id.clone(),
            0,
            Some(workspace.to_path_buf()),
        );

        let host_runtime = crate::shared_conversation_runtime();
        host_runtime.begin_turn(
            &conv_id,
            run_id.clone(),
            run_cfg.route.model.clone(),
            Arc::clone(&cancel),
        );
        let mut on_event = |ev: AgentEvent| {
            host_runtime.apply_event(&conv_id, &ev);
            for j_frame in journal_pub.on_agent_event(store, &ev) {
                emit_line(&j_frame);
            }
            match ev {
                AgentEvent::SessionStarted { ref session_id, .. } => {
                    if !session_id.trim().is_empty() {
                        live_session_id = session_id.clone();
                    }
                    emit_trace("run.started", "running", None, json!({}));
                }
                AgentEvent::StreamReset => {
                    emit_line(&json!({
                        "type": "stream_reset",
                        "session_id": conv_id
                    }));
                }
                AgentEvent::TextDelta { ref delta } => {
                    if !delta.is_empty() {
                        emit_line(&json!({
                            "type": "text_delta",
                            "delta": delta,
                            "session_id": conv_id
                        }));
                    }
                }
                AgentEvent::ReasoningDelta { ref delta } => {
                    if !delta.is_empty() {
                        emit_line(&json!({
                            "type": "reasoning_delta",
                            "delta": delta,
                            "session_id": conv_id
                        }));
                    }
                }
                AgentEvent::ToolStarted {
                    ref call_id,
                    ref name,
                    ref arguments,
                    ..
                } => {
                    tool_count += 1;
                    if matches!(name.as_str(), "render_ui_surface" | "delete_ui_surface") {
                        surface_arguments.insert(call_id.clone(), arguments.clone());
                    }
                    emit_trace(
                        "tool.started",
                        "running",
                        Some(call_id),
                        json!({
                            "call_id": call_id,
                            "tool_name": name
                        }),
                    );
                }
                AgentEvent::ToolFinished {
                    ref call_id,
                    ref name,
                    is_error,
                    ref summary,
                    ..
                } => {
                    if !is_error && (name == "render_ui_surface" || name == "delete_ui_surface") {
                        let tool_args = surface_arguments.remove(call_id).unwrap_or_else(|| json!({}));
                        let target_sid =
                            nola_modules::a2ui::extract_surface_id_from_args(&tool_args);
                        let surfaces =
                            nola_modules::a2ui::list_conversation_surfaces(store, &conv_id);
                        let matched = target_sid
                            .as_deref()
                            .and_then(|sid| surfaces.iter().find(|s| s.identity.surface_id == sid))
                            .or_else(|| {
                                surfaces
                                    .iter()
                                    .filter(|s| s.identity.owner.originating_run_id == run_id)
                                    .last()
                            });
                        if let Some(snap) = matched {
                            if let Ok(val) = serde_json::to_value(snap) {
                                host_runtime.record_ui_surface(&conv_id, val.clone());
                                let sid = snap.identity.surface_id.as_str();
                                if let Some(existing) = recorded_surfaces.iter_mut().find(|s| {
                                    s.pointer("/identity/surface_id").and_then(Value::as_str)
                                        == Some(sid)
                                }) {
                                    *existing = val.clone();
                                } else {
                                    recorded_surfaces.push(val.clone());
                                }
                                emit_line(&json!({
                                    "type": "ui_surface",
                                    "session_id": conv_id,
                                    "snapshot": val
                                }));
                            }
                        }
                    }
                    emit_trace(
                        "tool.completed",
                        if is_error { "failed" } else { "completed" },
                        Some(call_id),
                        json!({
                            "call_id": call_id,
                            "tool_name": name,
                            "summary": summary
                        }),
                    );
                }
                AgentEvent::Compacted {
                    tokens_before,
                    tokens_after,
                    ..
                } => {
                    let summary = format!("{tokens_before} -> {tokens_after} tokens");
                    let position = tool_count + compactions.len();
                    let call_id = format!("compaction:{}", position + 1);
                    let now = now_ms();
                    compactions.push((position, json!({
                        "id": call_id,
                        "call_id": call_id,
                        "name": "context.compacted",
                        "arguments": {
                            "tokens_before": tokens_before,
                            "tokens_after": tokens_after
                        },
                        "is_error": false,
                        "summary": summary,
                        "started_at_ms": now,
                        "finished_at_ms": now
                    })));
                    emit_trace(
                        "context.compacted",
                        "completed",
                        None,
                        json!({
                            "summary": format!("Context compacted ({tokens_before} -> {tokens_after} tokens)")
                        }),
                    );
                }
                _ => {}
            }
        };
        let run_res = if is_external_turn {
            let ext_backend = turn_execution_backend.as_deref().unwrap_or("codex");
            let effective_ext_session_id = turn_external_session_id.clone().or_else(|| {
                crate::execution_backends::load_persisted_external_session_id(
                    store,
                    &conv_id,
                    ext_backend,
                )
            });
            let normalized_ext_effort = run_cfg
                .route
                .reasoning_effort
                .as_deref()
                .and_then(normalize_reasoning_effort);
            let ext_res = crate::execution_backends::run_external_agent_turn(
                ext_backend,
                &effective_prompt,
                workspace,
                turn_execution_model.as_deref(),
                normalized_ext_effort.as_deref(),
                effective_ext_session_id.as_deref(),
                &cancel,
                |ev| match ev {
                    crate::execution_backends::ExternalAgentStreamEvent::TextDelta(delta) => {
                        if !delta.is_empty() {
                            on_event(AgentEvent::TextDelta { delta });
                        }
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::ReasoningDelta(delta) => {
                        if !delta.is_empty() {
                            on_event(AgentEvent::ReasoningDelta { delta });
                        }
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::SessionStarted(sid) => {
                        crate::execution_backends::persist_external_session_id(
                            store,
                            &conv_id,
                            ext_backend,
                            &sid,
                        );
                        emit_line(&json!({
                            "type": "status",
                            "title": ext_backend,
                            "detail": "external_session_started",
                            "text": sid,
                            "session_id": conv_id
                        }));
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::ModelReported(m) => {
                        if external_reported_model.is_none() {
                            external_reported_model = Some(m);
                        }
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::Usage(_)
                    | crate::execution_backends::ExternalAgentStreamEvent::FinalFallback(_)
                    | crate::execution_backends::ExternalAgentStreamEvent::Error(_) => {}
                },
            );
            match ext_res {
                Ok(er) => {
                    if let Some(m) = er.reported_model {
                        external_reported_model = Some(m);
                    }
                    if let Some(ref sid) = er.session_id {
                        crate::execution_backends::persist_external_session_id(
                            store,
                            &conv_id,
                            ext_backend,
                            sid,
                        );
                    }
                    crate::execution_backends::persist_external_turn_usage(
                        store,
                        &conv_id,
                        &er.usage,
                    );
                    Ok(nola_engine::AgentRunResult {
                        session_id: conv_id.clone(),
                        final_text: er.final_text,
                        steps: 1,
                        usage: er.usage,
                        effects: Vec::new(),
                        cancelled: er.cancelled,
                        stop_reason: None,
                        verification: None,
                    })
                }
                Err(msg) => Err(nola_engine::AgentError::Llm(
                    nola_llm::LlmError::Wire(msg),
                )),
            }
        } else {
            engine.run_identified(
                &ctx,
                &effective_prompt,
                Vec::new(),
                run_cfg,
                Some(&run_id),
                on_event,
            )
        };
        let effective_attribution_model: Option<&str> = if is_external_turn {
            external_reported_model.as_deref()
        } else {
            (!route_model.is_empty()).then_some(route_model.as_str())
        };
        let turn_reply_attribution = nola_types::ReplyAttribution::resolve(
            None,
            None,
            turn_execution_backend.as_deref(),
            effective_attribution_model,
        );
        ctx.pty.close_all();
        let transcript = |turn: nola_engine::CompletedTurnArtifact| {
            let mut tools: Vec<Value> = turn.tool_calls.iter().map(|tool| {
                let mut value = tool.to_legacy_web_json();
                value["id"] = json!(tool.call_id);
                value["call_id"] = json!(tool.call_id);
                value["is_error"] = json!(tool.is_error);
                value
            }).collect();
            for (index, notice) in compactions {
                tools.insert(index.min(tools.len()), notice);
            }
            (turn.text, turn.reasoning, tools)
        };
        match run_res {
            Ok(res) => {
                let was_cancelled = res.cancelled || cancel.load(Ordering::Relaxed);
                let incomplete = res.stop_reason.is_some();
                let terminal_status = if was_cancelled {
                    "cancelled"
                } else if incomplete {
                    "incomplete"
                } else {
                    "completed"
                };
                let Some(artifact) = host_runtime.finish_turn_ok(
                    &conv_id, &res.final_text, res.usage.clone(), was_cancelled,
                ) else { return Ok(1) };
                let (final_text, acc_reasoning, recorded_tools) = transcript(artifact);
                let finished_journal = journal_pub.finish_parts(
                    store,
                    terminal_status,
                    &final_text,
                    &acc_reasoning,
                    false,
                );
                let text_part_id = finished_journal.final_text_part_id;
                let latest_cursor = finished_journal.latest_cursor;
                if !was_cancelled
                    || !final_text.is_empty()
                    || !acc_reasoning.is_empty()
                    || !recorded_tools.is_empty()
                    || !recorded_surfaces.is_empty()
                {
                    let mut payload = json!({
                        "id": assistant_msg_id,
                        "message_id": assistant_msg_id,
                        "content": final_text,
                        "reasoning": acc_reasoning,
                        "status": terminal_status,
                        "stop_reason": res.stop_reason,
                        "cancelled": was_cancelled,
                        "toolCalls": recorded_tools,
                        "uiSurfaces": recorded_surfaces,
                        "usage": res.usage
                    });
                    if let Some(m) = effective_attribution_model {
                        payload["model_id"] = json!(m);
                    }
                    if let Some(ref backend) = turn_execution_backend {
                        payload["execution_backend"] = json!(backend);
                    }
                    if turn_reply_attribution.kind != nola_types::ReplyAttributionKind::Nola {
                        payload["reply_attribution"] = json!(turn_reply_attribution);
                    }
                    let _ = store.append_event(
                        &conv_id,
                        "chat_assistant",
                        payload,
                        now_ms(),
                    );
                }
                emit_line(&json!({
                    "type": "assistant_journal_committed_v1",
                    "session_id": conv_id,
                    "source_host_id": source_host_id,
                    "through": latest_cursor
                }));
                let seq = emit_trace(
                    if was_cancelled {
                        "run.cancelled"
                    } else if incomplete {
                        "run.incomplete"
                    } else {
                        "run.completed"
                    },
                    terminal_status,
                    None,
                    json!({}),
                );
                journal_pub.run_state["status"] = json!(terminal_status);
                journal_pub.run_state["sequence"] = json!(seq);
                let context_usage_event = build_committed_context_usage_event(
                    store,
                    &conv_id,
                    &run_id,
                    seq.min(i64::MAX as u64) as i64,
                    &res.usage,
                );
                emit_line(&context_usage_event);
                let seal = crate::daemon::build_and_store_terminal_seal(
                    store,
                    &journal_pub.run_state,
                    &text_part_id,
                );
                emit_line(&json!({
                    "type": "assistant_run_terminal_committed_v1",
                    "session_id": conv_id,
                    "source_host_id": source_host_id,
                    "run_id": run_id,
                    "seal_digest": seal["seal_digest"]
                }));
                if was_cancelled {
                    emit_line(&json!({
                        "type": "turn_cancelled",
                        "protocol_version": 1,
                        "session_id": core_session_id,
                        "turn_id": run_id,
                        "canonical_run_id": run_id,
                        "cursor": seq,
                        "revision": seq,
                        "reason": "cancelled_by_user"
                    }));
                    return Ok(0);
                }
                let mut terminal_event = json!({
                    "type": if incomplete { "turn_failed" } else { "turn_completed" },
                    "protocol_version": 1,
                    "session_id": core_session_id,
                    "turn_id": run_id,
                    "canonical_run_id": run_id,
                    "cursor": seq,
                    "revision": seq,
                    "usage": res.usage
                });
                if let Some(reason) = res.stop_reason.as_deref() {
                    terminal_event["code"] = json!(reason);
                    terminal_event["reason"] = json!(crate::tui::incomplete_turn_notice(reason, effective_lang.as_deref()));
                }
                emit_line(&terminal_event);
                if let Some(ref out_path) = opts.output_file {
                    reject_if_symlink(out_path)?;
                    if let Some(parent) = out_path.parent() {
                        if !parent.as_os_str().is_empty() {
                            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                        }
                    }
                    fs::write(out_path, &final_text).map_err(|e| {
                        format!("failed to write --output '{}': {e}", out_path.display())
                    })?;
                }
                return Ok(u8::from(incomplete));
            }
            Err(e) => {
                let raw_err = e.user_friendly_message();
                let err_msg = format_user_facing_run_error(&raw_err, &route_endpoint);
                let was_cancelled = cancel.load(Ordering::Relaxed)
                    || matches!(e, nola_engine::AgentError::Cancelled);
                let artifact = if was_cancelled {
                    host_runtime.finish_turn_ok(&conv_id, "", Default::default(), true)
                } else {
                    host_runtime.finish_turn_error(&conv_id, err_msg.clone())
                };
                let Some(artifact) = artifact else { return Ok(1) };
                let (acc_text, acc_reasoning, recorded_tools) = transcript(artifact);
                let status = if was_cancelled { "cancelled" } else { "failed" };
                let finished_err_journal = journal_pub.finish_parts(
                    store,
                    status,
                    &acc_text,
                    &acc_reasoning,
                    false,
                );
                if !acc_text.is_empty()
                    || !acc_reasoning.is_empty()
                    || !recorded_tools.is_empty()
                    || !recorded_surfaces.is_empty()
                {
                    let mut err_payload = json!({
                        "id": assistant_msg_id,
                        "message_id": assistant_msg_id,
                        "content": acc_text,
                        "reasoning": acc_reasoning,
                        "toolCalls": recorded_tools,
                        "uiSurfaces": recorded_surfaces,
                        "status": status
                    });
                    if let Some(m) = effective_attribution_model {
                        err_payload["model_id"] = json!(m);
                    }
                    if let Some(ref backend) = turn_execution_backend {
                        err_payload["execution_backend"] = json!(backend);
                    }
                    if turn_reply_attribution.kind != nola_types::ReplyAttributionKind::Nola {
                        err_payload["reply_attribution"] = json!(turn_reply_attribution);
                    }
                    let _ = store.append_event(&conv_id, "chat_assistant", err_payload, 50_000);
                }
                let _ = store.append_event(
                    &conv_id,
                    "run_error",
                    json!({"run_id": run_id, "assistant_message_id": assistant_msg_id, "status": status, "error": err_msg}),
                    now_ms(),
                );
                let seq = trace_seq.fetch_add(1, Ordering::SeqCst) + 1;
                journal_pub.run_state["status"] = json!(status);
                journal_pub.run_state["sequence"] = json!(seq);
                journal_pub.run_state["error"] = json!({"code": "run_failed", "message": err_msg});
                let seal = crate::daemon::build_and_store_terminal_seal(
                    store,
                    &journal_pub.run_state,
                    &finished_err_journal.final_text_part_id,
                );
                emit_line(&json!({
                    "type": "assistant_run_terminal_committed_v1",
                    "session_id": conv_id,
                    "source_host_id": source_host_id,
                    "run_id": run_id,
                    "seal_digest": seal["seal_digest"]
                }));
                emit_line(&json!({
                    "type": if was_cancelled { "turn_cancelled" } else { "turn_failed" },
                    "protocol_version": 1,
                    "session_id": core_session_id,
                    "turn_id": run_id,
                    "canonical_run_id": run_id,
                    "cursor": seq,
                    "revision": seq,
                    "reason": err_msg
                }));
                return Err(err_msg);
            }
        }
    }

    store
        .append_event(
            &effective_session_id,
            "chat_user",
            json!({"content": prompt}),
            nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE,
        )
        .map_err(|err| err.to_string())?;
    let effective_prompt = format_turn_prompt_with_attachments(prompt, overrides.as_ref());
    let res = engine
        .run(&ctx, &effective_prompt, run_cfg, |ev| {
            if let AgentEvent::SessionStarted { ref session_id, .. } = ev {
                if !session_id.trim().is_empty() {
                    live_session_id = session_id.clone();
                }
            }
            if json_mode {
                if let Ok(line) = serde_json::to_string(&ev) {
                    let _g = out_lock_ev.lock().unwrap();
                    println!("{line}");
                    let _ = io::stdout().flush();
                }
                if let AgentEvent::ToolFinished {
                    ref name, is_error, ..
                } = ev
                {
                    if !is_error && (name == "render_ui_surface" || name == "delete_ui_surface") {
                        let frames = collect_a2ui_surface_frames(
                            store,
                            &effective_session_id,
                            &live_session_id,
                        );
                        if !frames.is_empty() {
                            let _g = out_lock_ev.lock().unwrap();
                            for frame in frames {
                                if let Ok(line) = serde_json::to_string(&frame) {
                                    println!("{line}");
                                }
                            }
                            let _ = io::stdout().flush();
                        }
                    }
                }
            } else {
                match ev {
                    AgentEvent::TextDelta { delta } => {
                        print!("{delta}");
                        let _ = io::stdout().flush();
                    }
                    AgentEvent::StreamReset => {
                        if io::stderr().is_terminal() {
                            let label = crate::tui::i18n::TuiLocale::detect().pick([
                                "↻ Retrying response stream…",
                                "↻ 正在重试响应流…",
                                "↻ 正在重試回應串流…",
                                "↻ 応答ストリームを再試行しています…",
                                "↻ 응답 스트림을 다시 시도하는 중…",
                                "↻ Antwort-Stream wird erneut versucht…",
                                "↻ Reintentando flujo de respuesta…",
                                "↻ Nouvelle tentative du flux de réponse…",
                                "↻ Повторная попытка потока ответа…",
                            ]);
                            eprintln!("\n\x1b[2m{label}\x1b[0m");
                        }
                    }
                    AgentEvent::ToolStarted {
                        name, arguments, ..
                    } if io::stderr().is_terminal() => {
                        let title = format_tool_display_title(&name, &arguments);
                        let is_subagent = matches!(
                            name.as_str(),
                            "spawn_agent" | "delegate_expert" | "task_control"
                        );
                        if is_subagent {
                            eprintln!("\x1b[38;5;141m↳ {title}\x1b[0m");
                        } else {
                            eprintln!("\x1b[2m⚙ {title}\x1b[0m");
                        }
                    }
                    AgentEvent::ToolFinished {
                        name, is_error, summary, ..
                    } if name == "computer" && (is_error || summary.starts_with('⚠')) => {
                        let message: String = summary.chars().filter(|c| !c.is_control()).take(800).collect();
                        eprintln!("computer · {message}");
                    }
                    AgentEvent::ToolFinished {
                        name,
                        is_error,
                        summary,
                        ..
                    } if io::stderr().is_terminal()
                        && matches!(
                            name.as_str(),
                            "spawn_agent" | "delegate_expert" | "task_control"
                        ) =>
                    {
                        let mark = if is_error {
                            "\x1b[31m✗\x1b[0m"
                        } else {
                            "\x1b[32m✓\x1b[0m"
                        };
                        let brief: String = summary
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(96)
                            .collect();
                        eprintln!("  {mark} \x1b[2m{name}: {brief}\x1b[0m");
                    }
                    _ => {}
                }
            }
        })
        .map_err(|e| e.user_friendly_message())?;

    ctx.pty.close_all();
    if let Some(ref out_path) = opts.output_file {
        reject_if_symlink(out_path)?;
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(out_path, &res.final_text)
            .map_err(|e| format!("failed to write --output '{}': {e}", out_path.display()))?;
    }
    if let Some(reason) = res.stop_reason.as_deref() {
        eprintln!("{}", crate::tui::incomplete_turn_notice(reason, effective_lang.as_deref()));
        return Ok(1);
    }
    if !json_mode && !res.final_text.ends_with('\n') {
        println!();
    }
    Ok(0)
}

pub(super) fn collect_a2ui_surface_frames(
    store: &Store,
    primary_session: &str,
    fallback_session: &str,
) -> Vec<Value> {
    let mut target_session = primary_session;
    let mut surfaces = nola_modules::a2ui::list_conversation_surfaces(store, primary_session);
    if surfaces.is_empty() && !fallback_session.is_empty() && fallback_session != primary_session {
        let alt = nola_modules::a2ui::list_conversation_surfaces(store, fallback_session);
        if !alt.is_empty() {
            target_session = fallback_session;
            surfaces = alt;
        }
    }
    let mut frames = Vec::new();
    for snap in surfaces {
        if let Ok(snap_val) = serde_json::to_value(&snap) {
            frames.push(json!({
                "type": "ui_surface",
                "session_id": target_session,
                "snapshot": snap_val
            }));
        }
    }
    frames
}

pub(super) fn append_expert_and_host_context_blocks(
    store: &Store,
    prompt: &str,
    overrides: Option<&HostRunOverrides>,
    frozen_blocks: &mut Vec<nola_types::FrozenSystemBlock>,
) {
    let raw_experts: Vec<Value> = store
        .list_module_records::<Value>("expert_peer")
        .unwrap_or_default()
        .into_iter()
        .filter(|v| {
            v.str_any(&["availability"])
                .is_none_or(|a| !a.eq_ignore_ascii_case("disabled"))
        })
        .collect();

    if !raw_experts.is_empty() {
        let mut lines = vec!["Saved Nola experts:".to_string()];
        for rec in raw_experts.iter().take(32) {
            let name = rec.str_or(&["name"], "");
            let id = rec.str_or(&["id"], "");
            let role = rec.str_or(&["role"], "specialist");
            let desc = rec.str_any(&["description"])
                .map(str::trim)
                .unwrap_or("");
            if !name.is_empty() {
                if desc.is_empty() {
                    lines.push(format!("- {name} (id={id}, role={role})"));
                } else {
                    lines.push(format!("- {name} (id={id}, role={role}): {desc}"));
                }
            }
        }
        frozen_blocks.push(nola_types::FrozenSystemBlock {
            id: "saved_experts_directory".into(),
            text: lines.join("\n"),
        });

        // Resolve explicitly selected experts (from macOS composer) AND @mentions in prompt text.
        let mut target_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut target_names: std::collections::HashSet<String> = std::collections::HashSet::new();
        if let Some(ov) = overrides {
            for sel in &ov.selected_experts {
                if let Some(id) = sel.str_non_empty(&["agent_id", "agentId", "id"])
                {
                    target_ids.insert(id.to_string());
                }
                if let Some(n) = sel.str_non_empty(&["name"])
                {
                    target_names.insert(n.to_lowercase());
                }
            }
            for m in &ov.expert_mentions {
                if let Some(id) = m.str_non_empty(&["agent_id", "agentId", "id"])
                {
                    target_ids.insert(id.to_string());
                }
                if let Some(n) = m.str_any(&["name", "display_name", "label"])
                    .map(|s| s.trim().trim_start_matches('@'))
                    .filter(|s| !s.is_empty())
                {
                    target_names.insert(n.to_lowercase());
                }
            }
        }
        for mention in nola_modules::parse_expert_mentions(prompt) {
            let clean = mention.trim().trim_start_matches('@');
            if !clean.is_empty() {
                target_names.insert(clean.to_lowercase());
            }
        }

        let matched: Vec<&Value> = raw_experts
            .iter()
            .filter(|rec| {
                let id = rec.str_or(&["id"], "");
                let name = rec.str_or(&["name"], "");
                (!id.is_empty() && target_ids.contains(id))
                    || (!name.is_empty() && target_names.contains(&name.to_lowercase()))
            })
            .collect();

        if !matched.is_empty() {
            let mut active_lines = vec![
                "The user addressed the following saved experts. Use their supplied persona instructions. If specialized work needs delegation and delegate_expert is available, you may call it:".to_string(),
            ];
            for rec in matched {
                let name = rec.str_or(&["name"], "Expert");
                let id = rec.str_or(&["id"], "");
                let role = rec.str_or(&["role"], "specialist");
                let desc = rec.str_any(&["description"])
                    .map(str::trim)
                    .unwrap_or("");
                let sys = rec.str_any(&["system_prompt"])
                    .map(str::trim)
                    .unwrap_or("");
                let mut entry = format!("### Expert: {name} (id={id}, role={role})");
                if !desc.is_empty() {
                    entry.push_str(&format!("\nResponsibilities: {desc}"));
                }
                if !sys.is_empty() && sys != desc {
                    entry.push_str(&format!("\nPersona instructions: {sys}"));
                }
                active_lines.push(entry);
            }
            frozen_blocks.push(nola_types::FrozenSystemBlock {
                id: "active_expert_mentions".into(),
                text: active_lines.join("\n"),
            });
        }
    }

    let Some(ov) = overrides else {
        return;
    };

    if !ov.context_components.is_empty() {
        let mut ctx_parts: Vec<String> = Vec::new();
        for comp in &ov.context_components {
            let kind = comp.str_or(&["kind"], "context");
            let id = comp.str_or(&["id"], "");
            // Device-scoped samples require the owning device's OS authority.
            // The desktop Host can only resolve its registered source catalog.
            if comp.get("context_system_source").is_some() || kind == "main_expert_selection"
                || id == "nola.main-expert-selection" {
                continue;
            }
            let title = comp
                .pointer("/source/title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(kind);
            let content_text = match comp.get("content") {
                Some(Value::String(s)) => s.trim().to_string(),
                Some(other) if !other.is_null() => other.to_string(),
                _ => String::new(),
            };
            if !content_text.is_empty() {
                let char_budget = if kind == "attachment" { 64_000 } else { 4_000 };
                let clipped: String = content_text.chars().take(char_budget).collect();
                let text = format!("[{title}]\n{clipped}");
                if let Some(source) = comp.get("context_source_id") {
                    if let Some(source_id) = source.as_str().filter(|s| !s.is_empty()) {
                        frozen_blocks.push(nola_types::FrozenSystemBlock::from_conversation_source(source_id, text));
                    }
                } else if (kind == "platform_data" && id.starts_with("platform:"))
                    || (kind == "web_retrieval" && id.starts_with("web:")) {
                    // Released Mac clients placed the registered source ID on the component itself.
                    frozen_blocks.push(nola_types::FrozenSystemBlock::from_conversation_source(id, text));
                } else {
                    ctx_parts.push(text);
                }
            }
        }
        if !ctx_parts.is_empty() {
            frozen_blocks.push(nola_types::FrozenSystemBlock {
                id: "host_context_components".into(),
                text: ctx_parts.join("\n\n"),
            });
        }
    }
}

pub(super) fn format_turn_prompt_with_attachments(
    prompt: &str,
    overrides: Option<&HostRunOverrides>,
) -> String {
    let Some(ov) = overrides else {
        return prompt.to_string();
    };
    if ov.attachments.is_empty() {
        return prompt.to_string();
    }
    let mut lines = Vec::new();
    for att in &ov.attachments {
        let name = att.str_or(&["name"], "file");
        let path = att.str_or(&["path"], "");
        let mime = att.str_or(&["mime_type"], "application/octet-stream");
        if !path.is_empty() {
            lines.push(format!("- {name} ({mime}): {path}"));
        }
    }
    if lines.is_empty() {
        return prompt.to_string();
    }
    let trimmed = prompt.trim_end();
    if trimmed.is_empty() {
        format!(
            "[Attached files — inspect directly with read_file]\n{}",
            lines.join("\n")
        )
    } else {
        format!(
            "{trimmed}\n\n[Attached files — inspect directly with read_file]\n{}",
            lines.join("\n")
        )
    }
}

pub(super) fn format_user_facing_run_error(raw: &str, endpoint: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let is_local_route_block = lower.contains("no route to host")
        || lower.contains("os error 65")
        || lower.contains("ehostunreach")
        || lower.contains("local network prohibited");
    let ep_lower = endpoint.to_ascii_lowercase();
    let is_lan_endpoint = ep_lower.contains("://192.168.")
        || ep_lower.contains("://10.")
        || ep_lower.contains("://172.")
        || ep_lower.contains(".local");
    if is_local_route_block && is_lan_endpoint {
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
                "Не удалось подключиться к локальному сервису модели ({0}): macOS заблокировала доступ к локальной сети (No route to host / os error 65). Разрешите Nola в «Системные настройки → Конфиденциальность и безопасность → Локальная сеть» или убедитесь, что сервис запущен, и повторите попытку.\n\nИсходная ошибка: {1}",
            ],
            &[("{0}", endpoint), ("{1}", raw)],
        );
    }
    raw.to_string()
}

pub(super) fn resolve_route_with_overrides(
    cfg: &AppliedConfig,
    opts: &CliOptions,
    overrides: Option<&HostRunOverrides>,
) -> Result<ModelRouteConfig, String> {
    let ov_connection_id = overrides
        .and_then(|o| o.connection_id.clone())
        .filter(|s| !s.trim().is_empty());
    let ov_endpoint = overrides
        .and_then(|o| o.endpoint.clone())
        .or_else(|| opts.endpoint.clone())
        .filter(|s| !s.trim().is_empty());
    let ov_model = overrides
        .and_then(|o| o.model_id.clone())
        .or_else(|| opts.model.clone())
        .filter(|s| !s.trim().is_empty());
    let ov_api_key = overrides.and_then(|o| o.api_key.clone());
    let ov_protocol = overrides
        .and_then(|o| o.protocol.as_deref())
        .and_then(ModelProtocol::parse);
    let ov_reasoning_effort = overrides
        .and_then(|o| o.reasoning_effort.clone())
        .or_else(|| opts.reasoning_effort.clone())
        .filter(|s| !s.trim().is_empty());

    // Apply explicit overrides BEFORE falling back to cfg.llm.default_model!
    if let (Some(ep), Some(m)) = (ov_endpoint.clone(), ov_model.clone()) {
        let matched_conn = ov_connection_id
            .as_deref()
            .and_then(|cid| cfg.llm.connections.iter().find(|c| c.id == cid))
            .or_else(|| {
                cfg.llm
                    .connections
                    .iter()
                    .find(|c| c.endpoint.trim_end_matches('/') == ep.trim_end_matches('/'))
            });
        let matched_entry = matched_conn.and_then(|c| c.models.iter().find(|e| e.id == m));
        let protocol = ov_protocol
            .or_else(|| {
                matched_conn
                    .and_then(|c| c.protocol.as_deref().or(c.provider.as_deref()))
                    .and_then(ModelProtocol::parse)
            })
            .unwrap_or(ModelProtocol::OpenAiChat);
        let api_key = ov_api_key
            .or_else(|| matched_conn.and_then(|c| c.api_key.clone()))
            .or_else(|| {
                matched_conn
                    .and_then(|c| c.api_key_env.as_deref())
                    .and_then(|env_k| std::env::var(env_k).ok())
            })
            .or_else(|| std::env::var("NOLA_API_KEY").ok())
            .or_else(|| std::env::var("OPENAI_API_KEY").ok())
            .unwrap_or_default();
        let effective_reasoning_effort =
            ov_reasoning_effort.or_else(|| matched_entry.and_then(|e| e.reasoning_effort.clone()));
        let mut capabilities = matched_entry
            .and_then(|e| e.capabilities.clone())
            .unwrap_or_default();
        let entry_temp = matched_entry.and_then(|e| e.temperature);
        let entry_top_p = matched_entry.and_then(|e| e.top_p);
        let entry_top_k = matched_entry.and_then(|e| e.top_k);
        capabilities.sampling_parameters =
            crate::model_catalog::resolve_sampling_parameters_capability(
                matched_entry.and_then(|e| e.capabilities.as_ref()),
                &ep,
                &m,
                entry_temp.is_some() || entry_top_p.is_some() || entry_top_k.is_some(),
                cfg.network_policy.as_deref() != Some("deny"),
            );
        if nola_llm::normalized_wire_reasoning_effort(effective_reasoning_effort.as_deref())
            .is_some()
        {
            capabilities.reasoning = true;
        }
        let resolved_ctx = crate::model_catalog::resolve_model_context_window(
            matched_entry.and_then(|e| e.context_window),
            &ep,
            &m,
            cfg.network_policy.as_deref() != Some("deny"),
        );
        return Ok(ModelRouteConfig {
            connection_id: ov_connection_id
                .or_else(|| matched_conn.map(|c| c.id.clone()))
                .unwrap_or_else(|| "host".into()),
            endpoint: ep,
            protocol,
            model: m,
            api_key,
            context_window: resolved_ctx,
            compact_threshold_tokens: matched_entry.and_then(|e| e.compact_threshold_tokens),
            max_output_tokens: matched_entry.and_then(|e| e.max_output_tokens),
            temperature: entry_temp,
            top_p: entry_top_p,
            top_k: entry_top_k,
            capabilities,
            reasoning_effort: effective_reasoning_effort,
            prompt_cache_key: Some("nola-v2-host".into()),
        });
    }

    // If `--profile <conn_id>` names a configured model connection (and not a permission profile),
    // use that connection as the base selection.
    let base_cfg = if let Some(ref prof_name) = opts.profile {
        if PermissionProfile::parse(prof_name).is_none() {
            if let Some(conn) = cfg
                .llm
                .connections
                .iter()
                .find(|c| c.id == *prof_name)
                .or_else(|| {
                    cfg.connection_extras
                        .iter()
                        .find(|(_, ex)| ex.name.as_deref() == Some(prof_name.as_str()))
                        .and_then(|(cid, _)| cfg.llm.connections.iter().find(|c| c.id == *cid))
                })
            {
                let mut cloned = cfg.clone();
                let chosen_model = ov_model
                    .clone()
                    .or_else(|| conn.models.first().map(|m| m.id.clone()))
                    .unwrap_or_default();
                cloned.llm.default_model = Some(DefaultModelSelection {
                    connection: conn.id.clone(),
                    model: chosen_model,
                });
                Some(cloned)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let connection_pinned = base_cfg.is_some();
    let effective_cfg = base_cfg.as_ref().unwrap_or(cfg);

    if ov_connection_id.is_some()
        || ov_endpoint.is_some()
        || ov_model.is_some()
        || ov_api_key.is_some()
        || ov_protocol.is_some()
        || ov_reasoning_effort.is_some()
    {
        let mut selected_cfg: Option<AppliedConfig> = None;
        let mut model_resolved_by_connection = false;
        if ov_endpoint.is_none() {
            if let Some(ref m) = ov_model {
                if let Some((conn_id, resolved_model)) = select_connection_for_model(
                    effective_cfg,
                    ov_connection_id.as_deref(),
                    m,
                    connection_pinned,
                ) {
                    let mut cloned = effective_cfg.clone();
                    cloned.llm.default_model = Some(DefaultModelSelection {
                        connection: conn_id,
                        model: resolved_model,
                    });
                    selected_cfg = Some(cloned);
                    model_resolved_by_connection = true;
                }
            } else if let Some(ref cid) = ov_connection_id {
                if let Some(conn) = effective_cfg.llm.connections.iter().find(|c| c.id == *cid) {
                    let mut cloned = effective_cfg.clone();
                    let chosen_model = conn
                        .models
                        .first()
                        .map(|m| m.id.clone())
                        .unwrap_or_default();
                    cloned.llm.default_model = Some(DefaultModelSelection {
                        connection: conn.id.clone(),
                        model: chosen_model,
                    });
                    selected_cfg = Some(cloned);
                }
            }
        }

        let route_cfg = selected_cfg.as_ref().unwrap_or(effective_cfg);
        let mut route = resolve_model_route(route_cfg)?;
        if let Some(ep) = ov_endpoint {
            route.endpoint = ep;
        }
        if !model_resolved_by_connection {
            if let Some(m) = ov_model {
                route.model = m;
            }
        }
        if let Some(k) = ov_api_key {
            route.api_key = k;
        }
        if let Some(p) = ov_protocol {
            route.protocol = p;
        }
        if let Some(effort) = ov_reasoning_effort {
            if nola_llm::normalized_wire_reasoning_effort(Some(&effort)).is_some() {
                route.capabilities.reasoning = true;
            }
            route.reasoning_effort = Some(effort);
        }
        return Ok(route);
    }

    resolve_model_route(effective_cfg)
}

fn select_connection_for_model(
    cfg: &AppliedConfig,
    ov_connection_id: Option<&str>,
    model_spec: &str,
    connection_pinned: bool,
) -> Option<(String, String)> {
    // 1. Honor explicit connection_id override first.
    if let Some(cid) = ov_connection_id {
        if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == cid) {
            let model_name = model_spec
                .split_once(':')
                .filter(|(prefix, rest)| *prefix == conn.id && !rest.is_empty())
                .map(|(_, rest)| rest)
                .unwrap_or(model_spec);
            return Some((conn.id.clone(), model_name.to_string()));
        }
    }

    // 2. Check `conn_id:model_id` ONLY when `conn_id` matches a real configured connection ID
    //    (so model names like `llama3:8b` are never split incorrectly).
    if let Some((conn_id, model_name)) = model_spec.split_once(':') {
        if !model_name.is_empty() && cfg.llm.connections.iter().any(|c| c.id == conn_id) {
            return Some((conn_id.to_string(), model_name.to_string()));
        }
    }

    // 3. Search configured connections owning `model_spec` unless `--profile <conn_id>` pinned one.
    if !connection_pinned {
        if let Some(sel) = &cfg.llm.default_model {
            if let Some(conn) = cfg
                .llm
                .connections
                .iter()
                .find(|c| c.id == sel.connection && c.models.iter().any(|m| m.id == model_spec))
            {
                return Some((conn.id.clone(), model_spec.to_string()));
            }
        }
        if let Some(conn) = cfg
            .llm
            .connections
            .iter()
            .find(|c| c.models.iter().any(|m| m.id == model_spec))
        {
            return Some((conn.id.clone(), model_spec.to_string()));
        }
    }

    None
}

/// Build the committed `context_usage` notification frame emitted on stdout after a turn
/// finishes and persists `session_state` / `usage` (covers both normal Nola turns and
/// external execution backend turns).
///
/// Emits `"type": "context_usage"` (matched by `MacLocalAgentRuntime.decodeContextUsage`)
/// with `"detail": "context_usage_committed"`, `"context_used_tokens"`, `"usage"`, and the
/// canonical `MacAgentTraceUsage` fields (`used_tokens`, `context_window_tokens`,
/// `prompt_token_limit`, `cached_input_tokens*`, `cache_write_input_tokens*`).
pub(crate) fn build_committed_context_usage_event(
    store: &Store,
    conv_id: &str,
    run_id: &str,
    rev: i64,
    turn_usage: &nola_types::TokenUsage,
) -> Value {
    let mut event = crate::daemon::context::build_context_usage_json(store, conv_id, rev);
    let used_tokens = event["used_tokens"].as_u64().unwrap_or(0);
    let cached_input = event["cache_read_tokens"]
        .as_u64()
        .unwrap_or(turn_usage.cache_read_tokens);
    let cache_write = event["cache_write_tokens"]
        .as_u64()
        .unwrap_or(turn_usage.cache_write_tokens);
    let usage_reported = event["usage_reported"]
        .as_bool()
        .unwrap_or(turn_usage.usage_reported);
    if let Some(obj) = event.as_object_mut() {
        obj.insert("type".into(), json!("context_usage"));
        obj.insert("detail".into(), json!("context_usage_committed"));
        obj.insert("session_id".into(), json!(conv_id));
        obj.insert("canonical_run_id".into(), json!(run_id));
        obj.insert("context_used_tokens".into(), json!(used_tokens));
        obj.insert("cached_input_tokens".into(), json!(cached_input));
        obj.insert("cached_input_tokens_reported".into(), json!(usage_reported));
        obj.insert("cache_write_input_tokens".into(), json!(cache_write));
        obj.insert(
            "cache_write_input_tokens_reported".into(),
            json!(usage_reported),
        );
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
    fn spec(&self) -> nola_types::ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, ctx: &nola_tools::ToolContext, args: Value) -> nola_types::ToolExecutionResult {
        let ctx_cancelled = || {
            ctx.cancel
                .as_ref()
                .is_some_and(|c| c.load(Ordering::SeqCst))
        };
        if self.stdin_closed.load(Ordering::SeqCst)
            || self.cancel.load(Ordering::SeqCst)
            || ctx_cancelled()
        {
            return nola_types::ToolExecutionResult::err_structured(
                "cancelled",
                "computer action cancelled",
                None,
            );
        }
        let req_id = format!("mac_comp_{}", nola_types::new_id());
        let user_supplied_path = args
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty());
        let max_width = args
            .get("max_width")
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(1280);
        let rx = self.hub.register_device_tool(
            req_id.clone(),
            self.session_id.clone(),
            "computer".into(),
            "computer_use".into(),
            args.clone(),
            Some("nola-mac-app".into()),
            Some(nola_types::now_ms() + 60_000),
        );
        {
            let _g = self.stdout_lock.lock().unwrap();
            emit_compact_json_line(&json!({
                "type": "device_tool_request",
                "request_id": req_id,
                "session_id": self.session_id,
                "tool_name": "computer",
                "arguments": args,
            }));
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        let reply = loop {
            if self.stdin_closed.load(Ordering::SeqCst)
                || self.cancel.load(Ordering::SeqCst)
                || ctx_cancelled()
            {
                let _ = self.hub.resolve_device_tool(
                    Some(&self.session_id),
                    &req_id,
                    json!({"is_error": true, "display": "cancelled"}),
                );
                return nola_types::ToolExecutionResult::err_structured(
                    "cancelled",
                    "computer action cancelled",
                    None,
                );
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                let _ = self.hub.resolve_device_tool(
                    Some(&self.session_id),
                    &req_id,
                    json!({"is_error": true, "display": "timeout"}),
                );
                return nola_types::ToolExecutionResult::err_structured(
                    "computer_timeout",
                    "macOS native computer bridge timed out waiting for Nola.app response",
                    None,
                );
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(120))) {
                Ok(v) => break v,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return nola_types::ToolExecutionResult::err_structured(
                        "computer_disconnected",
                        "macOS native computer bridge disconnected",
                        None,
                    );
                }
            }
        };

        let is_err = reply
            .get("is_error")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let display = reply
            .get("display")
            .and_then(Value::as_str)
            .unwrap_or("Computer action completed")
            .to_string();
        let mut output = reply.get("output").cloned().unwrap_or_else(|| json!({}));
        let media = nola_tools::computer::attach_screenshot_media_from_output(
            &mut output,
            max_width,
            !user_supplied_path,
        );
        if is_err {
            let msg = output
                .get("error")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&display)
                .to_string();
            return nola_types::ToolExecutionResult::err_structured("computer_error", msg, None);
        }
        let mut res = nola_types::ToolExecutionResult::ok_structured(output, display);
        res.media = media;
        res
    }
}

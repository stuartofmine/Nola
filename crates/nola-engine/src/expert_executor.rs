// SPDX-License-Identifier: AGPL-3.0-only
//! A bound Codex expert uses the host CLI for inference. Its tool requests are
//! executed by the ordinary child engine, with the child's catalog and policy.
use crate::ModelCaller;
use nola_llm::{CallParams, LlmError, PrivacyRedactor};
use nola_store::Store;
use nola_types::{
    new_id, ExecutionTargetSpec, ModelCapabilities, ModelRouteConfig, ModelStopReason,
    ModelStreamDelta, ModelTier, ModelToolCall, NormalizedModelResponse, StructuredModelRequest,
    TokenUsage,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, OnceLock,
};
use std::time::{Duration, Instant};

/// Request passed from `nola-engine` expert delegation to Core's external
/// execution backend runner (`codex`, `claude_code`, `antigravity`, `opencode`).
pub struct ExternalExpertTurnRequest {
    pub backend: String,
    pub prompt: String,
    pub workspace: PathBuf,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub cancel: Arc<AtomicBool>,
}

/// Normalized result returned by Core's external execution backend runner.
pub struct ExternalExpertTurnResponse {
    pub final_text: String,
    pub reasoning: Option<String>,
    pub model: Option<String>,
    pub usage: TokenUsage,
}

pub type ExternalExpertRunnerFn = Arc<
    dyn Fn(
            ExternalExpertTurnRequest,
            &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<ExternalExpertTurnResponse, String>
        + Send
        + Sync,
>;

pub type ScopedExternalExpertRunnerFn = Arc<
    dyn Fn(
            Option<(&Store, &str)>,
            ExternalExpertTurnRequest,
            &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<ExternalExpertTurnResponse, String>
        + Send
        + Sync,
>;

static EXTERNAL_EXPERT_RUNNER: OnceLock<ScopedExternalExpertRunnerFn> = OnceLock::new();

/// Hook resolving semantic model tiers (`fast`, `balanced`, `strong`) or the user's
/// `default_subagent_model` for ad-hoc subagents without coupling `nola-engine` to `nola-app`.
pub type TierRouteResolverFn = Arc<
    dyn Fn(&Store, &ModelRouteConfig, Option<ModelTier>, bool) -> Result<Option<ModelRouteConfig>, String>
        + Send
        + Sync,
>;

static TIER_ROUTE_RESOLVER: OnceLock<TierRouteResolverFn> = OnceLock::new();

/// Hook listing available execution backends, model tiers, and callable experts for
/// `list_execution_targets`.
pub type ExecutionTargetsProviderFn = Arc<dyn Fn(&Store) -> Value + Send + Sync>;

static EXECUTION_TARGETS_PROVIDER: OnceLock<ExecutionTargetsProviderFn> = OnceLock::new();

/// Register Core's external execution backend runner so `delegate_expert`, `spawn_agent`,
/// and room/peer expert calls execute external-backend targets directly through
/// `execution_backends.rs` without ever falling back to Nola's chat model.
pub fn register_external_runner(runner: ExternalExpertRunnerFn) {
    register_scoped_external_runner(Arc::new(move |_, req, delta| runner(req, delta)));
}

/// Pass the actual owner to the CLI adapter so its optional Host bridge can
/// recheck Bot limits at execution time, including for queued subagents.
pub fn register_scoped_external_runner(runner: ScopedExternalExpertRunnerFn) {
    let _ = EXTERNAL_EXPERT_RUNNER.set(runner);
}

/// Register Core's tier/default-subagent route resolver.
pub fn register_tier_route_resolver(resolver: TierRouteResolverFn) {
    let _ = TIER_ROUTE_RESOLVER.set(resolver);
}

/// Register Core's execution-targets catalog provider for `list_execution_targets`.
pub fn register_execution_targets_provider(provider: ExecutionTargetsProviderFn) {
    let _ = EXECUTION_TARGETS_PROVIDER.set(provider);
}

/// Discover available execution backends, configured model tiers, and saved callable experts.
pub fn list_execution_targets(store: &Store) -> Value {
    if let Some(provider) = EXECUTION_TARGETS_PROVIDER.get() {
        return provider(store);
    }
    let experts: Vec<Value> = store
        .list_module_records::<Value>("expert_peer")
        .unwrap_or_default()
        .into_iter()
        .filter(crate::subagents::is_callable_expert_record)
        .map(|v| {
            let id = v.get("id").and_then(Value::as_str).unwrap_or("");
            let name = v.get("name").and_then(Value::as_str).unwrap_or("");
            let role = v.get("role").and_then(Value::as_str).unwrap_or("specialist");
            json!({
                "id": id,
                "name": name,
                "role": role,
                "execution_backend": read_expert_backend(&v),
                "model_override": crate::subagents::expert_model_override(&v),
                "reasoning_effort": crate::subagents::expert_reasoning_effort(&v),
            })
        })
        .collect();
    json!({
        "backends": [
            {
                "id": "nola",
                "name": "Nola",
                "available": true,
                "kind": "native",
            }
        ],
        "experts": experts,
        "tiers": ["inherit", "fast", "balanced", "strong"],
    })
}

/// Extract the canonical execution backend ID from a saved expert record (defaults to `"nola"`).
pub fn read_expert_backend(raw: &Value) -> String {
    let raw_backend = raw
        .pointer("/defaults/expertExecutor/backend")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            raw.get("execution_backend")
                .or_else(|| raw.get("executionBackend"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    match raw_backend {
        Some(b) if b.eq_ignore_ascii_case("nola") => "nola".to_string(),
        Some(b) => nola_types::ExternalAgentId::parse(b)
            .map(|id| id.as_str().to_string())
            .unwrap_or_else(|| b.to_string()),
        None => "nola".to_string(),
    }
}

fn external_runner() -> Option<&'static ScopedExternalExpertRunnerFn> {
    EXTERNAL_EXPERT_RUNNER.get()
}

/// Fully resolved execution target returned by `resolve_execution_target`.
pub struct ResolvedExecutionTarget {
    pub caller: Arc<dyn ModelCaller>,
    pub execution_backend: String,
    pub resolved_model: String,
    pub reasoning_effort: Option<String>,
}

fn build_external_expert_caller(
    owner: Option<(&Store, &str)>,
    ext: nola_types::ExternalAgentId,
    model: Option<String>,
    reasoning_effort: Option<String>,
    workspace: &std::path::Path,
    route: &mut ModelRouteConfig,
    network_allowed: bool,
) -> Result<Arc<dyn ModelCaller>, String> {
    if !network_allowed {
        return Err("network_denied".into());
    }
    let Some(runner) = external_runner().cloned() else {
        return Err(format!(
            "unsupported_expert_executor: external backend '{}' must run via Core external execution_backends, never Nola chat fallback",
            ext.as_str()
        ));
    };
    let clean_model = model
        .map(|m| m.trim().to_string())
        .filter(|m| !m.is_empty());
    route.model = clean_model
        .clone()
        .unwrap_or_else(|| ext.as_str().to_string());
    route.connection_id = ext.as_str().to_string();
    route.reasoning_effort = reasoning_effort;
    route.capabilities = ModelCapabilities::default();
    Ok(Arc::new(ExternalAgentExecutor {
        owner: owner.map(|(store, id)| (store.clone(), id.to_owned())),
        backend: ext.as_str().to_string(),
        model: clean_model,
        workspace: workspace.to_path_buf(),
        runner,
    }))
}

#[derive(Deserialize)]
struct Binding {
    backend: String,
    model: Option<String>,
    model_provider: Option<String>,
}

/// Unified 5-tier execution target resolver shared across `spawn_agent`, `delegate_expert`,
/// and room/peer expert invocations.
///
/// Precedence:
/// 1. Backend selection: `call_spec.execution_backend` (`"inherit"` falls through; `"nola"` forces
///    Nola native even when an expert has an external binding) > expert binding / `execution_backend` > `"nola"`.
///    External backends are strictly isolated and NEVER fall back to Nola's chat model.
/// 2. Nola native model selection:
///    `call_spec.model` > `call_spec.model_tier` (when != `Inherit`) > `expert_model_override`
///    > `default_subagent_model` (when `is_ad_hoc_subagent` and no explicit model/tier/expert override)
///    > inherited parent `route`.
/// 3. Reasoning effort: `call_spec.reasoning_effort` > `expert_reasoning_effort` > `route.reasoning_effort`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_execution_target(
    parent: &Arc<dyn ModelCaller>,
    store: &Store,
    route: &mut ModelRouteConfig,
    call_spec: Option<&ExecutionTargetSpec>,
    expert_settings: Option<&Value>,
    expert_model_override: Option<&str>,
    expert_reasoning_effort: Option<&str>,
    workspace_root: &std::path::Path,
    network_allowed: bool,
    is_ad_hoc_subagent: bool,
) -> Result<ResolvedExecutionTarget, String> {
    resolve_execution_target_for_owner(None, parent, store, route, call_spec, expert_settings,
        expert_model_override, expert_reasoning_effort, workspace_root, network_allowed, is_ad_hoc_subagent)
}

#[allow(clippy::too_many_arguments)]
pub fn resolve_execution_target_for_owner(
    owner: Option<&str>,
    parent: &Arc<dyn ModelCaller>,
    store: &Store,
    route: &mut ModelRouteConfig,
    call_spec: Option<&ExecutionTargetSpec>,
    expert_settings: Option<&Value>,
    expert_model_override: Option<&str>,
    expert_reasoning_effort: Option<&str>,
    workspace_root: &std::path::Path,
    network_allowed: bool,
    is_ad_hoc_subagent: bool,
) -> Result<ResolvedExecutionTarget, String> {
    let call_backend = call_spec
        .and_then(|s| s.execution_backend.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("inherit"));
    let call_model = call_spec
        .and_then(|s| s.model.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let call_tier = call_spec.and_then(|s| s.model_tier);
    let call_reasoning = nola_llm::normalized_wire_reasoning_effort(
        call_spec.and_then(|s| s.reasoning_effort.as_deref()),
    );
    let expert_model = expert_model_override
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let expert_reasoning = nola_llm::normalized_wire_reasoning_effort(expert_reasoning_effort);

    let force_nola = call_backend.is_some_and(|b| b.eq_ignore_ascii_case("nola"));

    let parsed_binding: Option<Binding> = if force_nola {
        None
    } else if let Some(binding_val) = expert_settings
        .and_then(|s| s.pointer("/defaults/expertExecutor"))
        .filter(|v| !v.is_null())
    {
        Some(serde_json::from_value(binding_val.clone()).map_err(|e| e.to_string())?)
    } else {
        None
    };

    let expert_top_backend = if force_nola {
        None
    } else {
        expert_settings
            .and_then(|s| s.get("execution_backend").or_else(|| s.get("executionBackend")))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("nola"))
    };

    let selected_external_raw: Option<&str> = if force_nola {
        None
    } else if let Some(b) = call_backend {
        Some(b)
    } else if let Some(ref binding) = parsed_binding {
        let raw = binding.backend.trim();
        if raw.is_empty() {
            expert_top_backend
        } else if raw.eq_ignore_ascii_case("nola") {
            None
        } else {
            Some(raw)
        }
    } else {
        expert_top_backend
    };

    if let Some(raw_backend) = selected_external_raw {
        let Some(ext) = nola_types::ExternalAgentId::parse(raw_backend) else {
            return Err(format!("unsupported_expert_executor: {raw_backend}"));
        };
        if !network_allowed {
            return Err("network_denied".into());
        }
        let matching_binding = parsed_binding
            .as_ref()
            .filter(|b| nola_types::ExternalAgentId::parse(b.backend.trim()) == Some(ext));
        let binding_model = matching_binding
            .and_then(|b| b.model.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let eff_model = call_model
            .or(binding_model)
            .or(expert_model)
            .map(ToString::to_string);
        let eff_reasoning = call_reasoning
            .or(expert_reasoning)
            .map(ToString::to_string)
            .or_else(|| route.reasoning_effort.clone());

        let caller: Arc<dyn ModelCaller> = if external_runner().is_some() {
            build_external_expert_caller(
                owner.map(|id| (store, id)), ext,
                eff_model,
                eff_reasoning,
                workspace_root,
                route,
                network_allowed,
            )?
        } else if ext == nola_types::ExternalAgentId::Codex {
            let executor = CodexExecutor::new(Binding {
                backend: ext.as_str().to_string(),
                model: eff_model,
                model_provider: matching_binding.and_then(|b| b.model_provider.clone()),
            })?;
            route.model = executor.model.clone().unwrap_or_else(|| "codex".into());
            route.connection_id = "codex".into();
            route.reasoning_effort = eff_reasoning;
            route.capabilities = ModelCapabilities::default();
            Arc::new(executor)
        } else {
            return build_external_expert_caller(
                owner.map(|id| (store, id)), ext,
                eff_model,
                eff_reasoning,
                workspace_root,
                route,
                network_allowed,
            )
            .map(|caller| ResolvedExecutionTarget {
                caller,
                execution_backend: ext.as_str().to_string(),
                resolved_model: route.model.clone(),
                reasoning_effort: route.reasoning_effort.clone(),
            });
        };

        return Ok(ResolvedExecutionTarget {
            caller,
            execution_backend: ext.as_str().to_string(),
            resolved_model: route.model.clone(),
            reasoning_effort: route.reasoning_effort.clone(),
        });
    }

    // Nola native resolution (5-tier precedence):
    // 1. call_spec.model -> 2. call_spec.model_tier (!= Inherit) -> 3. expert_model_override
    // -> 4. default_subagent_model (ad-hoc only) -> 5. inherit parent route.
    if let Some(model) = call_model {
        *route = parent.expert_route(store, route, model)?;
    } else if let Some(tier) = call_tier.filter(|t| *t != ModelTier::Inherit) {
        if let Some(resolver) = TIER_ROUTE_RESOLVER.get() {
            if let Some(resolved_route) = resolver(store, route, Some(tier), is_ad_hoc_subagent)? {
                *route = resolved_route;
            }
        }
    } else if let Some(model) = expert_model {
        *route = parent.expert_route(store, route, model)?;
    } else if is_ad_hoc_subagent && call_tier.is_none() {
        if let Some(resolver) = TIER_ROUTE_RESOLVER.get() {
            if let Some(resolved_route) = resolver(store, route, None, true)? {
                *route = resolved_route;
            }
        }
    }

    if let Some(effort) = call_reasoning.or(expert_reasoning) {
        route.reasoning_effort = Some(effort.to_string());
        route.capabilities.reasoning = true;
    }

    Ok(ResolvedExecutionTarget {
        caller: Arc::clone(parent),
        execution_backend: "nola".to_string(),
        resolved_model: route.model.clone(),
        reasoning_effort: route.reasoning_effort.clone(),
    })
}

pub fn resolve(
    parent: &Arc<dyn ModelCaller>,
    store: &Store,
    route: &mut ModelRouteConfig,
    settings: Option<&Value>,
    selection: Option<&str>,
    workspace: &std::path::Path,
    network_allowed: bool,
) -> Result<Arc<dyn ModelCaller>, String> {
    let resolved = resolve_execution_target(
        parent,
        store,
        route,
        None,
        settings,
        selection,
        None,
        workspace,
        network_allowed,
        false,
    )?;
    Ok(resolved.caller)
}

fn resolve_codex_binary() -> std::path::PathBuf {
    let probe_dir = |dir: &std::path::Path| -> Option<PathBuf> {
        #[cfg(windows)]
        {
            for name in ["codex.exe", "codex.cmd", "codex.bat", "codex"] {
                let cand = dir.join(name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
            None
        }
        #[cfg(not(windows))]
        {
            let cand = dir.join("codex");
            cand.is_file().then_some(cand)
        }
    };
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if let Some(found) = probe_dir(&dir) {
                return found;
            }
        }
    }
    let home = std::env::var_os("NOLA_REAL_HOME")
        .or_else(|| std::env::var_os("HOME"))
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let mut extra_dirs: Vec<PathBuf> = Vec::new();
    #[cfg(not(windows))]
    {
        extra_dirs.push(std::path::PathBuf::from("/opt/homebrew/bin"));
        extra_dirs.push(std::path::PathBuf::from("/usr/local/bin"));
    }
    if let Some(h) = home {
        extra_dirs.push(h.join(".local").join("bin"));
        extra_dirs.push(h.join(".npm-global").join("bin"));
        extra_dirs.push(h.join(".bun").join("bin"));
        extra_dirs.push(h.join(".cargo").join("bin"));
    }
    #[cfg(windows)]
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        extra_dirs.push(std::path::PathBuf::from(appdata).join("npm"));
    }
    for dir in extra_dirs {
        if let Some(found) = probe_dir(&dir) {
            return found;
        }
    }
    std::path::PathBuf::from("codex")
}

struct CodexExecutor {
    model: Option<String>,
    provider: Option<String>,
    provider_config: Option<toml::Value>,
}

impl CodexExecutor {
    fn new(binding: Binding) -> Result<Self, String> {
        let home = std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .or_else(|| std::env::var_os("USERPROFILE"))
                    .map(|p| PathBuf::from(p).join(".codex"))
            });
        let config = match home.map(|p| std::fs::read_to_string(p.join("config.toml"))) {
            Some(Ok(raw)) => raw
                .parse::<toml::Table>()
                .map_err(|_| "invalid_codex_config".to_owned())?,
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => toml::Table::new(),
        };
        let value = |key: &str| {
            config
                .get(key)
                .and_then(toml::Value::as_str)
                .map(String::from)
        };
        let model = binding.model.or_else(|| value("model"));
        let provider = binding.model_provider.or_else(|| value("model_provider"));
        let mut provider_config = None;
        if let Some(id) = &provider {
            if id.is_empty()
                || !id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            {
                return Err("invalid_codex_provider".into());
            }
            if let Some(table) = config
                .get("model_providers")
                .and_then(|v| v.get(id))
                .and_then(toml::Value::as_table)
            {
                // Only project the transport settings. Credentials stay in the Host environment.
                let mut transport = toml::Table::new();
                for key in [
                    "name",
                    "base_url",
                    "wire_api",
                    "env_key",
                    "requires_openai_auth",
                    "env_http_headers",
                    "http_headers",
                    "query_params",
                ] {
                    if let Some(v) = table.get(key) {
                        transport.insert(key.into(), v.clone());
                    }
                }
                provider_config = Some(toml::Value::Table(transport));
            }
        }
        Ok(Self {
            model,
            provider,
            provider_config,
        })
    }

    fn run(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &CallParams,
    ) -> Result<NormalizedModelResponse, LlmError> {
        let mut active_route = route.clone();
        let mut input = req.clone();
        if let Some(check) = &params.before_send {
            check(&mut active_route, &mut input)?;
        }
        let input = PrivacyRedactor::sanitize_request_with_secrets(
            "https://external.invalid",
            &input,
            &[&active_route.api_key],
        );
        let dir = tempfile::tempdir()?;
        let schema = dir.path().join("reply.schema.json");
        std::fs::write(
            &schema,
            serde_json::to_vec(&json!({"type":"object","additionalProperties":false,
            "properties":{"action":{"type":"string","enum":["answer","tool"]},"text":{"type":"string"},
            "name":{"type":"string"},"arguments":{"type":"string"}},"required":["action","text","name","arguments"]}))?,
        )?;
        let mut stdin = tempfile::tempfile()?;
        writeln!(stdin, "You are the bound expert inside the Nola host. Answer the assignment in the supplied conversation. To use a tool, return action=tool, its exact Nola schema name, and arguments as a JSON object encoded in a string. The host will execute it and return its result. Verify exact numerical or execution results with an available Nola tool. If verification is unavailable, distinguish your estimate from observed output. For the final answer return action=answer with text. Use empty strings for unused fields. Use only the supplied conversation and Nola tools.")?;
        serde_json::to_writer(&mut stdin, &input)?;
        stdin.rewind()?;
        let result = dir.path().join("answer.json");
        let codex_bin = resolve_codex_binary();
        let mut cmd = Command::new(codex_bin);
        if let Some(real_home) = std::env::var_os("NOLA_REAL_HOME")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").and_then(|h| {
                    let s = h.to_string_lossy();
                    s.split_once("/Library/Application Support/Nola/")
                        .map(|(p, _)| std::path::PathBuf::from(p))
                        .filter(|p| !p.as_os_str().is_empty())
                })
            })
        {
            cmd.env("HOME", &real_home);
            for key in ["XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"] {
                if let Some(val) = std::env::var_os(key) {
                    if val
                        .to_string_lossy()
                        .contains("/Library/Application Support/Nola/")
                    {
                        cmd.env_remove(key);
                    }
                }
            }
        }
        let cwd = dir.path().join("work");
        std::fs::create_dir(&cwd)?;
        cmd.current_dir(cwd).args([
            "exec",
            "--ephemeral",
            "--skip-git-repo-check",
            "--ignore-rules",
            "-s",
            "read-only",
            "-c",
            "approval_policy=\"never\"",
            "-c",
            "web_search=\"disabled\"",
        ]);
        for feature in [
            "shell_tool",
            "unified_exec",
            "apps",
            "plugins",
            "hooks",
            "multi_agent",
            "browser_use",
            "computer_use",
            "code_mode",
            "skill_search",
        ] {
            cmd.args(["--disable", feature]);
        }
        // Store custom API transports privately. A base URL or static header can contain
        // credentials and must never appear in the process argument list.
        if let (Some(id), Some(provider)) = (&self.provider, &self.provider_config) {
            let home = dir.path().join("codex-home");
            std::fs::create_dir(&home)?;
            let mut providers = toml::Table::new();
            providers.insert(id.clone(), provider.clone());
            let mut config = toml::Table::new();
            config.insert("model_provider".into(), toml::Value::String(id.clone()));
            config.insert("model_providers".into(), toml::Value::Table(providers));
            std::fs::write(
                home.join("config.toml"),
                toml::to_string(&config)
                    .map_err(|_| LlmError::Wire("invalid_codex_config".into()))?,
            )?;
            cmd.env("CODEX_HOME", home);
        } else {
            cmd.arg("--ignore-user-config");
            if let Some(id) = &self.provider {
                cmd.arg("-c").arg(format!(
                    "model_provider={}",
                    toml::Value::String(id.clone())
                ));
            }
        }
        if let Some(model) = &self.model {
            cmd.arg("--model").arg(model);
        }
        nola_tools::process_util::configure_process_group(&mut cmd);
        if params
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return Err(LlmError::Cancelled);
        }
        let mut events = tempfile::tempfile()?;
        let mut child = cmd
            .arg("--json")
            .arg("--output-schema")
            .arg(schema)
            .arg("-o")
            .arg(&result)
            .arg("-")
            .stdin(stdin)
            .stdout(events.try_clone()?)
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| LlmError::Wire(format!("codex: {e}")))?;
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let cancelled = params
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(Ordering::Acquire));
            let oversized = events.metadata()?.len() > 8 * 1024 * 1024;
            if cancelled || oversized || start.elapsed() > Duration::from_secs(300) {
                #[cfg(unix)]
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                #[cfg(windows)]
                nola_tools::process_util::kill_windows_process_tree(child.id());
                let _ = child.kill();
                let _ = child.wait();
                return Err(if cancelled {
                    LlmError::Cancelled
                } else if oversized {
                    LlmError::Wire("codex_output_limit".into())
                } else {
                    LlmError::Wire("codex_timeout".into())
                });
            }
            std::thread::sleep(Duration::from_millis(40));
        };
        if !status.success() {
            // Return provider error codes without exposing raw prompts, headers or CLI logs.
            events.rewind()?;
            let code = BufReader::new(events.take(8 * 1024 * 1024))
                .lines()
                .map_while(Result::ok)
                .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
                .filter_map(|event| {
                    let message = event
                        .pointer("/error/message")
                        .or_else(|| event.get("message"))?
                        .as_str()?;
                    let payload: Value = serde_json::from_str(message).ok()?;
                    let code = payload.pointer("/error/code")?.as_str()?;
                    (code.len() <= 96
                        && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
                    .then(|| code.to_owned())
                })
                .last();
            return Err(LlmError::Wire(format!(
                "codex: {}",
                code.unwrap_or_else(|| status.to_string())
            )));
        }
        let mut buf = Vec::new();
        File::open(result)?
            .take(1024 * 1024 + 1)
            .read_to_end(&mut buf)?;
        if buf.len() > 1024 * 1024 {
            return Err(LlmError::Wire("codex_output_limit".into()));
        }
        let reply: Reply = serde_json::from_slice(&buf)?;
        let mut calls = Vec::new();
        let (content, stop_reason) = match reply.action.as_str() {
            "answer" if !reply.text.trim().is_empty() => (reply.text, ModelStopReason::Stop),
            "tool"
                if input
                    .prefix_stable_tools
                    .iter()
                    .any(|t| t.name == reply.name) =>
            {
                let args: Value = serde_json::from_str(&reply.arguments)?;
                if !args.is_object() {
                    return Err(LlmError::Wire("invalid_codex_tool_arguments".into()));
                }
                calls.push(ModelToolCall {
                    call_id: new_id(),
                    name: reply.name,
                    arguments: args,
                });
                (String::new(), ModelStopReason::ToolCalls)
            }
            _ => return Err(LlmError::Wire("invalid_codex_reply".into())),
        };
        events.rewind()?;
        let mut thread_id = None;
        let mut usage = TokenUsage::default();
        for line in BufReader::new(events.take(8 * 1024 * 1024)).lines() {
            let event: Value = serde_json::from_str(&line?)?;
            match event["type"].as_str() {
                Some("thread.started") => thread_id = event["thread_id"].as_str().map(String::from),
                Some("turn.completed") => {
                    let counts = &event["usage"];
                    usage.input_tokens = counts["input_tokens"].as_u64().unwrap_or_default();
                    usage.cache_read_tokens =
                        counts["cached_input_tokens"].as_u64().unwrap_or_default();
                    usage.cache_write_tokens = counts["cache_write_input_tokens"]
                        .as_u64()
                        .unwrap_or_default();
                    usage.output_tokens = counts["output_tokens"].as_u64().unwrap_or_default();
                    usage.reasoning_tokens = counts["reasoning_output_tokens"]
                        .as_u64()
                        .unwrap_or_default();
                    usage.usage_reported = counts["input_tokens"].is_u64();
                }
                _ => {}
            }
        }
        Ok(NormalizedModelResponse {
            response_id: thread_id,
            response_model: self.model.clone(),
            content,
            reasoning: None,
            tool_calls: calls,
            stop_reason,
            usage,
            continuation: None,
        })
    }
}

#[derive(Deserialize)]
struct Reply {
    action: String,
    text: String,
    name: String,
    arguments: String,
}

impl ModelCaller for CodexExecutor {
    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _: bool,
        _: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.run(route, req, &CallParams::default())
    }
    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &CallParams,
        _: bool,
        _: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.run(route, req, params)
    }
}

struct ExternalAgentExecutor {
    backend: String,
    model: Option<String>,
    workspace: PathBuf,
    runner: ScopedExternalExpertRunnerFn,
    owner: Option<(Store, String)>,
}

impl ExternalAgentExecutor {
    fn format_prompt(req: &StructuredModelRequest) -> String {
        let mut sections: Vec<String> = Vec::new();
        let system_text: String = req
            .frozen_system_prefix
            .iter()
            .map(|b| b.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        if !system_text.is_empty() {
            sections.push(format!("[Expert Instructions]\n{system_text}"));
        }
        let mut convo: Vec<String> = Vec::new();
        for msg in &req.history {
            match msg {
                nola_types::HistoryMessage::User { content, .. } => {
                    let text = content.trim();
                    if !text.is_empty() {
                        convo.push(format!("User: {text}"));
                    }
                }
                nola_types::HistoryMessage::Assistant { content, .. } => {
                    let text = content.trim();
                    if !text.is_empty() {
                        convo.push(format!("Assistant: {text}"));
                    }
                }
                nola_types::HistoryMessage::Tool {
                    tool_name, payload, ..
                } => {
                    let text = match payload {
                        nola_types::ToolModelPayload::Text(s) => s.trim(),
                        nola_types::ToolModelPayload::Structured { ui_summary, .. } => {
                            ui_summary.trim()
                        }
                    };
                    if !text.is_empty() {
                        convo.push(format!("Tool ({tool_name}): {text}"));
                    }
                }
            }
        }
        if !convo.is_empty() {
            if convo.len() == 1 && convo[0].starts_with("User: ") {
                sections.push(convo[0].trim_start_matches("User: ").to_string());
            } else {
                sections.push(convo.join("\n\n"));
            }
        }
        sections.join("\n\n")
    }

    fn run(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &CallParams,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let mut active_route = route.clone();
        let mut input = req.clone();
        if let Some(check) = &params.before_send {
            check(&mut active_route, &mut input)?;
        }
        let sanitized = PrivacyRedactor::sanitize_request_with_secrets(
            "https://external.invalid",
            &input,
            &[&active_route.api_key],
        );
        let prompt = Self::format_prompt(&sanitized);
        let workspace = if self.workspace.is_dir() {
            self.workspace.clone()
        } else {
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
        };
        let cancel = params
            .cancel
            .clone()
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
        let response = (self.runner)(
            self.owner.as_ref().map(|(store, id)| (store, id.as_str())),
            ExternalExpertTurnRequest {
                backend: self.backend.clone(),
                prompt,
                workspace,
                model: self.model.clone(),
                reasoning_effort: route.reasoning_effort.clone(),
                cancel,
            },
            on_delta,
        )
        .map_err(|e| {
            if e.eq_ignore_ascii_case("cancelled") {
                LlmError::Cancelled
            } else {
                LlmError::Wire(e)
            }
        })?;
        Ok(NormalizedModelResponse {
            response_id: None,
            response_model: response.model.or_else(|| self.model.clone()),
            content: response.final_text,
            reasoning: response.reasoning,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: response.usage,
            continuation: None,
        })
    }
}

impl ModelCaller for ExternalAgentExecutor {
    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.run(route, req, &CallParams::default(), on_delta)
    }

    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &CallParams,
        _: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.run(route, req, params, on_delta)
    }
}

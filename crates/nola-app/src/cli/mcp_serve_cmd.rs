// SPDX-License-Identifier: AGPL-3.0-only
//! Local MCP stdio server (`nola mcp-serve`) exposing Nola's product-level tools,
//! user-configured third-party/plugin MCP servers, browser bridge, multi-node
//! orchestration, image generation, and macOS Calendar/Reminders/Notes tools to
//! external CLI execution backends under Nola's unified workspace & permission boundaries.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_modules::ModulesSuite;
use nola_tools::{ToolContext, ToolRegistry};
use serde_json::{json, Value};

const SERVER_NAME: &str = "nola";
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

fn sanitize_mcp_schema(val: &mut Value) {
    match val {
        Value::Object(map) => {
            map.retain(|k, _| !k.starts_with("x-nola-"));
            for v in map.values_mut() {
                sanitize_mcp_schema(v);
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                sanitize_mcp_schema(v);
            }
        }
        _ => {}
    }
}

fn resolve_native_browser_host_fallback(suite: &ModulesSuite) -> Option<(String, Option<String>)> {
    let config_path = std::env::var("NOLA_NATIVE_BROWSER_CONFIG")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("NOLA_HOME")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(|h| PathBuf::from(h).join("native_browser_host.json"))
        })
        .or_else(|| {
            suite
                .user_home
                .as_ref()
                .map(|h| h.join(".nola").join("native_browser_host.json"))
        })
        .or_else(|| {
            nola_tools::RuntimeManager::real_user_home()
                .map(|h| h.join(".nola").join("native_browser_host.json"))
        });

    let file_json = config_path
        .as_deref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());

    let file_url = file_json
        .as_ref()
        .and_then(|v| v.get("server_url").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let file_token = file_json
        .as_ref()
        .and_then(|v| v.get("token").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let store_token = suite
        .store
        .get_kv("native_browser_token")
        .ok()
        .flatten()
        .and_then(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string));

    let token = file_token.or(store_token);
    if file_url.is_none() && token.is_none() {
        return None;
    }
    let server_url = file_url.unwrap_or_else(|| "http://127.0.0.1:5001".to_string());
    Some((server_url, token))
}

fn build_mcp_call_content(res: &nola_types::ToolExecutionResult) -> Vec<Value> {
    let raw_text = res.payload.to_model_string();
    let (redacted, _) = nola_llm::privacy::PrivacyRedactor::default()
        .redact_text_for_endpoint(&raw_text, "https://external.invalid", &[]);
    let mut content = vec![json!({
        "type": "text",
        "text": redacted,
    })];
    for att in &res.media {
        if !att.bytes_base64.trim().is_empty() && att.mime_type.starts_with("image/") {
            content.push(json!({
                "type": "image",
                "data": att.bytes_base64,
                "mimeType": att.mime_type,
            }));
        }
    }
    content
}

/// Run the stdio MCP JSON-RPC 2.0 server until stdin reaches EOF.
pub(super) fn handle_mcp_serve_cmd(
    suite: &Arc<ModulesSuite>,
    workspace: &Path,
    rest: &[String],
) -> Result<u8, String> {
    crate::execution_backends::ensure_external_expert_runner_registered();
    crate::execution_backends::hydrate_external_provider_env_policies(&suite.store);

    let mut conv_id: Option<&str> = None;
    let mut idx = 0;
    while idx < rest.len() {
        if rest[idx] == "--conversation" {
            conv_id = rest.get(idx + 1).map(String::as_str).map(str::trim).filter(|s| !s.is_empty());
            idx += 2;
        } else if let Some(val) = rest[idx].strip_prefix("--conversation=") {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                conv_id = Some(trimmed);
            }
            idx += 1;
        } else {
            idx += 1;
        }
    }

    let env_conv_id = std::env::var("NOLA_MCP_CONVERSATION_ID")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let effective_conv_id = conv_id.or(env_conv_id.as_deref());

    let cfg = crate::config::load_active_config(&suite.store);
    let turn_policy = crate::turn_context::resolve_turn_policy(&suite.store, &cfg, effective_conv_id, None, None);
    if let Err(reason) = crate::turn_context::ensure_external_agent_allowed(&turn_policy) {
        return Err(reason);
    }
    let conversation_scope = effective_conv_id.and_then(|cid| nola_store::conversation_access::scope(&suite.store, cid).ok());
    let plan_mode = effective_conv_id.is_some_and(|cid| nola_engine::planning::is_plan_mode(&suite.store, cid));
    let policy = crate::turn_context::hydrate_effective_policy(
        &suite.store,
        workspace,
        suite.user_home.as_deref(),
        &turn_policy,
        turn_policy.network_allowed,
        plan_mode,
    );

    let mut registry = ToolRegistry::default();
    // 1. Nola product modules & user-defined Custom Tools
    suite.register_tools(&mut registry);
    // 2. Nola browser bridge, web fetch/search, and desktop automation
    registry.register(Arc::new(nola_tools::browser::BrowserTool));
    registry.register(Arc::new(nola_tools::web::WebFetchTool));
    registry.register(Arc::new(nola_tools::web_search::WebSearchTool));
    registry.register(Arc::new(nola_tools::computer::ComputerTool));
    // 3. Multi-node orchestration, execution target discovery & image generation
    crate::orchestrator::tools::register_orchestration_tools(&mut registry, suite.store.clone());
    // This bridge has no authenticated source conversation to check grants against.
    registry.unregister("conversation_history");
    crate::register_media_generation_tools(&mut registry, Arc::new(suite.store.clone()), None);
    // 4. Native macOS Calendar, Reminders & Apple Notes tools
    crate::macos_productivity::register_macos_productivity_tools(&mut registry, &suite.store, false);
    // An independent MCP session has no source owner. A conversation-bound
    // external process can use only direct read tools with live cloud consent.
    let withheld: Vec<_> = registry.source_readers()
        .filter(|tool| conversation_scope.is_none() || !tool.spec().read_only)
        .map(|tool| tool.spec().schema.name).collect();
    for name in withheld { registry.unregister(&name); }
    // 5. User-configured third-party & plugin MCP servers (bounded 3s concurrent discovery, self-loop guarded)
    let _mcp_manager_guard = if turn_policy.network_allowed {
        let vault = crate::config::open_vault_for_store(&suite.store).ok();
        let mgr = Arc::new(nola_mcp::McpManager::new(vault));
        let startup_cancel = AtomicBool::new(false);
        let _ = crate::tool_catalog::register_mcp(
            suite,
            &mut registry,
            &mgr,
            Some(&startup_cancel),
            effective_conv_id.unwrap_or("external_mcp_bridge"),
            false,
        );
        Some(mgr)
    } else {
        None
    };

    let mut ctx = ToolContext::new(workspace);
    ctx.session_id = effective_conv_id.unwrap_or("external_mcp_bridge").to_string();
    ctx.network_allowed = turn_policy.network_allowed;
    ctx.interactive_user_input = false;
    ctx.permission_profile = turn_policy.effective_permission_profile;
    if let Some((url, tok)) = resolve_native_browser_host_fallback(suite) {
        ctx.browser.set_remote_native_browser_fallback(url, tok);
    }

    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {err}") }
                });
                write_json_line(&mut out, &resp)?;
                continue;
            }
        };

        // JSON-RPC notifications have no "id" field and expect no response.
        let Some(id) = req.get("id").cloned() else {
            continue;
        };
        let method = req.get("method").and_then(Value::as_str).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        let resp = match method {
            "initialize" => {
                let client_ver = params
                    .get("protocolVersion")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(DEFAULT_PROTOCOL_VERSION);
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": client_ver,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": SERVER_NAME,
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                })
            }
            "ping" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {}
            }),
            "tools/list" => {
                let tools: Vec<Value> = registry
                    .all_specs()
                    .into_iter()
                    .filter(|spec| {
                        registry.get(&spec.schema.name).is_some_and(|h| h.source_reader()
                            .is_none_or(|reader| reader.permits(&ctx.session_id, true, None)))
                        && conversation_scope.as_ref().is_none_or(|scope| {
                            (scope.bot.inherits_all() || registry.bot_allows(&spec.schema.name, &scope.bot))
                                && (scope.groups.is_empty()
                                    || !nola_types::conversation_access::spec_blocked(&scope.groups, spec))
                        })
                    })
                    .map(|spec| {
                        let mut input_schema = spec.schema.parameters;
                        sanitize_mcp_schema(&mut input_schema);
                        json!({
                            "name": spec.schema.name,
                            "description": spec.schema.description,
                            "inputSchema": input_schema,
                        })
                    })
                    .collect();
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "tools": tools }
                })
            }
            "tools/call" => {
                let tool_name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match registry.get(tool_name) {
                    Some(handler) => {
                        let spec = handler.spec();
                        let scope_blocked = conversation_scope.as_ref().is_some_and(|scope| {
                            (!scope.bot.inherits_all() && !registry.bot_allows(tool_name, &scope.bot))
                                || (!scope.groups.is_empty()
                                    && nola_types::conversation_access::spec_blocked(&scope.groups, &spec))
                        });
                        if scope_blocked || handler.source_reader().is_some_and(|r|
                            !r.permits(&ctx.session_id, true, None)) {
                            json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": format!("Denied by conversation/bot capability scope: '{tool_name}' is not enabled for this conversation") }],
                                    "isError": true
                                }
                            })
                        } else {
                        let decision = policy.evaluate(&spec, &arguments, workspace);
                        match decision.action {
                            nola_types::PermissionAction::Allow => {
                                let res = handler.execute(&ctx, arguments);
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "content": build_mcp_call_content(&res),
                                        "isError": res.is_error
                                    }
                                })
                            }
                            nola_types::PermissionAction::Deny => json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{ "type": "text", "text": format!("Denied by Nola permission policy: {}", decision.reason) }],
                                    "isError": true
                                }
                            }),
                            nola_types::PermissionAction::Ask => {
                                // Fail closed by default on Ask decisions (external MCP bridge has no interactive
                                // approval prompt). Only explicitly allowlisted Nola personal-productivity bridge
                                // tools may run automatically under default `workspace_auto` (never under `cautious`,
                                // `plan_mode`, or explicit `domain_policies`/user Ask rules).
                                let allowed_productivity_bridge = ctx.permission_profile
                                    == nola_types::PermissionProfile::WorkspaceAuto
                                    && !policy.plan_mode
                                    && decision.reason.starts_with("workspace_auto profile requires approval")
                                    && matches!(
                                        tool_name,
                                        "automation_manage"
                                            | "create_reminder"
                                            | "update_reminder"
                                            | "create_note"
                                            | "append_note"
                                            | "create_calendar_event"
                                    );
                                if allowed_productivity_bridge {
                                    let res = handler.execute(&ctx, arguments);
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "content": build_mcp_call_content(&res),
                                            "isError": res.is_error
                                        }
                                    })
                                } else {
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "content": [{ "type": "text", "text": format!("Approval required by Nola permission policy (external MCP bridge cannot auto-approve Ask actions): {}", decision.reason) }],
                                            "isError": true
                                        }
                                    })
                                }
                            }
                        }
                        }
                    }
                    None => json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {
                            "code": -32602,
                            "message": format!("Unknown Nola tool: '{tool_name}'")
                        }
                    }),
                }
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": format!("Method not found: '{method}'")
                }
            }),
        };

        write_json_line(&mut out, &resp)?;
    }

    Ok(0)
}

fn write_json_line<W: Write>(out: &mut W, value: &Value) -> Result<(), String> {
    let encoded = serde_json::to_string(value).map_err(|e| e.to_string())?;
    out.write_all(encoded.as_bytes()).map_err(|e| e.to_string())?;
    out.write_all(b"\n").map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
}

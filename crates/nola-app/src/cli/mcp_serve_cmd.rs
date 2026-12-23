// SPDX-License-Identifier: Apache-2.0
//! Local MCP stdio server (`nola mcp-serve`) exposing Nola's product-level tools
//! (automations, long-term memory, data sources, goals, messaging, skills) to
//! external CLI execution backends (Claude Code, Codex, OpenCode, Antigravity)
//! under Nola's unified workspace & permission boundaries.

use std::io::{self, BufRead, Write};
use std::path::Path;
use std::sync::Arc;

use nola_modules::ModulesSuite;
use nola_tools::{ToolContext, ToolRegistry};
use serde_json::{json, Value};

const SERVER_NAME: &str = "nola";
const DEFAULT_PROTOCOL_VERSION: &str = "2024-11-05";

/// Run the stdio MCP JSON-RPC 2.0 server until stdin reaches EOF.
pub(super) fn handle_mcp_serve_cmd(
    suite: &Arc<ModulesSuite>,
    workspace: &Path,
) -> Result<u8, String> {
    let mut registry = ToolRegistry::default();
    suite.register_tools(&mut registry);

    let cfg = crate::config::load_active_config(&suite.store);
    let turn_policy = crate::turn_context::resolve_turn_policy(&suite.store, &cfg, None, None, None);
    let policy = crate::turn_context::hydrate_effective_policy(
        &suite.store,
        workspace,
        suite.user_home.as_deref(),
        &turn_policy,
        turn_policy.network_allowed,
        false,
    );

    let mut ctx = ToolContext::new(workspace);
    ctx.session_id = "external_mcp_bridge".to_string();
    ctx.network_allowed = turn_policy.network_allowed;
    ctx.interactive_user_input = false;
    ctx.permission_profile = turn_policy.effective_permission_profile;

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
                    .map(|spec| {
                        json!({
                            "name": spec.schema.name,
                            "description": spec.schema.description,
                            "inputSchema": spec.schema.parameters,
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
                        let decision = policy.evaluate(&handler.spec(), &arguments, workspace);
                        match decision.action {
                            nola_types::PermissionAction::Allow => {
                                let res = handler.execute(&ctx, arguments);
                                let text = res.payload.to_model_string();
                                json!({
                                    "jsonrpc": "2.0",
                                    "id": id,
                                    "result": {
                                        "content": [{ "type": "text", "text": text }],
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
                                // Under cautious profile (or plan_mode), never auto-approve Ask decisions.
                                // Under workspace_auto / allow_all, product-level MCP bridge tools are
                                // explicitly opted in by the user's External Agent MCP Bridge setting,
                                // while explicit Deny rules and domain Deny policies still fail closed above.
                                if ctx.permission_profile == nola_types::PermissionProfile::Cautious {
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "content": [{ "type": "text", "text": format!("Approval required by Nola cautious permission policy (external MCP bridge cannot auto-approve): {}", decision.reason) }],
                                            "isError": true
                                        }
                                    })
                                } else {
                                    let res = handler.execute(&ctx, arguments);
                                    let text = res.payload.to_model_string();
                                    json!({
                                        "jsonrpc": "2.0",
                                        "id": id,
                                        "result": {
                                            "content": [{ "type": "text", "text": text }],
                                            "isError": res.is_error
                                        }
                                    })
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

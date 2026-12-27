// SPDX-License-Identifier: AGPL-3.0-only
use std::path::Path;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::Duration;

use nola_mcp::McpManager;
use nola_modules::{effective_mcp_servers, ModulesSuite};
use nola_tools::{ToolHandler, ToolRegistry};

pub(crate) fn local_mcp(
    suite: &ModulesSuite,
    registry: &mut ToolRegistry,
    db: &Path,
    session: &str,
) -> Vec<Arc<dyn ToolHandler>> {
    let vault = nola_store::Vault::open(crate::config::default_vault_path(db))
        .ok()
        .map(Arc::new);
    register_mcp(suite, registry, &Arc::new(McpManager::new(vault)), None, session, false)
}

/// Return the exact same handlers to the child factory, preserving the server discovery order.
pub(crate) fn register_mcp(
    suite: &ModulesSuite,
    registry: &mut ToolRegistry,
    manager: &Arc<McpManager>,
    streaming_cancel: Option<&AtomicBool>,
    session: &str,
    mobile: bool,
) -> Vec<Arc<dyn ToolHandler>> {
    let mut discovered = Vec::new();
    let Ok(limits) = nola_store::conversation_access::bot_capabilities(&suite.store, session) else {
        return discovered;
    };
    let skip_nola_self_bridge = session == "external_mcp_bridge";
    let enabled: Vec<_> = effective_mcp_servers(&suite.store, &suite.workspace_root)
        .unwrap_or_default()
        .into_iter()
        .filter(|server| server.enabled && limits.allows_mcp(&server.id))
        .filter(|server| !mobile || server.transport != nola_types::McpTransport::Stdio)
        .filter(|server| {
            if !skip_nola_self_bridge {
                return true;
            }
            let is_self_cmd = server.id.eq_ignore_ascii_case("nola")
                || server
                    .args
                    .last()
                    .map(String::as_str)
                    .is_some_and(|a| a == "mcp-serve");
            !is_self_cmd
        })
        .filter_map(|mut server| {
            nola_modules::local_models_plugins::bundle::resolve_server(&suite.store, &mut server, || crate::config::open_vault_for_store(&suite.store)).ok()?;
            Some(server)
        })
        .collect();
    if enabled.is_empty() {
        return discovered;
    }
    if streaming_cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
        return discovered;
    }
    let tool_batches: Vec<Option<Vec<Arc<dyn ToolHandler>>>> = if enabled.len() == 1 {
        let server = enabled.into_iter().next().unwrap();
        let tools = match streaming_cancel {
            Some(_) => manager.discover_tools_bounded(server, Duration::from_secs(3)),
            None => manager.discover_tools(&server).ok(),
        };
        vec![tools]
    } else {
        // Probe multiple enabled MCP servers concurrently so slow/unreachable servers
        // overlap within a single 3s budget instead of stalling turn startup by 3s * N.
        let bounded = streaming_cancel.is_some();
        std::thread::scope(|s| {
            let handles: Vec<_> = enabled
                .into_iter()
                .map(|server| {
                    let mgr = Arc::clone(manager);
                    s.spawn(move || {
                        if bounded {
                            mgr.discover_tools_bounded(server, Duration::from_secs(3))
                        } else {
                            mgr.discover_tools(&server).ok()
                        }
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().ok().flatten())
                .collect()
        })
    };
    for tools in tool_batches.into_iter().flatten() {
        for tool in tools {
            registry.register(Arc::clone(&tool));
            discovered.push(tool);
        }
    }
    discovered
}

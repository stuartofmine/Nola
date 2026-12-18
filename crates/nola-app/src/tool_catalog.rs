// SPDX-License-Identifier: Apache-2.0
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
) -> Vec<Arc<dyn ToolHandler>> {
    let vault = nola_store::Vault::open(crate::config::default_vault_path(db))
        .ok()
        .map(Arc::new);
    register_mcp(suite, registry, &Arc::new(McpManager::new(vault)), None)
}

/// Return the exact same handlers to the child factory, preserving the server discovery order.
pub(crate) fn register_mcp(
    suite: &ModulesSuite,
    registry: &mut ToolRegistry,
    manager: &Arc<McpManager>,
    streaming_cancel: Option<&AtomicBool>,
) -> Vec<Arc<dyn ToolHandler>> {
    let mut discovered = Vec::new();
    let enabled: Vec<_> = effective_mcp_servers(&suite.store, &suite.workspace_root)
        .unwrap_or_default()
        .into_iter()
        .filter(|server| server.enabled)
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

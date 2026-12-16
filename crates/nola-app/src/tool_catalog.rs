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
    let servers = effective_mcp_servers(&suite.store, &suite.workspace_root).unwrap_or_default();
    for server in servers.into_iter().filter(|server| server.enabled) {
        let tools = match streaming_cancel {
            Some(cancel) if cancel.load(Ordering::SeqCst) => break,
            Some(_) => manager.discover_tools_bounded(server, Duration::from_secs(3)),
            None => manager.discover_tools(&server).ok(),
        };
        if let Some(tools) = tools {
            for tool in tools {
                registry.register(Arc::clone(&tool));
                discovered.push(tool);
            }
        }
    }
    discovered
}

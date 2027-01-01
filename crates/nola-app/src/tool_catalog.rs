// SPDX-License-Identifier: AGPL-3.0-only
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use nola_modules::ModulesSuite;
use nola_tools::{ToolHandler, ToolRegistry};

pub(crate) fn local_mcp(
    suite: &ModulesSuite,
    registry: &mut ToolRegistry,
    session: &str,
) -> Vec<Arc<dyn ToolHandler>> {
    register_mcp(suite, registry, None, session, false)
}

/// The first turn after a start waits this long for a server that worked last time. A program
/// that starts with `npx` needs a few seconds, and a turn without its tools gives a wrong answer.
const KNOWN_WAIT: Duration = Duration::from_secs(10);
/// A server that failed last time, or is new, does not hold up the turn. Its state is recorded when it answers.
const UNKNOWN_WAIT: Duration = Duration::from_secs(3);
/// A terminal command has no next turn.
const ONCE_WAIT: Duration = Duration::from_secs(40);

/// Return the exact same handlers to the child factory, preserving the server discovery order.
pub(crate) fn register_mcp(
    suite: &ModulesSuite,
    registry: &mut ToolRegistry,
    streaming_cancel: Option<&AtomicBool>,
    session: &str,
    mobile: bool,
) -> Vec<Arc<dyn ToolHandler>> {
    let mut discovered = Vec::new();
    let Ok(limits) = nola_store::conversation_access::bot_capabilities(&suite.store, session) else {
        return discovered;
    };
    let skip_nola_self_bridge = session == "external_mcp_bridge";
    let enabled = crate::mcp_control::servers_to_run(&suite.store, &suite.workspace_root).into_iter()
        .filter(|server| limits.allows_mcp(&server.id))
        .filter(|server| !mobile || server.transport != nola_types::McpTransport::Stdio)
        .filter(|server| !skip_nola_self_bridge || !(server.id.eq_ignore_ascii_case("nola") || server.args.iter().any(|a| a == "mcp-serve")));
    if streaming_cancel.is_some_and(|c| c.load(Ordering::SeqCst)) { return discovered; }
    let manager = crate::mcp_control::manager(&suite.store);
    let start = Instant::now();
    // All servers are asked at once, so several slow ones cost no more than one.
    let asked: Vec<_> = enabled.map(|server| {
        let worked = suite.store.get_kv(&nola_store::db::mcp_status_key(&server.id)).ok().flatten()
            .is_some_and(|state| state["availability"] == "available");
        let wait = if streaming_cancel.is_none() { ONCE_WAIT } else if worked { KNOWN_WAIT } else { UNKNOWN_WAIT };
        (manager.discover(server), wait)
    }).collect();
    for (answer, wait) in asked {
        loop {
            let left = wait.saturating_sub(start.elapsed());
            match answer.recv_timeout(left.min(Duration::from_millis(100))) {
                Ok(tools) => {
                    for tool in tools {
                        registry.register(Arc::clone(&tool));
                        discovered.push(tool);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if !left.is_zero() && !streaming_cancel.is_some_and(|c| c.load(Ordering::SeqCst)) => continue,
                Err(_) => {}
            }
            break;
        }
    }
    discovered
}

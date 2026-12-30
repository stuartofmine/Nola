// SPDX-License-Identifier: AGPL-3.0-only
//! Unified Nola v2 Application layer: CLI, TUI, WebHost, UDS Daemon, and C-ABI FFI.

mod agent_permissions;
mod auxiliary;
mod bot_conversation;
pub mod cli;
pub mod config;
mod product_settings;
mod change_feed;
mod change_list;
mod context_preparation;
mod continuity;
mod conversation_goals;
mod conversation_model;
mod conversation_resources;
pub mod core_agent_turn;
pub mod core_llm_bridge;
pub mod daemon;
mod execution_backends;
pub mod external_pty;
pub mod ffi;
pub mod image_gen_tool;
pub(crate) mod json_args;
pub mod lan_discovery;
mod live_chats;
mod macos_productivity;
pub mod model_catalog;
pub mod model_control;
pub(crate) mod model_import;
pub mod orchestrator;
mod approval_words;
mod automation_definition;
mod automation_schedule;
pub mod relay;
pub mod remote_host_client;
mod reasons;
mod reply_order;
pub mod runtime_state;
pub mod security_policy;
pub mod slash_commands;
mod tool_catalog;
mod mcp_control;
mod memory_control;
pub mod tui;
mod turn_attachments;
pub mod turn_context;
pub(crate) mod updater_control;
pub mod verify_runtime;
pub mod video_gen_tool;
pub mod web_api;
pub mod web_server;
pub mod worktree_fanout;

pub(crate) use nola_modules::source_access::source_policy_gate;

pub(crate) fn set_conversation_source(
    store: &nola_store::Store, suite: &nola_modules::ModulesSuite, conversation: &str, source: &str, enabled: bool,
) -> Result<(), (&'static str, String)> {
    crate::daemon::dispatch_command(store, suite, "data_source", &serde_json::json!({
        "command":{"type":"set_conversation_override","conversation_id":conversation,"source_id":source,"enabled":enabled}
    })).map(|_| ())
}

pub(crate) fn check_source_delivery(
    store: &nola_store::Store, conversation: &str, source: &str, cloud: bool,
) -> Result<bool, nola_store::StoreError> {
    nola_modules::source_access::conversation_source_allowed(store, conversation, source, cloud)
        .map_err(|(_, message)| nola_store::StoreError::Other(message))
}

/// Process-wide authoritative Rust conversation, tool & interaction state machine shared
/// across Daemon UDS, WebHost HTTP/SSE, FFI/JNI, and CLI/TUI.
pub fn shared_conversation_runtime() -> std::sync::Arc<nola_engine::ConversationRuntime> {
    static RUNTIME: std::sync::OnceLock<std::sync::Arc<nola_engine::ConversationRuntime>> =
        std::sync::OnceLock::new();
    std::sync::Arc::clone(
        RUNTIME.get_or_init(|| {
            let runtime = nola_engine::ConversationRuntime::new();
            live_chats::follow(&runtime.interactions());
            std::sync::Arc::new(runtime)
        }),
    )
}

pub(crate) fn register_media_generation_tools(
    registry: &mut nola_tools::ToolRegistry,
    store: std::sync::Arc<nola_store::Store>,
    store_dir: Option<std::path::PathBuf>,
) {
    let mut img = crate::image_gen_tool::ImageGenerationTool::new(std::sync::Arc::clone(&store));
    let mut vid = crate::video_gen_tool::VideoGenerationTool::new(store);
    if let Some(dir) = store_dir {
        img = img.with_store_dir(dir.clone());
        vid = vid.with_store_dir(dir);
    }
    registry.register(std::sync::Arc::new(img));
    registry.register(std::sync::Arc::new(vid));
}

/// Build a `SubagentToolFactory` that equips every spawned child subagent/expert with
/// built-in tools, workspace-scoped `ModulesSuite` tools (memory, skills, goals, data sources,
/// rooms, etc.), and already-discovered MCP tools. Cluster tools (`agent_message`,
/// `cluster_blackboard`) and depth-bounded nested spawning (`spawn_agent`, `task_control`)
/// are attached per-child by `SubagentManager` according to each child's `cluster_id` and `depth`.
pub(crate) fn build_subagent_tool_factory(
    suite: &std::sync::Arc<nola_modules::ModulesSuite>,
    mcp_tools: Vec<std::sync::Arc<dyn nola_tools::ToolHandler>>,
    active_toolsets: Vec<String>,
) -> nola_engine::SubagentToolFactory {
    let store = suite.store.clone();
    let user_home = suite.user_home.clone();
    let shared_mcp_tools = std::sync::Arc::new(mcp_tools);
    std::sync::Arc::new(move |child_workspace: &std::path::Path| {
        let child_suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
            store.clone(),
            child_workspace.to_path_buf(),
            user_home.clone(),
        ));
        let mut reg = child_suite.tool_registry();
        register_media_generation_tools(&mut reg, std::sync::Arc::new(store.clone()), None);
        // Ensure cluster tools are always registered fresh with the child's own cluster_id & task_id.
        reg.unregister("agent_message");
        reg.unregister("cluster_blackboard");
        for tool in shared_mcp_tools.iter() {
            reg.register(std::sync::Arc::clone(tool));
        }
        nola_modules::custom_tools::apply_active_toolsets(&store, &mut reg, &active_toolsets);
        reg
    })
}

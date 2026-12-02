# MOD-10 · Goals, tasks and experts

[简体中文](README.md) · English · [Architecture](../../README.en.md)

An expert template supplies a role prompt, useful tools, Skills and model settings. Dispatch binds the member revision and parent context. The worker starts after durable Task admission. The parent consumes the terminal receipt. Room and participant records remain part of the implementation.

## Runtime behavior

The user addresses the main agent. An inline @ mention identifies an expert and the main agent can submit a Task when needed. Experts and temporary subagents share execution, cancellation, recovery and result delivery. Each expert keeps its child conversation under the same main conversation. The main agent handles clarification.

The standalone `list_experts` tool returns callable experts and their stable IDs. Both `delegate_expert` and `spawn_agent` with an expert selection resolve an exact ID first. A display name must identify a single expert. A saved `defaults.expertReasoningEffort` applies to the child request. With automatic selection the child inherits the parent route’s reasoning preference.

Web and Windows composers send selected expert IDs with `expert_dispatch: "main_agent"`. Core checks that the experts are still callable before admitting the message. The main agent delegates and synthesizes the results. Existing clients that omit this field retain the room event protocol.

The management page, Host commands and model tool share one save transaction for the expert record and directory revision. A stale `expected_agent_revision` or `expected_directory_revision` returns `revision_conflict`. Reread the directory before reapplying the edit. A rename preserves availability, tool scope and reasoning settings.

## Failure and verification

Test two turns with the same expert, edit and resend across an expert turn, cancellation and reconnect. Core rejects recursive dispatch from an expert. A timed-out wait leaves the Task available for later inspection.

## Implementation

- [nola-application/src/goal_execution.rs](../../../../crates/nola-modules/src/goals_sops.rs)
- [src/agent_room/submission.rs](../../../../crates/nola-modules/src/rooms_peers.rs)
- [nola-mobile-bindings/src/child_pump.rs](../../../../crates/nola-engine/src/subagents.rs)
- [nola-application/src/main_expert_selection.rs](../../../../crates/nola-modules/src/rooms_peers.rs)
- [nola-application/src/expert_peer_task.rs](../../../../crates/nola-modules/src/rooms_peers.rs)

## Detailed references

[Agent Thread Architecture](AGENT_THREAD_ARCHITECTURE.md) · [Delegated Agent Host Contract](DELEGATED_AGENT_HOST_CONTRACT.md) · [Expert Subagent Execution](EXPERT_SUBAGENT_EXECUTION.en.md) · [Goals And Tasks](GOALS_AND_TASKS.md) · [Goal Long Horizon Architecture](GOAL_LONG_HORIZON_ARCHITECTURE.md) · [Room Dispatch](ROOM_DISPATCH.md)

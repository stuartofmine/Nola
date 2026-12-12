# MOD-07 · Permissions and platform capabilities

[简体中文](README.md) · English · [Architecture](../../README.en.md)

Core evaluates allow, ask or deny under the cautious or allow_all application policy. Application persists requests and decisions. Platform adapters obtain OS permission. Pairing, model selection and enabling an extension establish separate facts.

## Runtime behavior

Approval binds the concrete call, resource, scope and policy in force. Resolve an OS denial on the device performing the operation. After a policy change, reconcile the outstanding request against its identity and the new policy.

“Allow once” expires after the current tool call. “Allow for conversation” applies to the same tool and target within that conversation. Earlier v2 session records can lack the chosen scope. On upgrade, Nola asks again when it encounters such a record. The original records are preserved and the SQLite format stays at version 2.

When iOS or Android connects directly to a model, Core assigns each approval a unique request ID and sends its conversation, run ID, available scope, redacted target and expiry time. The client offers conversation access only when Core permits it. These grants stay in memory and expire when the process ends. Each approval waits up to five minutes. Cancelled, expired and repeated responses cannot authorize another operation. The operating system handles device permissions separately.

## Failure and verification

Test a denied permission, a revoked grant, an obsolete approval and a tool unavailable on the executing Host. Show the user which resource was affected and where they can act. A UI control cannot grant a system privilege.

## Implementation

- [agent/runtime/permission_policy.rs](../../../../crates/nola-engine/src/policy.rs)
- [nola-store/src/permission_source.rs](../../../../crates/nola-engine/src/policy.rs)
- [src/tools/platform_catalog_contract_tests.rs](../../../../crates/nola-tools/src/tests.rs)

## Detailed references

[Git Inspection Authority](GIT_INSPECTION_AUTHORITY.md) · [Language Service](LANGUAGE_SERVICE.md) · [Permission Boundary Contract](PERMISSION_BOUNDARY_CONTRACT.md) · [Permission Closure](PERMISSION_CLOSURE.md) · [Remote Host Tool Plan](REMOTE_HOST_TOOL_PLAN.md) · [Terminal Session](TERMINAL_SESSION.md)

### Data and tool access in a mobile conversation

Conversation access is available inside the chat. Source settings control which data can be added to future requests. Tool settings cover web search and page retrieval, memory, files, clipboard, location, and calendar. Confirmation preferences are separate. An enabled tool still requires device authorization, an available handler, and model support. Changes cannot recall content already delivered to a provider.

Device clients read effective restrictions with `get_conversation_access` and change one tool group with `set_conversation_access`. Drafts with stable IDs can save choices before the first message. Each main conversation has its own settings. Delegated experts inherit their parent’s restrictions. Core filters tool schemas at model delivery and checks queued tool requests before their first delivery to the device. Revoking web access while a model is generating therefore covers the resulting search call. Context preparation applies source selections. At model delivery Core checks tagged references against the conversation and the destination again. Paired hosts enforce their own access controls, and the client should identify which device a setting affects.

iOS and Android read the allowed and selectable system sources with `get_conversation_system_sources` and change one selection with `set_conversation_system_source`. Core returns the conversation configuration revision for that operation. The device presents the OS authorization dialog and reads the samples. Registered sources use `data_source.resolve_for_conversation` and `data_source.set_conversation_override`. Clients carry each source ID with its content so the Core instance executing the turn can recheck access before delivery.

A source enabled during a conversation becomes eligible when preparing the next message. Revoking it prevents fresh source attachments. Previously saved messages, quotations and tool results remain part of the conversation history.

The source access policy takes precedence over the default-enabled flag on older records. An opt-in source requires an explicit selection in this conversation, and a blocked source is always excluded. The device sends the references selected and prepared for the current turn. Acceptance checks use synthetic markers in the actual provider input and compare a second conversation that has not selected the source.

#### Ownership during a conversation run

| Decision | Owner |
|---|---|
| Draft identity, run ownership, and expert parentage | Rust persists ownership and rejects responses submitted against a different conversation |
| Restricted tools and kinds of context | Rust reads the conversation and its ancestors in one database snapshot and projects `blocked_tools` and `blocked_context_kinds`. A mutation returns the result of its own transaction |
| Eligibility of a selected source for a model request | Core rechecks the registered source ID, authorization and cloud destination at delivery, including requests queued before revocation |
| OS location permission, file pickers, and device effects | Native clients report OS state, present platform interactions, and execute permitted calls |

Budgeted references retain `context_kind` and, where available, `context_source_id` on the local wire. Provider adapters encode the message role, content, and tool calls. Ordinary user-authored text keeps its conversation message semantics.

`nola-types` defines the tool groups. `nola-store` persists conversation ownership and parentage. `nola-modules` evaluates source selection and cloud disclosure. `nola-engine` applies the results to Host and CLI model and tool calls, and `nola-app` exposes the same rules to mobile clients. Model-initiated document search resolves the permitted source IDs before querying FTS. Process sandboxing, external MCP services, and OS grants have separate permission boundaries.

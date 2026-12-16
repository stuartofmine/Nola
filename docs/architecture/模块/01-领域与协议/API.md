# Current Nola API

Local and paired clients use the Rust Host HTTP interface or the Application Service / embedded command boundary.

| Boundary | Source / purpose | Reference |
| --- | --- | --- |
| Rust Host HTTP | `crates/nola-app/src/web_server.rs`; local Web, paired clients, model management and Run observation | [Runtime contracts](CURRENT_RUNTIME_INTERFACES.md), [route catalog](INTERFACE_CATALOG.md#rust-host-固定路由) |
| Core Application | `ApplicationCommand`, called through the existing Service or embedded port | [Command tags and types](INTERFACE_CATALOG.md#application-顶层命令-tag), [Application port](../03-Application与事务/APPLICATION_PORT_CONTRACT.md) |

Paired routes use their existing Bearer authentication and encrypted JSON envelope. Local Web sessions, webhook signatures and administrative credentials are separate authentication scopes; consult each linked handler. A successful transport response is not proof of a configuration commit, completed inference or stopped external operation.

A2UI v0.9.1, Service protocol, native C ABI, HTTP v2 and DTO protocol versions are independent. Preserve exact wire keys, original identities, CAS conditions and record digests. Stream disconnection detaches observation; explicit business cancellation requires its durable command and canonical confirmation. Unknown outcomes must not be retried with a new operation identity.

## Editing the Web model catalog

Read `GET /api/model-profiles` before editing. Send the full editable endpoint list to `POST /api/model-profiles/catalog/replace` with an `expectedRevisions` map of every original editable profile ID to its revision, including deleted profiles. Only include profiles with provider `openai-compatible` and no `connectionId`. Keep disabled models in the list. Core commits the catalog and active configuration together. On HTTP 409, retain the draft, fetch the latest catalog and reconcile the changes before saving again.

This replaces the development-only per-endpoint `/configuration` route. To replace or clear a credential, read `GET /api/model-endpoints/{id}/credential` and POST to that path with the returned `baseURL`, `wireProtocol`, `credentialRevision` and `expectedRevisions`. Use `action=replace` with a nonempty `secret`, or `action=clear` without a secret. The old unconditional DELETE route is removed.

The catalog is extracted from actual source declarations and points to request/response types. It does not claim full end-to-end coverage or enumerate dynamic Rust paths as fixed routes. See the [Chinese API guide](API.zh-CN.md) for the detailed contract index.

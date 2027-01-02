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

## Turning models on and off

`POST /api/model-profiles/availability` switches models. It counts at once in every client, without saving the catalog. Native clients send the same body as the `model` command `set_availability`.

| Field | Meaning |
| --- | --- |
| `connection_id` | The connection. Without `model_ids` the whole connection is meant |
| `model_ids` | The models to switch, as `model` or `protocol:model` |
| `profile_id` | In place of the two fields above. Phones use it to switch one model, also one that exists only on that device and has no connection |
| `enabled` | The wanted state. Required |
| `default_model_id`, `default_pinned`, `default_profile` | Only for undo: also bring back the default model that was replaced |

`notice` in the answer is what the person should hear about, or `null`. Its `text` is a key of `shared/localization/model-choice.json` (`defaultMoved`, `defaultNone`, `turnedOff`), with a `name` or a `count`. `undo` is a command that a client can send back unchanged. It restores only the models that this press changed. When the default model goes off, Core first tries the next model of the same connection.

`model` / `list_profiles` lists usable models only. With `include_off: true` it also lists the models that a person turned off and that their connection still offers, with `enabled: false`. Only a page with the switches needs them.

In both lists, `only_media: true` marks a model that only makes pictures or videos. It stays on the page with the switches and is not offered for a chat. Core decides this and never makes such a model the default.

`POST /api/model-connections` also accepts `save_connection` and `delete_connection`, on the same records as the desktop apps. Refreshing a model list answers with `added`, the newly found models. An endpoint in the catalog may carry `apiKey` or `clearApiKey: true`, and a model may carry `contextWindow`.

## Choosing a Bot beside the message field

`GET /api/bots?in_composer=1` (command `bots_list` with `in_composer: true`) lists the Bots offered next to the models: enabled ones whose `show_in_composer` is not `false`. Older records without the field count as `true`.

`submit_ui_interaction` with a `submission_id` stores a click in an interface. If the click sends a message, the message waits in the queue of Core together with what the person has filled in. Start the turn with `run_id` equal to that `submission_id` and `user_message_id` equal to `ui:<submission_id>:user`. Core then takes the message out of the queue in the same transaction and gives the model both parts. The chat shows only the message. A click marked `local` changes only the interface and starts nothing.

The command `conversation_choose_bot` takes `bot_id` (`null` for no Bot) and an optional `conversation_id`, and answers `{conversation_id, created, bot_id}`. A conversation without messages changes its partner in place. One with messages stays as it is, and Core opens a new conversation for the Bot. With `move_draft: true` the unsent draft moves there.

The catalog is extracted from actual source declarations and points to request/response types. It does not claim full end-to-end coverage or enumerate dynamic Rust paths as fixed routes. See the [Chinese API guide](API.zh-CN.md) for the detailed contract index.

# 当前接口源码索引

2026-12-30 按工作树核对固定路由，并从命令契约重新生成顶层命令表。本索引是导航，不是执行授权、API 稳定性或运行验收证明。固定路由元组与顶层 command tag 是不同统计口径；原生 ABI 和子命令还需阅读相应类型。

Local Rust Host method/path tuples and Application command tags are indexed below. Some literal paths are suffixes within a scoped handler. Consult the enclosing dispatch and authentication checks. [English API guide](API.md)

## Rust Host 固定路由

来源：`apps/cli/src/web_parts/routes.rs` 中字面量 `(&Method, path)` 分支。早期 if/matches! 分派、动态 suffix、已配对移动加密 payload 与其他 handler 分流不包含在这个固定元组清单里；不能把“未列出”解释为接口不存在。认证与方法限制以实际分支及 handler 为准。

| 方法 | 路径 | 源码 |
| --- | --- | --- |
| GET | `/api/health` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/health` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/models` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/models` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/model-profiles` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/model-profiles` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/model-profiles` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/model-profiles/catalog/replace` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/me` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/me` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/agent/skill-settings-review` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/agent/skill-settings-review` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/agent/settings` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/agent/settings` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/assistant/memory-default` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/assistant/memory-default` | [route](../../../../crates/nola-app/src/web_server.rs) |
| PUT | `/api/assistant/memory-default` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/agent/settings` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/messaging-channel-worker` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/messaging-channel-worker` | [route](../../../../crates/nola-app/src/web_server.rs) |
| PUT | `/api/messaging-channel-worker` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/messaging-channels` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/messaging-channels` | [route](../../../../crates/nola-app/src/web_server.rs) |
| PUT | `/api/messaging-channels` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/agent/permission_rules` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/agent/permission_rules` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/agent/permission_rules` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/agent/tools` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/agent/tools` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/native-browser/status` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/native-browser/status` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/native-browser/command` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/native-browser/host/poll` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/native-browser/host/result` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/login` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/web-handoff` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/web/session` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/web/session` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/web/login` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/web/logout` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/transport/tailcat` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/mobile/me` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/mobile/me` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/mobile/agent/settings` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/mobile/agent/settings` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/agent/tool-plan/prepare` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/agent/tool-plan/read` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/agent/tool-plan/prepare` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/agent/tool-plan/read` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/attachments/parse` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/auxiliary/prepare` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/agent-rooms` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/auxiliary/invoke` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/auxiliary/admit` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/auxiliary/inspect` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/auxiliary/cancel` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/chat/agent/v2/goal` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/mobile/chat/agent/v2/device-tool` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/scheduled-actions` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/scheduled-actions` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/scheduled-actions` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/automation-skills` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/automation-skills` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/activity` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/activity/detail` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/results` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/results` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/documents/search` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/documents/search` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/workspace/today` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/workspace/today` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/home` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/home` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/memory` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/memory` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/memory` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/data-sources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/data-sources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `/api/data-sources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/api/data-sources/usage` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/api/data-sources/usage` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/favicon.ico` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/favicon.ico` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `test` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `queued-input` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `queued-input` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `queued-input/cancel` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `ui-surface-changes` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `ui-surface-preview` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `ui-surface-revision` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `ui-interactions` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `ui-surfaces` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `ui-surfaces` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `edited-expert-resend` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `edited-expert-resend` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `edited-resend` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `edited-resend` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `workspace-review` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `workspace-review` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `context-usage` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `context-usage` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `configuration` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `configuration` | [route](../../../../crates/nola-app/src/web_server.rs) |
| PATCH | `configuration` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `messages` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `messages` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `admit-user-message` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `browser` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `browser` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `browser/switch-page` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `resources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `resources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `resources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `truncate` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `branch` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `historical-part` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `historical-part` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `export` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `export` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `context` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `context` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `recall` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `recall` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `goal` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `goal` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `user-input-waits` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `user-input-waits` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `user-input-waits/respond` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `plan` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `plan` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `goal` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `traces` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `traces` | [route](../../../../crates/nola-app/src/web_server.rs) |
| PATCH | `session-memory` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `session-memory` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `session-memory` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `compact` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `memory/search` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `memory/search` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `approve-script` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `run-now` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/models` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/models` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/data-sources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/data-sources` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/settings` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/settings` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/scheduled-actions` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/scheduled-actions` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/workspace-review` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/workspace-review` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/conversations` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/conversations` | [route](../../../../crates/nola-app/src/web_server.rs) |
| GET | `/rooms` | [route](../../../../crates/nola-app/src/web_server.rs) |
| HEAD | `/rooms` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `download` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `start` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `select` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `stop` | [route](../../../../crates/nola-app/src/web_server.rs) |
| POST | `configuration` | [route](../../../../crates/nola-app/src/web_server.rs) |
| DELETE | `installation` | [route](../../../../crates/nola-app/src/web_server.rs) |

### 前置与动态分派

连接/账户/来源管理、模型导入、移动传输、会话/任务 suffix 等由同文件前置分支及 handler 处理，不能按固定元组数量推导覆盖率。重点检查 [Host 路由](../../../../crates/nola-app/src/web_server.rs)、[会话/流处理](../../../../crates/nola-app/src/web_api.rs)与[运行时语义](CURRENT_RUNTIME_INTERFACES.md)。

## 索引范围 / Scope

当前部署不包含独立 Backend，旧服务 dispatch 不列为产品接口。上方 Host 字面量路由是源码索引，残留入口不等于已支持或稳定公开接口；平台能力仍按准入与实际部署判断。

## Application 顶层命令 tag

由 [`command_contract.json`](../../../../crates/nola-app/src/daemon/command_contract.json) 生成，共 241 条，实现入口是 [`daemon.rs`](../../../../crates/nola-app/src/daemon.rs)。它们不是 HTTP 路径。修改类命令走准入、幂等与事务。Model、Memory、Skill、MCP 等嵌套命令由各自枚举定义。

| wire tag | 类别 |
| --- | --- |
| `abandon_prepared_remote_submission` | 修改 |
| `accept_remote_run_context_usage` | 修改 |
| `accept_remote_submission_receipt` | 修改 |
| `ack_automation_notification` | 修改 |
| `active_run` | 读取 |
| `adopt_observed_remote_run` | 修改 |
| `append_content_chunk` | 修改 |
| `apply_pending_task_notice` | 修改 |
| `apply_remote_sync_page` | 修改 |
| `archive_directory_revision` | 读取 |
| `assistant_defaults` | 读取 |
| `assistant_defaults_set` | 修改 |
| `assistant_journal_reception_state` | 读取 |
| `backup` | 修改 |
| `begin_archive_restore` | 修改 |
| `begin_content_upload` | 修改 |
| `begin_receive_assistant_run_terminal` | 修改 |
| `bind_remote_submission_request` | 修改 |
| `bot_capability_catalog` | 读取 |
| `bot_context_get` | 读取 |
| `bot_conversation_create` | 修改 |
| `bot_delete` | 修改 |
| `bot_doc_read` | 读取 |
| `bot_doc_write` | 修改 |
| `bot_get` | 读取 |
| `bot_upsert` | 修改 |
| `bots_list` | 读取 |
| `branch_conversation` | 修改 |
| `build_memory_worker_plan` | 读取 |
| `canonical_run_terminal` | 读取 |
| `changes_since` | 读取 |
| `chatgpt_plan_action` | 修改 |
| `chatgpt_plan_status` | 读取 |
| `claim_next_agent_command` | 修改 |
| `command_receipt` | 读取 |
| `commit_archive_restore` | 修改 |
| `commit_received_assistant_run_terminal` | 修改 |
| `compact_conversation` | 修改 |
| `conversation_control_get` | 读取 |
| `conversation_control_patch` | 修改 |
| `conversation_handoff` | 修改 |
| `conversation_handoff_status` | 读取 |
| `conversation_preview` | 读取 |
| `conversation_queue_admission` | 修改 |
| `conversation_queue_enqueue` | 修改 |
| `conversation_queue_pop` | 修改 |
| `conversation_queue_remove` | 修改 |
| `conversation_queue_steer_now` | 修改 |
| `conversation_runtime_snapshot` | 读取 |
| `conversation_side_question` | 修改 |
| `conversation_side_question_promote` | 修改 |
| `conversation_transcript` | 读取 |
| `create_conversation` | 修改 |
| `current_run` | 读取 |
| `custom_tool_create` | 修改 |
| `custom_tool_delete` | 修改 |
| `custom_tool_test` | 修改 |
| `custom_tool_update` | 修改 |
| `custom_tools_list` | 读取 |
| `delete_conversation` | 修改 |
| `delete_product_setting` | 修改 |
| `effective_permission_grants` | 读取 |
| `evaluate_compaction_maintenance` | 读取 |
| `execution_backend_profile_get` | 读取 |
| `execution_backend_profile_set` | 修改 |
| `execution_backends_list` | 读取 |
| `execution_backends_usage` | 读取 |
| `external_terminal_input` | 修改 |
| `external_terminal_resize` | 修改 |
| `external_terminal_snapshot` | 读取 |
| `external_terminal_stop` | 修改 |
| `external_terminal_takeover` | 修改 |
| `get_conversation_access` | 读取 |
| `get_conversation_system_sources` | 读取 |
| `get_product_setting` | 读取 |
| `get_sync_cursor` | 读取 |
| `health` | 读取 |
| `import_conversation_transcript` | 修改 |
| `inspect_run_recovery` | 读取 |
| `list_activity` | 读取 |
| `list_conversation_auxiliary_sources` | 读取 |
| `list_conversations` | 读取 |
| `list_open_user_input_waits` | 读取 |
| `list_pending_automation_executions` | 读取 |
| `list_root_conversations` | 读取 |
| `list_ui_surfaces` | 读取 |
| `load_activity_detail` | 读取 |
| `load_auxiliary_source_slot` | 读取 |
| `load_conversation` | 读取 |
| `load_conversation_context_usage_v1` | 读取 |
| `load_conversation_export_page` | 读取 |
| `load_conversation_metadata` | 读取 |
| `load_conversation_permission_projection_v1` | 读取 |
| `load_conversation_projection_page_v1` | 读取 |
| `load_conversation_projection_v1` | 读取 |
| `load_conversation_projection_window_update_v1` | 读取 |
| `load_conversation_projection_window_v1` | 读取 |
| `load_conversation_settings` | 读取 |
| `load_conversation_source_owner` | 读取 |
| `load_conversation_task_projection_v1` | 读取 |
| `load_exact_run_invocation` | 读取 |
| `load_goal_control_observation` | 读取 |
| `load_goal_execution_owner` | 读取 |
| `load_prepared_in_place_resend` | 读取 |
| `load_run_identity` | 读取 |
| `load_session_projection` | 读取 |
| `load_task_child_conversation_window` | 读取 |
| `load_task_guidance_receipt` | 读取 |
| `load_today_facts` | 读取 |
| `local_assistant_journal_head` | 读取 |
| `local_assistant_run_terminal_seal` | 读取 |
| `local_run_assistant_journal_heads` | 读取 |
| `local_run_context_usage` | 读取 |
| `local_run_message_admission_head` | 读取 |
| `media_model_choices` | 读取 |
| `memory_delete` | 修改 |
| `memory_save` | 修改 |
| `memory_search` | 读取 |
| `model_provider_presets` | 读取 |
| `module_delete` | 修改 |
| `module_list` | 读取 |
| `module_upsert` | 修改 |
| `next_assistant_journal_content` | 读取 |
| `notifications_clear` | 修改 |
| `notifications_delete` | 修改 |
| `notifications_list` | 读取 |
| `notifications_mark_read` | 修改 |
| `notifications_preferences_get` | 读取 |
| `notifications_preferences_patch` | 修改 |
| `notifications_report_focus` | 修改 |
| `observe_automation_execution` | 读取 |
| `observe_automation_worker` | 读取 |
| `open_assistant_journal_snapshot` | 修改 |
| `orchestration_cancel` | 修改 |
| `orchestration_create` | 修改 |
| `orchestration_diff` | 读取 |
| `orchestration_discard` | 修改 |
| `orchestration_followup` | 修改 |
| `orchestration_get` | 读取 |
| `orchestration_list` | 读取 |
| `orchestration_merge` | 修改 |
| `patch_conversation_configuration` | 修改 |
| `peek_agent_command` | 读取 |
| `pending_sync_changes` | 读取 |
| `plugin_configuration_get` | 读取 |
| `plugin_configuration_save` | 修改 |
| `plugin_model_provider_activate` | 修改 |
| `plugin_model_providers_list` | 读取 |
| `plugin_page_read` | 读取 |
| `plugin_page_sidebar_patch` | 修改 |
| `plugin_pages_list` | 读取 |
| `plugin_skills_list` | 读取 |
| `plugin_storage_delete` | 修改 |
| `plugin_storage_get` | 读取 |
| `plugin_storage_set` | 修改 |
| `plugin_test` | 读取 |
| `prepare_goal_execution` | 修改 |
| `prepare_in_place_resend` | 修改 |
| `prepare_remote_submission` | 修改 |
| `preview_ui_surface` | 读取 |
| `projection_cursor_wait` | 读取 |
| `projection_snapshot` | 读取 |
| `put_product_setting` | 修改 |
| `put_product_setting_checked` | 修改 |
| `query_canonical_history` | 读取 |
| `query_claimable_memory_jobs` | 读取 |
| `read_admitted_remote_run_identity` | 读取 |
| `read_assistant_journal` | 读取 |
| `read_assistant_journal_part_changes` | 读取 |
| `read_assistant_journal_parts` | 读取 |
| `read_assistant_journal_range` | 读取 |
| `read_assistant_journal_record_chunk` | 读取 |
| `read_content_upload_chunk` | 读取 |
| `read_conversation_export_range` | 读取 |
| `read_conversation_part_derivation` | 读取 |
| `read_conversation_text_range` | 读取 |
| `read_conversation_tool_source_range` | 读取 |
| `read_conversation_tool_sources` | 读取 |
| `read_historical_part` | 读取 |
| `read_local_assistant_run_terminal_manifest` | 读取 |
| `read_permission_configuration` | 读取 |
| `read_remote_submission_intent` | 读取 |
| `read_run_message_admissions` | 读取 |
| `read_ui_capability` | 读取 |
| `read_ui_surface_changes` | 读取 |
| `read_ui_surface_revision` | 读取 |
| `receive_assistant_journal_record` | 修改 |
| `receive_run_message_admissions` | 修改 |
| `reconcile_automation_execution` | 修改 |
| `reduce_and_commit_idle_submission` | 修改 |
| `relay_client_start` | 修改 |
| `relay_client_stop` | 修改 |
| `release_agent_command_lease` | 修改 |
| `release_assistant_journal_snapshot` | 修改 |
| `rename_conversation` | 修改 |
| `request_owned_cancellation` | 修改 |
| `request_run_cancellation` | 修改 |
| `resolve_chat_model` | 读取 |
| `resolve_model_reasoning` | 读取 |
| `resolve_remote_model_profile` | 读取 |
| `resolve_sync_change` | 修改 |
| `respond_to_conversation_wait` | 修改 |
| `revoke_permission_grant` | 修改 |
| `run_message_admission_reception_state` | 读取 |
| `runtime_environment_policy_set` | 修改 |
| `runtime_environments_list` | 读取 |
| `runtime_plugin_env_ensure` | 修改 |
| `runtime_plugin_env_remove` | 修改 |
| `save_sync_cursor` | 修改 |
| `seal_content_upload` | 修改 |
| `search_conversation_text` | 读取 |
| `security_policy_get` | 读取 |
| `security_policy_patch` | 修改 |
| `security_policy_revoke_rule` | 修改 |
| `select_conversation_execution` | 修改 |
| `session_create` | 修改 |
| `session_delete` | 修改 |
| `sessions_list` | 读取 |
| `set_conversation_access` | 修改 |
| `set_conversation_permission` | 修改 |
| `set_conversation_system_source` | 修改 |
| `slash_command_execute` | 修改 |
| `slash_commands_list` | 读取 |
| `stage_archive_manifest` | 修改 |
| `stage_assistant_journal_content` | 修改 |
| `stage_assistant_run_terminal_manifest` | 修改 |
| `step_compaction_summary` | 读取 |
| `step_goal` | 修改 |
| `submit_task_guidance` | 修改 |
| `submit_ui_interaction` | 修改 |
| `toolset_create` | 修改 |
| `toolset_delete` | 修改 |
| `toolset_export` | 读取 |
| `toolset_import` | 修改 |
| `toolset_update` | 修改 |
| `toolsets_list` | 读取 |
| `upsert_permission_grant` | 修改 |
| `worktree_fanout_cleanup` | 修改 |
| `worktree_fanout_create` | 修改 |
| `worktree_fanout_list` | 读取 |
| `worktree_fanout_status` | 读取 |

## 领域用例与平台桥接

| 边界 | 当前源码入口 | 核对要求 |
| --- | --- | --- |
| 模型连接、账户、catalog、profile与探测 | [源码](../../../../crates/nola-llm/src/lib.rs) | ModelCommand；导入/配置CAS与实际探测分开，profile和credential不混为一个对象 |
| 会话模型解析 | [源码](../../../../crates/nola-app/src/config.rs) | 按冻结配置解析，不能用客户端当前选中值恢复旧Run |
| 记忆 | [源码](../../../../crates/nola-modules/src/memory.rs) | MemoryCommand；Replace/Commit/Recall/Delete，namespace与commit intent由明确类型表达 |
| Skill | [源码](../../../../crates/nola-modules/src/skills.rs) | SkillCommand；来源/版本与加载结果保留原身份 |
| 插件 | [源码](../../../../crates/nola-modules/src/local_models_plugins.rs) | PluginCommand；Install/SetEnabled/Remove使用revision，安装启用不授予工具执行权 |
| 会话配置 | [源码](../../../../crates/nola-app/src/config.rs) | SelectConversationExecutionInput及配置patch；字段未设置与显式清空分开 |
| Room分派 | [源码](../../../../crates/nola-modules/src/rooms_peers.rs) | 当前实现仍有独立Room用例，不能因目标Conversation统一而在文档宣布已删除 |
| 工具catalog | [源码](../../../../crates/nola-engine/src/catalog.rs) | 模型选择schema工具；Core按具体调用授权，不以自然语言关键词选工具 |
| 上下文与压缩 | [源码](../../../../crates/nola-engine/src/compaction.rs) | Core维护压缩推进；Host仅执行物理模型请求，客户端不自行生成另一份摘要 |
| 移动Application C ABI | [源码](../../../../crates/nola-app/src/ffi.rs) | open/free/execute与last_open_error；同canonical数据库共享embedded runtime及准入锁 |
| 移动持久提交 | [源码](../../../../crates/nola-app/src/ffi.rs) | application_submit；FFI调用返回不取代业务终态 |
| 移动child pump | [源码](../../../../crates/nola-engine/src/subagents.rs) | 已准入child执行与恢复；本地权威与远程镜像严格分开 |

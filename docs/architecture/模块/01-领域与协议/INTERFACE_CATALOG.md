# 当前接口源码索引

2027-01-01 按工作树重新生成固定路由表与顶层命令表。本索引是导航，不是执行授权、API 稳定性或运行验收证明。固定路由元组与顶层 command tag 是不同统计口径；原生 ABI 和子命令还需阅读相应类型。

Local Rust Host method/path tuples and Application command tags are indexed below. Some literal paths are suffixes within a scoped handler. Consult the enclosing dispatch and authentication checks. [English API guide](API.md)

## Rust Host 固定路由

由 [`web_server.rs`](../../../../crates/nola-app/src/web_server.rs) 中字面量 `(Method, "/路径")` 分支生成，共 153 条。带参数的路径（例如 `/api/bots/{id}`）、更早的前置分派和已配对移动端的加密载荷不在表里，不能把“未列出”解释为接口不存在。认证与方法限制以实际分支及 handler 为准。

| 方法 | 路径 |
| --- | --- |
| POST | `/api/activity` |
| POST | `/api/activity/detail` |
| GET | `/api/agent-rooms` |
| POST | `/api/agent-rooms` |
| GET | `/api/agent/permission_rules` |
| POST | `/api/agent/permission_rules` |
| GET | `/api/agent/settings` |
| POST | `/api/agent/settings` |
| GET | `/api/agent/skill-settings-review` |
| POST | `/api/agent/skill-settings-review` |
| POST | `/api/agent/tool-plan/prepare` |
| POST | `/api/agent/tool-plan/read` |
| GET | `/api/agent/tools` |
| GET | `/api/assistant/memory-default` |
| PUT | `/api/assistant/memory-default` |
| POST | `/api/attachments/parse` |
| GET | `/api/automation-skills` |
| GET | `/api/automations` |
| POST | `/api/automations` |
| POST | `/api/automations/tick` |
| GET | `/api/bots` |
| POST | `/api/bots` |
| GET | `/api/bots/capabilities/catalog` |
| GET | `/api/bots/context/latest` |
| GET | `/api/changes` |
| GET | `/api/chat/conversations` |
| POST | `/api/chat/conversations` |
| GET | `/api/chat/slash-commands` |
| POST | `/api/chat/slash-commands/execute` |
| POST | `/api/chatgpt-plan/cancel` |
| POST | `/api/chatgpt-plan/disconnect` |
| POST | `/api/chatgpt-plan/refresh-models` |
| POST | `/api/chatgpt-plan/start` |
| GET | `/api/chatgpt-plan/status` |
| GET | `/api/data-sources` |
| POST | `/api/data-sources` |
| GET | `/api/data-sources/presets` |
| GET | `/api/data-sources/usage` |
| GET | `/api/documents/search` |
| POST | `/api/documents/search` |
| GET | `/api/execution-backends` |
| GET | `/api/execution-backends/usage` |
| GET | `/api/goals` |
| POST | `/api/goals` |
| POST | `/api/harness-plugins` |
| GET | `/api/health` |
| GET | `/api/home` |
| GET | `/api/lan/hosts` |
| GET | `/api/local-models` |
| POST | `/api/local-models/cancel` |
| DELETE | `/api/local-models/engine-runtime` |
| GET | `/api/local-models/engine-status` |
| GET | `/api/local-models/hardware` |
| POST | `/api/local-models/install-plan` |
| POST | `/api/local-models/recommend` |
| GET | `/api/local-models/search` |
| POST | `/api/local-models/search` |
| POST | `/api/local-models/setup-engine` |
| POST | `/api/local-models/setup-engine/cancel` |
| GET | `/api/local-models/setup-engine/status` |
| POST | `/api/login` |
| GET | `/api/mcp` |
| POST | `/api/mcp` |
| GET | `/api/me` |
| GET | `/api/memory` |
| POST | `/api/memory` |
| POST | `/api/memory/consolidate` |
| GET | `/api/memory/core-profile` |
| GET | `/api/messaging-channel-worker` |
| PUT | `/api/messaging-channel-worker` |
| GET | `/api/messaging-channels` |
| PUT | `/api/messaging-channels` |
| GET | `/api/model-connections` |
| POST | `/api/model-connections` |
| POST | `/api/model-connections/probe` |
| POST | `/api/model-endpoints/discover` |
| GET | `/api/model-gateway/access` |
| POST | `/api/model-gateway/access` |
| GET | `/api/model-gateway/attempts` |
| GET | `/api/model-profiles` |
| POST | `/api/model-profiles` |
| POST | `/api/model-profiles/availability` |
| POST | `/api/model-profiles/catalog/replace` |
| GET | `/api/model-profiles/presets` |
| GET | `/api/models` |
| GET | `/api/models/config` |
| POST | `/api/models/config` |
| POST | `/api/native-browser/command` |
| POST | `/api/native-browser/host/poll` |
| POST | `/api/native-browser/host/result` |
| GET | `/api/native-browser/status` |
| GET | `/api/notifications` |
| POST | `/api/notifications/clear` |
| POST | `/api/notifications/focus` |
| GET | `/api/notifications/preferences` |
| PATCH | `/api/notifications/preferences` |
| POST | `/api/notifications/read` |
| GET | `/api/orchestration/runs` |
| POST | `/api/orchestration/runs` |
| GET | `/api/plugins/configuration` |
| POST | `/api/plugins/configuration` |
| GET | `/api/plugins/model-providers` |
| POST | `/api/plugins/model-providers/activate` |
| GET | `/api/plugins/pages` |
| GET | `/api/plugins/skills` |
| POST | `/api/relay/account-link` |
| POST | `/api/relay/account-link/clear` |
| POST | `/api/relay/account-link/complete` |
| POST | `/api/relay/config` |
| POST | `/api/relay/pairings` |
| GET | `/api/relay/status` |
| GET | `/api/results` |
| GET | `/api/runtime/environments` |
| POST | `/api/runtime/environments/plugin/ensure` |
| PATCH | `/api/runtime/environments/policy` |
| GET | `/api/scheduled-actions` |
| POST | `/api/scheduled-actions` |
| GET | `/api/security/policy` |
| PATCH | `/api/security/policy` |
| POST | `/api/security/policy` |
| DELETE | `/api/security/policy/rules` |
| GET | `/api/sessions` |
| GET | `/api/settings/assistant` |
| PATCH | `/api/settings/assistant` |
| GET | `/api/settings/compaction` |
| PATCH | `/api/settings/compaction` |
| GET | `/api/settings/conversations` |
| PATCH | `/api/settings/conversations` |
| GET | `/api/settings/hooks` |
| POST | `/api/settings/hooks` |
| GET | `/api/skills` |
| POST | `/api/skills/github/install` |
| GET | `/api/skills/github/search` |
| GET | `/api/software-update` |
| POST | `/api/software-update/check` |
| GET | `/api/software-update/package` |
| GET | `/api/sops` |
| GET | `/api/tools/custom` |
| POST | `/api/tools/custom` |
| GET | `/api/toolsets` |
| POST | `/api/toolsets` |
| POST | `/api/toolsets/import` |
| POST | `/api/transport/tailcat` |
| POST | `/api/web-handoff` |
| POST | `/api/web/login` |
| POST | `/api/web/logout` |
| GET | `/api/web/session` |
| GET | `/api/workspace/directories` |
| GET | `/api/workspace/today` |
| GET | `/api/worktree/fanout` |
| POST | `/api/worktree/fanout` |
| GET | `/automations` |
| GET | `/ui/automations` |

### 前置与动态分派

连接/账户/来源管理、模型导入、移动传输、会话/任务 suffix 等由同文件前置分支及 handler 处理，不能按固定元组数量推导覆盖率。重点检查 [Host 路由](../../../../crates/nola-app/src/web_server.rs)、[会话/流处理](../../../../crates/nola-app/src/web_api.rs)与[运行时语义](CURRENT_RUNTIME_INTERFACES.md)。

## 索引范围 / Scope

当前部署不包含独立 Backend，旧服务 dispatch 不列为产品接口。上方 Host 字面量路由是源码索引，残留入口不等于已支持或稳定公开接口；平台能力仍按准入与实际部署判断。

## Application 顶层命令 tag

由 [`command_contract.json`](../../../../crates/nola-app/src/daemon/command_contract.json) 生成，共 219 条，实现入口是 [`daemon.rs`](../../../../crates/nola-app/src/daemon.rs)。它们不是 HTTP 路径。修改类命令走准入、幂等与事务。Model、Memory、Skill、MCP 等嵌套命令由各自枚举定义。

| wire tag | 类别 |
| --- | --- |
| `abandon_prepared_remote_submission` | 修改 |
| `accept_remote_run_context_usage` | 修改 |
| `accept_remote_submission_receipt` | 修改 |
| `ack_automation_notification` | 修改 |
| `active_run` | 读取 |
| `adopt_observed_remote_run` | 修改 |
| `answering_for_paired_computer` | 读取 |
| `append_content_chunk` | 修改 |
| `apply_pending_task_notice` | 修改 |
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
| `canonical_run_terminal` | 读取 |
| `changes_since` | 读取 |
| `chatgpt_plan_action` | 修改 |
| `chatgpt_plan_status` | 读取 |
| `claim_next_agent_command` | 修改 |
| `command_receipt` | 读取 |
| `commit_archive_restore` | 修改 |
| `commit_received_assistant_run_terminal` | 修改 |
| `compact_conversation` | 修改 |
| `conversation_choose_bot` | 修改 |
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
| `custom_tool_create` | 修改 |
| `custom_tool_delete` | 修改 |
| `custom_tool_test` | 修改 |
| `custom_tool_update` | 修改 |
| `custom_tools_list` | 读取 |
| `delete_conversation` | 修改 |
| `delete_product_setting` | 修改 |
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
| `health` | 读取 |
| `import_conversation_transcript` | 修改 |
| `list_activity` | 读取 |
| `list_conversations` | 读取 |
| `list_open_user_input_waits` | 读取 |
| `list_pending_automation_executions` | 读取 |
| `list_root_conversations` | 读取 |
| `list_ui_surfaces` | 读取 |
| `load_activity_detail` | 读取 |
| `load_conversation` | 读取 |
| `load_conversation_context_usage_v1` | 读取 |
| `load_conversation_export_page` | 读取 |
| `load_conversation_metadata` | 读取 |
| `load_conversation_projection_page_v1` | 读取 |
| `load_conversation_projection_v1` | 读取 |
| `load_conversation_projection_window_update_v1` | 读取 |
| `load_conversation_projection_window_v1` | 读取 |
| `load_conversation_settings` | 读取 |
| `load_conversation_source_owner` | 读取 |
| `load_conversation_task_projection_v1` | 读取 |
| `load_goal_control_observation` | 读取 |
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
| `prepare_in_place_resend` | 修改 |
| `prepare_remote_submission` | 修改 |
| `preview_ui_surface` | 读取 |
| `projection_cursor_wait` | 读取 |
| `projection_snapshot` | 读取 |
| `put_product_setting` | 修改 |
| `put_product_setting_checked` | 修改 |
| `read_assistant_journal` | 读取 |
| `read_assistant_journal_part_changes` | 读取 |
| `read_assistant_journal_parts` | 读取 |
| `read_assistant_journal_range` | 读取 |
| `read_assistant_journal_record_chunk` | 读取 |
| `read_content_upload_chunk` | 读取 |
| `read_conversation_export_range` | 读取 |
| `read_conversation_part_derivation` | 读取 |
| `read_conversation_resource_chunk` | 读取 |
| `read_conversation_text_range` | 读取 |
| `read_conversation_tool_source_range` | 读取 |
| `read_conversation_tool_sources` | 读取 |
| `read_historical_part` | 读取 |
| `read_local_assistant_run_terminal_manifest` | 读取 |
| `read_permission_configuration` | 读取 |
| `read_remote_submission_intent` | 读取 |
| `read_run_message_admissions` | 读取 |
| `read_ui_surface_changes` | 读取 |
| `read_ui_surface_revision` | 读取 |
| `receive_assistant_journal_record` | 修改 |
| `receive_run_message_admissions` | 修改 |
| `reconcile_automation_execution` | 修改 |
| `relay_client_start` | 修改 |
| `relay_client_stop` | 修改 |
| `release_agent_command_lease` | 修改 |
| `release_assistant_journal_snapshot` | 修改 |
| `rename_conversation` | 修改 |
| `request_owned_cancellation` | 修改 |
| `request_run_cancellation` | 修改 |
| `resolve_chat_model` | 读取 |
| `resolve_model_reasoning` | 读取 |
| `respond_to_conversation_wait` | 修改 |
| `run_message_admission_reception_state` | 读取 |
| `runtime_environment_policy_set` | 修改 |
| `runtime_environments_list` | 读取 |
| `runtime_plugin_env_ensure` | 修改 |
| `runtime_plugin_env_remove` | 修改 |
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
| `step_goal` | 修改 |
| `submit_task_guidance` | 修改 |
| `submit_ui_interaction` | 修改 |
| `toolset_create` | 修改 |
| `toolset_delete` | 修改 |
| `toolset_export` | 读取 |
| `toolset_import` | 修改 |
| `toolset_update` | 修改 |
| `toolsets_list` | 读取 |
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

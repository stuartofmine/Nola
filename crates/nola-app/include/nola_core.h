/* SPDX-License-Identifier: Apache-2.0 */
/* Canonical C-ABI header for Nola v2 Core (`crates/nola-app`).
 * Shared by Apple (`NolaCore.framework` / Swift) and Android (JNI / C++).
 */
#ifndef NOLA_CORE_H
#define NOLA_CORE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct NolaCoreApplication NolaCoreApplication;
typedef struct NolaCoreChildPump NolaCoreChildPump;
typedef struct NolaCoreLlmStream NolaCoreLlmStream;
typedef struct NolaCoreAgentTurn NolaCoreAgentTurn;
typedef struct NolaCoreRemoteHostStream NolaCoreRemoteHostStream;

/* Memory management */
void nola_core_free_c_string(char *ptr);
void nola_model_privacy_free(char *ptr);

/* ABI / version introspection */
uint32_t nola_core_application_abi_version(void);
uint32_t nola_core_application_service_protocol_version(void);
uint32_t nola_core_intelligence_abi_version(void);
uint32_t nola_core_context_engine_abi_version(void);
uint32_t nola_core_memory_selection_abi_version(void);
uint32_t nola_core_data_source_abi_version(void);
uint32_t nola_core_resource_access_abi_version(void);
uint32_t nola_core_tool_policy_abi_version(void);
uint32_t nola_core_prompt_composer_abi_version(void);

/* Application store & command execution */
NolaCoreApplication *nola_core_application_open(const uint8_t *path_utf8, size_t path_len);
const char *nola_core_application_last_open_error(void);
void nola_core_application_free(NolaCoreApplication *app);
char *nola_core_application_execute(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len
);
char *nola_core_application_submit(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len
);
char *nola_core_application_expert_host_operation(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len
);
char *nola_core_application_attest_resend_host_policy(
    NolaCoreApplication *app,
    const uint8_t *target_ptr,
    size_t target_len,
    const uint8_t *config_ptr,
    size_t config_len
);

/* Application-scoped personal intelligence (FTS5 memory backed) */
char *nola_core_application_intelligence_ingest(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len
);
char *nola_core_application_intelligence_recall(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len
);
char *nola_core_application_intelligence_snapshot(NolaCoreApplication *app);
bool nola_core_application_intelligence_clear(NolaCoreApplication *app);

/* Stateless policy / context / prompt / model interop engines */
char *nola_core_context_plan(const uint8_t *json_ptr, size_t json_len);
char *nola_core_context_prepare(const uint8_t *json_ptr, size_t json_len);
char *nola_core_memory_select_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_data_source_resolve(const uint8_t *json_ptr, size_t json_len);
char *nola_core_resource_access_evaluate_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_tool_policy_resolve(const uint8_t *json_ptr, size_t json_len);
bool nola_core_tool_policy_mcp_allowed(const uint8_t *json_ptr, size_t json_len);
char *nola_core_compose_agent_prompt_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_parse_agent_model_output(const uint8_t *json_ptr, size_t json_len);
char *nola_core_stitch_agent_model_continuation(const uint8_t *json_ptr, size_t json_len);

/* Embedded child pump & mobile MCP / skill host */
NolaCoreChildPump *nola_core_child_pump_start(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len,
    char **error_out
);
char *nola_core_child_pump_poll(NolaCoreChildPump *pump, uint32_t wait_ms);
char *nola_core_child_pump_respond(
    NolaCoreChildPump *pump,
    const uint8_t *json_ptr,
    size_t json_len
);
void nola_core_child_pump_close(NolaCoreChildPump *pump);
void nola_core_child_pump_free(NolaCoreChildPump *pump);

NolaCoreApplication *nola_core_mobile_mcp_retain(NolaCoreApplication *app);
char *nola_core_mobile_mcp_host(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len
);
char *nola_mobile_github_skill_package_json(const char *root_path, const char *request_json);

/* Cloud egress secret/credential redaction */
char *nola_core_redact_model_request_for_endpoint(
    const uint8_t *input, size_t size, const uint8_t *credential, size_t credential_len,
    const char *endpoint
);

/* Software update manifest check */
char *nola_core_software_update_json(const uint8_t *input, size_t size);

/* Stateless document extraction. Metadata is UTF-8 JSON {name,mime}; file bytes
 * are borrowed only for this call. Free the JSON result with nola_core_free_c_string. */
char *nola_core_extract_document_json(const uint8_t *metadata, size_t metadata_len,
                                      const uint8_t *bytes, size_t bytes_len);

/* Core-owned tool metadata, capability defaults & provider model catalog parsing */
char *nola_core_tool_metadata_json(const uint8_t *name_ptr, size_t name_len);
char *nola_core_default_capabilities_json(void);
char *nola_core_model_catalog_parse_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_model_catalog_enrich_props_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_model_catalog_discover_json(const uint8_t *json_ptr, size_t json_len);

/* Core-owned endpoint validation, context budget, error classification & SSRF-safe web tools */
char *nola_core_validate_remote_endpoint_url_json(const uint8_t *url_ptr, size_t url_len);
char *nola_core_context_budget_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_classify_error_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_web_tool_execute_json(const uint8_t *json_ptr, size_t json_len);
size_t nola_core_estimate_json_tokens(const uint8_t *json_ptr, size_t json_len);

/* The Markdown a client gives to its parser. While `live`, syntax that has not formed is held back and
 * open spans are closed. U+200B marks emphasis next to CJK punctuation and must be dropped from the
 * rendered text. NULL means the text can be used as it is. */
char *nola_core_markdown(const uint8_t *text, size_t len, bool live);

/* Bytes of the waiting reply text to show in this frame. `elapsed` is the time since the last frame and
 * `quiet` the time since text last arrived, in seconds. `carry` starts at 0 and belongs to one reply. */
size_t nola_core_reveal_step(const uint8_t *waiting, size_t len, double elapsed, double quiet, double *carry);

/* Core-owned remote LLM streaming transport (OpenAI Chat/Responses, Anthropic, Gemini) */
uint32_t nola_core_llm_stream_abi_version(void);
NolaCoreLlmStream *nola_core_llm_stream_start(
    const uint8_t *json_ptr,
    size_t json_len,
    char **error_out
);
/* Same stream contract with access to the calling application's account vault. */
NolaCoreLlmStream *nola_core_application_llm_stream_start(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len,
    char **error_out
);
char *nola_core_llm_stream_poll(NolaCoreLlmStream *stream, uint32_t wait_ms);
void nola_core_llm_stream_cancel(NolaCoreLlmStream *stream);
void nola_core_llm_stream_free(NolaCoreLlmStream *stream);

/* Core-owned unified AgentEngine multi-step turn pump (remote & local_host + device tools) */
uint32_t nola_core_agent_turn_abi_version(void);
NolaCoreAgentTurn *nola_core_agent_turn_start(
    NolaCoreApplication *app,
    const uint8_t *json_ptr,
    size_t json_len,
    char **error_out
);
char *nola_core_agent_turn_poll(NolaCoreAgentTurn *turn, uint32_t wait_ms);
char *nola_core_agent_turn_respond(
    NolaCoreAgentTurn *turn,
    const uint8_t *json_ptr,
    size_t json_len
);
void nola_core_agent_turn_cancel(NolaCoreAgentTurn *turn);
void nola_core_agent_turn_free(NolaCoreAgentTurn *turn);

/* Core-owned Paired/Remote Host HTTP + SSE client, LAN discovery & Automation scheduler */
uint32_t nola_core_remote_host_abi_version(void);
char *nola_core_remote_host_request_json(const uint8_t *json_ptr, size_t json_len);
NolaCoreRemoteHostStream *nola_core_remote_host_stream_start(
    const uint8_t *json_ptr,
    size_t json_len,
    char **error_out
);
char *nola_core_remote_host_stream_poll(NolaCoreRemoteHostStream *stream, uint32_t wait_ms);
void nola_core_remote_host_stream_cancel(NolaCoreRemoteHostStream *stream);
void nola_core_remote_host_stream_free(NolaCoreRemoteHostStream *stream);
char *nola_core_lan_discover_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_automation_plan_json(const uint8_t *json_ptr, size_t json_len);
char *nola_core_approval_words_json(const uint8_t *json_ptr, size_t json_len);

/* Token estimation */
size_t nola_v2_estimate_tokens(const char *text);

#ifdef __cplusplus
}
#endif

#endif /* NOLA_CORE_H */

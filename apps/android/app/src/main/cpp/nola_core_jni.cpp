// SPDX-License-Identifier: AGPL-3.0-only
#include <string>
#include "jni_bytes.h"

using nola_jni::Bytes;
using nola_jni::consume_json;

namespace {

template<class T>
T* from_handle(jlong handle) {
    return reinterpret_cast<T*>(static_cast<std::intptr_t>(handle));
}

template<class F, class... Args>
jbyteArray request(JNIEnv* env, jbyteArray input, F call, Args... args) {
    char* result;
    {
        Bytes bytes(env, input);
        if (!bytes.data()) return nullptr;
        result = call(args..., bytes.data(), bytes.size());
    }
    return consume_json(env, result);
}

template<class F, class... Args>
jlong start(JNIEnv* env, jbyteArray input, F call, Args... args) {
    char* error = nullptr;
    void* stream;
    {
        Bytes bytes(env, input);
        if (!bytes.data()) return 0;
        stream = call(args..., bytes.data(), bytes.size(), &error);
    }
    if (error) {
        if (jclass cls = env->FindClass("java/lang/IllegalStateException")) {
            env->ThrowNew(cls, error);
        }
        nola_core_free_c_string(error);
    }
    return static_cast<jlong>(reinterpret_cast<std::intptr_t>(stream));
}

}  // namespace

// Keep Java names and Core functions together. Each binding family has a
// single JNI signature, independent of the command's JSON schema.
#define JNI_METHOD(type, name) extern "C" JNIEXPORT type JNICALL Java_com_nola_core_AgentCoreNative_native##name
#define VERSION(name, fn) \
    JNI_METHOD(jint, name)(JNIEnv*, jobject) { return static_cast<jint>(fn()); }
#define REQUEST(name, fn) \
    JNI_METHOD(jbyteArray, name)(JNIEnv* env, jobject, jbyteArray input) { \
        return request(env, input, fn); \
    }
#define HANDLE_REQUEST(name, type, fn) \
    JNI_METHOD(jbyteArray, name)(JNIEnv* env, jobject, jlong handle, jbyteArray input) { \
        return handle ? request(env, input, fn, from_handle<type>(handle)) : nullptr; \
    }
#define POLL(name, type, fn) \
    JNI_METHOD(jbyteArray, name)(JNIEnv* env, jobject, jlong handle, jint wait_ms) { \
        if (!handle) return nullptr; \
        return consume_json(env, fn(from_handle<type>(handle), wait_ms > 0 ? static_cast<uint32_t>(wait_ms) : 0u)); \
    }
#define ACTION(name, type, fn) \
    JNI_METHOD(void, name)(JNIEnv*, jobject, jlong handle) { \
        if (handle) fn(from_handle<type>(handle)); \
    }

VERSION(ApplicationAbiVersion, nola_core_application_abi_version)
VERSION(IntelligenceAbiVersion, nola_core_intelligence_abi_version)
VERSION(ApplicationProtocolVersion, nola_core_application_service_protocol_version)
VERSION(MemorySelectionAbiVersion, nola_core_memory_selection_abi_version)
VERSION(DataSourceAbiVersion, nola_core_data_source_abi_version)
VERSION(ResourceAccessAbiVersion, nola_core_resource_access_abi_version)
VERSION(ToolPolicyAbiVersion, nola_core_tool_policy_abi_version)
VERSION(PromptComposerAbiVersion, nola_core_prompt_composer_abi_version)
VERSION(LlmStreamAbiVersion, nola_core_llm_stream_abi_version)
VERSION(AgentTurnAbiVersion, nola_core_agent_turn_abi_version)
VERSION(RemoteHostAbiVersion, nola_core_remote_host_abi_version)

JNI_METHOD(jlong, ApplicationOpen)(JNIEnv* env, jobject, jbyteArray path) {
    Bytes bytes(env, path);
    if (!bytes.data()) return 0;
    auto* store = nola_core_application_open(bytes.data(), bytes.size());
    return static_cast<jlong>(reinterpret_cast<std::intptr_t>(store));
}

JNI_METHOD(jstring, ApplicationLastOpenError)(JNIEnv* env, jobject) {
    const char* error = nola_core_application_last_open_error();
    if (error == nullptr) {
        return nullptr;
    }
    return env->NewStringUTF(error);
}

JNI_METHOD(jbyteArray, ApplicationAttestEditedResendHostPolicy)(
    JNIEnv* env, jobject, jlong handle, jbyteArray target, jbyteArray config
) {
    if (!handle) return nullptr;
    Bytes targetBytes(env, target);
    if (!targetBytes.data()) return nullptr;
    Bytes configBytes(env, config);
    if (!configBytes.data()) return nullptr;
    return consume_json(env, nola_core_application_attest_resend_host_policy(
        from_handle<NolaCoreApplication>(handle),
        targetBytes.data(), targetBytes.size(), configBytes.data(), configBytes.size()));
}

extern "C" JNIEXPORT jbyteArray JNICALL
Java_com_nola_core_AgentCoreContextNative_nativeContextPrepare(JNIEnv* env, jobject, jbyteArray input) {
    return request(env, input, nola_core_context_prepare);
}

extern "C" JNIEXPORT jint JNICALL
Java_com_nola_core_AgentCoreContextNative_nativeContextPrepareAbiVersion(JNIEnv*, jobject) {
    return static_cast<jint>(nola_core_context_engine_abi_version());
}

JNI_METHOD(jbyteArray, ApplicationIntelligenceSnapshot)(JNIEnv* env, jobject, jlong handle) {
    auto* application = from_handle<NolaCoreApplication>(handle);
    return consume_json(env, nola_core_application_intelligence_snapshot(application));
}

JNI_METHOD(jboolean, ApplicationIntelligenceClear)(JNIEnv*, jobject, jlong handle) {
    if (!handle) return JNI_FALSE;
    auto* application = from_handle<NolaCoreApplication>(handle);
    return nola_core_application_intelligence_clear(application) ? JNI_TRUE : JNI_FALSE;
}

JNI_METHOD(jlong, ChildPumpStart)(JNIEnv* env, jobject, jlong handle, jbyteArray input) {
    return handle ? start(env, input, nola_core_child_pump_start, from_handle<NolaCoreApplication>(handle)) : 0;
}

JNI_METHOD(jlong, MobileMcpRetain)(JNIEnv*, jobject, jlong handle) {
    if (!handle) return 0;
    auto* host = nola_core_mobile_mcp_retain(from_handle<NolaCoreApplication>(handle));
    return static_cast<jlong>(reinterpret_cast<std::intptr_t>(host));
}

JNI_METHOD(jbyteArray, GithubSkillPackage)(
    JNIEnv* env, jobject, jbyteArray root, jbyteArray request
) {
    if (!root || !request) return nullptr;
    std::string path(env->GetArrayLength(root), '\0');
    std::string body(env->GetArrayLength(request), '\0');
    env->GetByteArrayRegion(root, 0, path.size(), reinterpret_cast<jbyte*>(path.data()));
    if (env->ExceptionCheck()) return nullptr;
    env->GetByteArrayRegion(request, 0, body.size(), reinterpret_cast<jbyte*>(body.data()));
    if (env->ExceptionCheck() || path.find('\0') != std::string::npos || body.find('\0') != std::string::npos)
        return nullptr;
    return consume_json(env, nola_mobile_github_skill_package_json(path.c_str(), body.c_str()));
}

JNI_METHOD(jlong, LlmStreamStart)(JNIEnv* env, jobject, jbyteArray input) {
    return start(env, input, nola_core_llm_stream_start);
}

JNI_METHOD(jlong, ApplicationLlmStreamStart)(JNIEnv* env, jobject, jlong application, jbyteArray input) {
    return application ? start(env, input, nola_core_application_llm_stream_start, from_handle<NolaCoreApplication>(application)) : 0;
}

JNI_METHOD(jbyteArray, ExtractDocument)(
    JNIEnv* env, jobject, jbyteArray metadata, jbyteArray input
) {
    Bytes header(env, metadata);
    if (!header.data()) return nullptr;
    Bytes body(env, input);
    if (!body.data()) return nullptr;
    return consume_json(env, nola_core_extract_document_json(
        header.data(), header.size(), body.data(), body.size()));
}

JNI_METHOD(jbyteArray, DefaultCapabilities)(JNIEnv* env, jobject) {
    return consume_json(env, nola_core_default_capabilities_json());
}

JNI_METHOD(jlong, EstimateTokens)(JNIEnv* env, jobject, jbyteArray text) {
    if (text == nullptr) return 0;
    const jsize length = env->GetArrayLength(text);
    std::string buf(static_cast<size_t>(length), '\0');
    if (length > 0) {
        env->GetByteArrayRegion(text, 0, length, reinterpret_cast<jbyte*>(buf.data()));
    }
    if (env->ExceptionCheck()) return 0;
    return static_cast<jlong>(nola_v2_estimate_tokens(buf.c_str()));
}

JNI_METHOD(jlong, EstimateJsonTokens)(JNIEnv* env, jobject, jbyteArray input) {
    Bytes bytes(env, input);
    return bytes.data() ? static_cast<jlong>(nola_core_estimate_json_tokens(bytes.data(), bytes.size())) : 0;
}

JNI_METHOD(jbyteArray, Markdown)(JNIEnv* env, jobject, jbyteArray text, jboolean live) {
    Bytes bytes(env, text);
    return bytes.data() ? consume_json(env, nola_core_markdown(bytes.data(), bytes.size(), live == JNI_TRUE)) : nullptr;
}

JNI_METHOD(jint, RevealStep)(JNIEnv* env, jobject, jbyteArray waiting, jdouble elapsed, jdouble quiet, jdoubleArray carry) {
    Bytes bytes(env, waiting);
    if (!bytes.data() || !carry || env->GetArrayLength(carry) < 1) return static_cast<jint>(bytes.size());
    jdouble rest = 0;
    env->GetDoubleArrayRegion(carry, 0, 1, &rest);
    const auto shown = nola_core_reveal_step(bytes.data(), bytes.size(), elapsed, quiet, &rest);
    env->SetDoubleArrayRegion(carry, 0, 1, &rest);
    return static_cast<jint>(shown);
}

JNI_METHOD(jlong, AgentTurnStart)(JNIEnv* env, jobject, jlong handle, jbyteArray input) {
    return handle ? start(env, input, nola_core_agent_turn_start, from_handle<NolaCoreApplication>(handle)) : 0;
}

JNI_METHOD(jlong, RemoteHostStreamStart)(JNIEnv* env, jobject, jbyteArray input) {
    return start(env, input, nola_core_remote_host_stream_start);
}

HANDLE_REQUEST(ApplicationSubmit, NolaCoreApplication, nola_core_application_submit)
HANDLE_REQUEST(ApplicationExecute, NolaCoreApplication, nola_core_application_execute)
HANDLE_REQUEST(ApplicationExpertHostOperation, NolaCoreApplication, nola_core_application_expert_host_operation)
HANDLE_REQUEST(ApplicationIntelligenceIngest, NolaCoreApplication, nola_core_application_intelligence_ingest)
HANDLE_REQUEST(ApplicationIntelligenceRecall, NolaCoreApplication, nola_core_application_intelligence_recall)
HANDLE_REQUEST(ChildPumpRespond, NolaCoreChildPump, nola_core_child_pump_respond)
HANDLE_REQUEST(MobileMcpHost, NolaCoreApplication, nola_core_mobile_mcp_host)
HANDLE_REQUEST(AgentTurnRespond, NolaCoreAgentTurn, nola_core_agent_turn_respond)

ACTION(ApplicationFree, NolaCoreApplication, nola_core_application_free)
ACTION(ChildPumpClose, NolaCoreChildPump, nola_core_child_pump_close)
ACTION(ChildPumpFree, NolaCoreChildPump, nola_core_child_pump_free)
ACTION(LlmStreamCancel, NolaCoreLlmStream, nola_core_llm_stream_cancel)
ACTION(LlmStreamFree, NolaCoreLlmStream, nola_core_llm_stream_free)
ACTION(AgentTurnCancel, NolaCoreAgentTurn, nola_core_agent_turn_cancel)
ACTION(AgentTurnFree, NolaCoreAgentTurn, nola_core_agent_turn_free)
ACTION(RemoteHostStreamCancel, NolaCoreRemoteHostStream, nola_core_remote_host_stream_cancel)
ACTION(RemoteHostStreamFree, NolaCoreRemoteHostStream, nola_core_remote_host_stream_free)

REQUEST(MemorySelect, nola_core_memory_select_json)
REQUEST(DataSourceResolve, nola_core_data_source_resolve)
REQUEST(ResourceAccessEvaluate, nola_core_resource_access_evaluate_json)
REQUEST(ToolPolicy, nola_core_tool_policy_resolve)
REQUEST(ComposeAgentPrompt, nola_core_compose_agent_prompt_json)
REQUEST(ParseAgentModelOutput, nola_core_parse_agent_model_output)
REQUEST(StitchAgentModelContinuation, nola_core_stitch_agent_model_continuation)
REQUEST(SoftwareUpdate, nola_core_software_update_json)
REQUEST(ToolMetadata, nola_core_tool_metadata_json)
REQUEST(ModelCatalogParse, nola_core_model_catalog_parse_json)
REQUEST(ModelCatalogEnrichProps, nola_core_model_catalog_enrich_props_json)
REQUEST(ModelCatalogDiscover, nola_core_model_catalog_discover_json)
REQUEST(ValidateRemoteEndpointUrl, nola_core_validate_remote_endpoint_url_json)
REQUEST(ContextBudget, nola_core_context_budget_json)
REQUEST(ClassifyError, nola_core_classify_error_json)
REQUEST(WebToolExecute, nola_core_web_tool_execute_json)
REQUEST(RemoteHostRequest, nola_core_remote_host_request_json)
REQUEST(LanDiscover, nola_core_lan_discover_json)
REQUEST(AutomationPlan, nola_core_automation_plan_json)
REQUEST(ApprovalWords, nola_core_approval_words_json)

POLL(ChildPumpPoll, NolaCoreChildPump, nola_core_child_pump_poll)
POLL(LlmStreamPoll, NolaCoreLlmStream, nola_core_llm_stream_poll)
POLL(AgentTurnPoll, NolaCoreAgentTurn, nola_core_agent_turn_poll)
POLL(RemoteHostStreamPoll, NolaCoreRemoteHostStream, nola_core_remote_host_stream_poll)

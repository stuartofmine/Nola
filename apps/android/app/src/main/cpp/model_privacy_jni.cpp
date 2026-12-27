// SPDX-License-Identifier: AGPL-3.0-only
#include "jni_bytes.h"

extern "C" JNIEXPORT jbyteArray JNICALL
Java_com_nola_llm_provider_ModelRequestPrivacy_redactJson(
    JNIEnv* env, jobject, jbyteArray input, jbyteArray credential, jstring endpoint
) {
    if (!credential || !endpoint) return nullptr;
    nola_jni::Bytes body(env, input);
    if (!body.data()) return nullptr;
    const auto size = env->GetArrayLength(credential);
    nola_jni::Bytes key(env, size ? credential : nullptr);
    if (size && !key.data()) return nullptr;
    const char* address = env->GetStringUTFChars(endpoint, nullptr);
    if (!address) return nullptr;
    char* result = nola_core_redact_model_request_for_endpoint(
        body.data(), body.size(), key.data(), static_cast<size_t>(size), address);
    env->ReleaseStringUTFChars(endpoint, address);
    return nola_jni::consume_json(env, result, nola_model_privacy_free);
}

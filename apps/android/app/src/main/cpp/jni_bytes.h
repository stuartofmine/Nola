// SPDX-License-Identifier: AGPL-3.0-only
#pragma once

#include <jni.h>
#include <cstdint>
#include <cstring>
#include "nola_core.h"

namespace nola_jni {

inline jbyteArray consume_json(JNIEnv* env, char* value, void (*release)(char*) = nola_core_free_c_string) {
    if (value == nullptr) {
        return nullptr;
    }
    const size_t size = std::strlen(value);
    if (size > INT32_MAX) {
        release(value);
        return nullptr;
    }
    const auto length = static_cast<jsize>(size);
    jbyteArray output = env->NewByteArray(length);
    if (output != nullptr && length > 0) {
        env->SetByteArrayRegion(
            output,
            0,
            length,
            reinterpret_cast<const jbyte*>(value)
        );
    }
    release(value);
    return output;
}

// Keep borrowed arrays alive only for the synchronous Core call. JNI_ABORT
// is correct for all inputs because the Core ABI takes const byte slices.
class Bytes {
    JNIEnv* env;
    jbyteArray array;
    jbyte* pinned;
    size_t len;

public:
    Bytes(JNIEnv* env, jbyteArray input)
        : env(env),
          array(input),
          pinned(input ? env->GetByteArrayElements(input, nullptr) : nullptr),
          len(input && pinned ? static_cast<size_t>(env->GetArrayLength(input)) : 0) {}
    Bytes(const Bytes&) = delete;
    Bytes& operator=(const Bytes&) = delete;
    ~Bytes() {
        if (pinned) env->ReleaseByteArrayElements(array, pinned, JNI_ABORT);
    }
    const uint8_t* data() const { return reinterpret_cast<const uint8_t*>(pinned); }
    size_t size() const { return len; }
};

}  // namespace nola_jni

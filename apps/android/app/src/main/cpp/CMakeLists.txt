cmake_minimum_required(VERSION 3.22.1)
project(nola_core_jni LANGUAGES C CXX)

set(NOLA_RUST_DIR "${CMAKE_CURRENT_SOURCE_DIR}/rust" CACHE PATH "Directory with one Rust archive per ABI")
set(NOLA_RUST_ARCHIVE "${NOLA_RUST_DIR}/${ANDROID_ABI}/libnola_core.a")
if(NOT EXISTS "${NOLA_RUST_ARCHIVE}")
    message(FATAL_ERROR "Missing Rust archive: ${NOLA_RUST_ARCHIVE}")
endif()

add_library(nola_core STATIC IMPORTED GLOBAL)
set_target_properties(nola_core PROPERTIES IMPORTED_LOCATION "${NOLA_RUST_ARCHIVE}")

add_library(nola_core_jni SHARED nola_core_jni.cpp model_privacy_jni.cpp)
target_include_directories(
    nola_core_jni
    PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/../../../../../../crates/nola-app/include"
)

find_library(android_log log)
find_library(android_lib android)
find_library(android_dl dl)
find_library(android_m m)

target_link_libraries(
    nola_core_jni
    PRIVATE
    nola_core
    ${android_log}
    ${android_lib}
    ${android_dl}
    ${android_m}
)

# Pinned official ggml-org/llama.cpp GitHub Release prebuilt runtime (fetched by Gradle).
set(NOLA_LLAMA_PREBUILT_DIR "" CACHE PATH "Directory populated by fetchLlamaAndroidRelease")
set(LLAMA_LIB_DIR "${NOLA_LLAMA_PREBUILT_DIR}/jniLibs/${ANDROID_ABI}")
set(LLAMA_INC_DIR "${NOLA_LLAMA_PREBUILT_DIR}/include")

add_library(ai-chat SHARED llama_binding/ai_chat.cpp)
target_include_directories(
    ai-chat
    PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/llama_binding"
)

if(ANDROID_ABI STREQUAL "arm64-v8a")
    add_library(llama_prebuilt SHARED IMPORTED)
    set_target_properties(llama_prebuilt PROPERTIES IMPORTED_LOCATION "${LLAMA_LIB_DIR}/libllama.so")

    add_library(ggml_prebuilt SHARED IMPORTED)
    set_target_properties(ggml_prebuilt PROPERTIES IMPORTED_LOCATION "${LLAMA_LIB_DIR}/libggml.so")

    add_library(ggml_base_prebuilt SHARED IMPORTED)
    set_target_properties(ggml_base_prebuilt PROPERTIES IMPORTED_LOCATION "${LLAMA_LIB_DIR}/libggml-base.so")

    target_include_directories(ai-chat PRIVATE "${LLAMA_INC_DIR}")
    target_link_libraries(
        ai-chat
        PRIVATE
        llama_prebuilt
        ggml_prebuilt
        ggml_base_prebuilt
        ${android_log}
        ${android_lib}
    )
else()
    # Non-arm64 ABIs (e.g. x86_64 emulator) compile cleanly as a stub without building llama.cpp from source.
    target_compile_definitions(ai-chat PRIVATE NOLA_LLAMA_STUB=1)
    target_link_libraries(
        ai-chat
        PRIVATE
        ${android_log}
        ${android_lib}
    )
endif()

#include <android/log.h>
#include <jni.h>
#include <algorithm>
#include <cmath>
#include <cstring>
#include <iomanip>
#include <sstream>
#include <string>
#include <unistd.h>
#include <vector>

#ifdef NOLA_LLAMA_STUB

extern "C" JNIEXPORT void JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_init(JNIEnv *, jobject, jstring) {}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_load(JNIEnv *, jobject, jstring) {
    __android_log_write(ANDROID_LOG_WARN, "ai-chat",
                        "Prebuilt llama.cpp Android release is arm64-v8a only; local inference unavailable on this ABI.");
    return 1;
}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_prepare(JNIEnv *, jobject, jint, jfloat, jint, jfloat) {
    return 1;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_systemInfo(JNIEnv *env, jobject) {
    return env->NewStringUTF("llama.cpp prebuilt runtime unavailable on this ABI (arm64-v8a only)");
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_benchModel(JNIEnv *env, jobject, jint, jint, jint, jint) {
    return env->NewStringUTF("Benchmark unavailable on this ABI (arm64-v8a only)");
}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_processSystemPrompt(JNIEnv *, jobject, jstring) {
    return 1;
}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_processUserPrompt(JNIEnv *, jobject, jstring, jint) {
    return 1;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_generateNextToken(JNIEnv *, jobject) {
    return nullptr;
}

extern "C" JNIEXPORT void JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_unload(JNIEnv *, jobject) {}

extern "C" JNIEXPORT void JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_shutdown(JNIEnv *, jobject) {}

#else

#include "ggml.h"
#include "ggml-backend.h"
#include "llama.h"
#include "logging.h"

namespace {

template<class T>
std::string join(const std::vector<T> &values, const std::string &delim) {
    std::ostringstream str;
    for (size_t i = 0; i < values.size(); i++) {
        str << values[i];
        if (i < values.size() - 1) { str << delim; }
    }
    return str.str();
}

struct OwnedChatMessage {
    std::string role;
    std::string content;
};

constexpr int N_THREADS_MIN        = 2;
constexpr int N_THREADS_MAX        = 4;
constexpr int N_THREADS_HEADROOM   = 2;

constexpr int DEFAULT_CONTEXT_SIZE = 8192;
constexpr int OVERFLOW_HEADROOM    = 4;
constexpr int BATCH_SIZE           = 512;

constexpr const char *ROLE_SYSTEM    = "system";
constexpr const char *ROLE_USER      = "user";
constexpr const char *ROLE_ASSISTANT = "assistant";

llama_model   *g_model   = nullptr;
llama_context *g_context = nullptr;
llama_batch    g_batch   = {};
llama_sampler *g_sampler = nullptr;

std::vector<OwnedChatMessage> g_chat_msgs;
llama_pos g_system_prompt_position = 0;
llama_pos g_current_position       = 0;

llama_pos          g_stop_generation_position = 0;
std::string        g_cached_token_chars;
std::ostringstream g_assistant_ss;

void batch_clear(llama_batch &batch) {
    batch.n_tokens = 0;
}

void batch_add(llama_batch &batch, llama_token id, llama_pos pos, llama_seq_id seq_id, bool logits) {
    const int32_t idx = batch.n_tokens;
    batch.token[idx]     = id;
    batch.pos[idx]       = pos;
    batch.n_seq_id[idx]  = 1;
    batch.seq_id[idx][0] = seq_id;
    batch.logits[idx]    = logits ? 1 : 0;
    batch.n_tokens       = idx + 1;
}

std::vector<llama_token> tokenize_text(const llama_model *model, const std::string &text, bool add_special, bool parse_special) {
    const llama_vocab *vocab = llama_model_get_vocab(model);
    const int32_t n_tokens_guess = static_cast<int32_t>(text.size()) + (add_special ? 2 : 0) + 8;
    std::vector<llama_token> tokens(std::max(16, n_tokens_guess));
    int32_t n = llama_tokenize(
        vocab,
        text.c_str(),
        static_cast<int32_t>(text.size()),
        tokens.data(),
        static_cast<int32_t>(tokens.size()),
        add_special,
        parse_special
    );
    if (n < 0) {
        tokens.resize(static_cast<size_t>(-n));
        n = llama_tokenize(
            vocab,
            text.c_str(),
            static_cast<int32_t>(text.size()),
            tokens.data(),
            static_cast<int32_t>(tokens.size()),
            add_special,
            parse_special
        );
    }
    if (n < 0) {
        return {};
    }
    tokens.resize(static_cast<size_t>(n));
    return tokens;
}

std::string token_to_piece(const llama_model *model, llama_token token) {
    const llama_vocab *vocab = llama_model_get_vocab(model);
    std::string piece(64, '\0');
    int32_t n = llama_token_to_piece(vocab, token, piece.data(), static_cast<int32_t>(piece.size()), 0, true);
    if (n < 0) {
        piece.resize(static_cast<size_t>(-n));
        n = llama_token_to_piece(vocab, token, piece.data(), static_cast<int32_t>(piece.size()), 0, true);
    }
    if (n <= 0) {
        return {};
    }
    piece.resize(static_cast<size_t>(n));
    return piece;
}

std::string apply_chat_template(const char *tmpl, const std::vector<OwnedChatMessage> &msgs, bool add_ass) {
    if (msgs.empty()) {
        return {};
    }
    std::vector<llama_chat_message> c_msgs;
    c_msgs.reserve(msgs.size());
    for (const auto &m : msgs) {
        c_msgs.push_back(llama_chat_message{m.role.c_str(), m.content.c_str()});
    }
    std::vector<char> buf(4096);
    int32_t n = llama_chat_apply_template(tmpl, c_msgs.data(), c_msgs.size(), add_ass, buf.data(), static_cast<int32_t>(buf.size()));
    if (n < 0) {
        return {};
    }
    if (n > static_cast<int32_t>(buf.size())) {
        buf.resize(static_cast<size_t>(n) + 1);
        n = llama_chat_apply_template(tmpl, c_msgs.data(), c_msgs.size(), add_ass, buf.data(), static_cast<int32_t>(buf.size()));
    }
    if (n <= 0) {
        return {};
    }
    return std::string(buf.data(), static_cast<size_t>(n));
}

std::string chat_add_and_format(const std::string &role, const std::string &content) {
    const char *tmpl = g_model ? llama_model_chat_template(g_model, nullptr) : nullptr;
    const std::string prev = apply_chat_template(tmpl, g_chat_msgs, false);
    g_chat_msgs.push_back(OwnedChatMessage{role, content});
    const std::string curr = apply_chat_template(tmpl, g_chat_msgs, role == ROLE_USER);
    if (curr.empty()) {
        return content;
    }
    std::string formatted = (curr.size() >= prev.size() && curr.compare(0, prev.size(), prev) == 0)
        ? curr.substr(prev.size())
        : curr;
    LOGi("%s: Formatted and added %s message", __func__, role.c_str());
    return formatted;
}

llama_context *init_context(llama_model *model, const int n_ctx = DEFAULT_CONTEXT_SIZE) {
    if (!model) {
        LOGe("%s: model cannot be null", __func__);
        return nullptr;
    }
    const int n_threads = std::max(
        N_THREADS_MIN,
        std::min(N_THREADS_MAX, static_cast<int>(sysconf(_SC_NPROCESSORS_ONLN)) - N_THREADS_HEADROOM)
    );
    LOGi("%s: Using %d threads", __func__, n_threads);

    llama_context_params ctx_params = llama_context_default_params();
    const int trained_context_size = llama_model_n_ctx_train(model);
    if (n_ctx > trained_context_size) {
        LOGw("%s: Model was trained with only %d context size! Enforcing %d context size...",
             __func__, trained_context_size, n_ctx);
    }
    ctx_params.n_ctx           = static_cast<uint32_t>(n_ctx);
    ctx_params.n_batch         = BATCH_SIZE;
    ctx_params.n_ubatch        = BATCH_SIZE;
    ctx_params.n_threads       = n_threads;
    ctx_params.n_threads_batch = n_threads;
    auto *context = llama_init_from_model(model, ctx_params);
    if (context == nullptr) {
        LOGe("%s: llama_init_from_model() returned null", __func__);
    }
    return context;
}

llama_sampler *new_sampler(float temp, int top_k, float top_p) {
    llama_sampler_chain_params sparams = llama_sampler_chain_default_params();
    llama_sampler *chain = llama_sampler_chain_init(sparams);
    if (top_k > 0) {
        llama_sampler_chain_add(chain, llama_sampler_init_top_k(top_k));
    }
    if (top_p > 0.0f && top_p < 1.0f) {
        llama_sampler_chain_add(chain, llama_sampler_init_top_p(top_p, 1));
    }
    if (temp <= 0.0f) {
        llama_sampler_chain_add(chain, llama_sampler_init_greedy());
    } else {
        llama_sampler_chain_add(chain, llama_sampler_init_temp(temp));
        llama_sampler_chain_add(chain, llama_sampler_init_dist(LLAMA_DEFAULT_SEED));
    }
    return chain;
}

std::string get_backend() {
    std::vector<std::string> backends;
    for (size_t i = 0; i < ggml_backend_reg_count(); i++) {
        auto *reg = ggml_backend_reg_get(i);
        std::string name = ggml_backend_reg_name(reg);
        if (name != "CPU") {
            backends.push_back(name);
        }
    }
    return backends.empty() ? "CPU" : join(backends, ",");
}

void reset_long_term_states(const bool clear_kv_cache = true) {
    g_chat_msgs.clear();
    g_system_prompt_position = 0;
    g_current_position       = 0;

    if (clear_kv_cache && g_context != nullptr) {
        llama_memory_clear(llama_get_memory(g_context), true);
    }
}

void reset_short_term_states() {
    g_stop_generation_position = 0;
    g_cached_token_chars.clear();
    g_assistant_ss.str("");
    g_assistant_ss.clear();
}

void shift_context() {
    const int n_discard = (g_current_position - g_system_prompt_position) / 2;
    if (n_discard <= 0) {
        return;
    }
    LOGi("%s: Discarding %d tokens", __func__, n_discard);
    llama_memory_seq_rm(llama_get_memory(g_context), 0, g_system_prompt_position, g_system_prompt_position + n_discard);
    llama_memory_seq_add(llama_get_memory(g_context), 0, g_system_prompt_position + n_discard, g_current_position, -n_discard);
    g_current_position -= n_discard;
    LOGi("%s: Context shifting done! Current position: %d", __func__, g_current_position);
}

int decode_tokens_in_batches(
        llama_context *context,
        llama_batch &batch,
        const std::vector<llama_token> &tokens,
        const llama_pos start_pos,
        const bool compute_last_logit = false) {
    LOGd("%s: Decode %d tokens starting at position %d", __func__, static_cast<int>(tokens.size()), start_pos);
    for (int i = 0; i < static_cast<int>(tokens.size()); i += BATCH_SIZE) {
        const int cur_batch_size = std::min(static_cast<int>(tokens.size()) - i, BATCH_SIZE);
        batch_clear(batch);

        if (start_pos + i + cur_batch_size >= static_cast<int>(llama_n_ctx(context)) - OVERFLOW_HEADROOM) {
            LOGw("%s: Current batch won't fit into context! Shifting...", __func__);
            shift_context();
        }

        for (int j = 0; j < cur_batch_size; j++) {
            const llama_token token_id = tokens[static_cast<size_t>(i + j)];
            const llama_pos position   = start_pos + i + j;
            const bool want_logit      = compute_last_logit && (static_cast<size_t>(i + j) == tokens.size() - 1);
            batch_add(batch, token_id, position, 0, want_logit);
        }

        const int decode_result = llama_decode(context, batch);
        if (decode_result) {
            LOGe("%s: llama_decode failed w/ %d", __func__, decode_result);
            return 1;
        }
    }
    return 0;
}

bool is_valid_utf8(const char *string) {
    if (!string) { return true; }
    const auto *bytes = reinterpret_cast<const unsigned char *>(string);
    int num;
    while (*bytes != 0x00) {
        if ((*bytes & 0x80) == 0x00) {
            num = 1;
        } else if ((*bytes & 0xE0) == 0xC0) {
            num = 2;
        } else if ((*bytes & 0xF0) == 0xE0) {
            num = 3;
        } else if ((*bytes & 0xF8) == 0xF0) {
            num = 4;
        } else {
            return false;
        }
        bytes += 1;
        for (int i = 1; i < num; ++i) {
            if ((*bytes & 0xC0) != 0x80) {
                return false;
            }
            bytes += 1;
        }
    }
    return true;
}

} // namespace

extern "C" JNIEXPORT void JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_init(JNIEnv *env, jobject /*unused*/, jstring nativeLibDir) {
    llama_log_set(aichat_android_log_callback, nullptr);

    const auto *path_to_backend = env->GetStringUTFChars(nativeLibDir, nullptr);
    LOGi("Loading backends from %s", path_to_backend);
    ggml_backend_load_all_from_path(path_to_backend);
    env->ReleaseStringUTFChars(nativeLibDir, path_to_backend);

    llama_backend_init();
    LOGi("Backend initiated; Log handler set.");
}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_load(JNIEnv *env, jobject, jstring jmodel_path) {
    llama_model_params model_params = llama_model_default_params();
    const auto *model_path = env->GetStringUTFChars(jmodel_path, nullptr);
    LOGd("%s: Loading model from: %s", __func__, model_path);

    auto *model = llama_model_load_from_file(model_path, model_params);
    env->ReleaseStringUTFChars(jmodel_path, model_path);
    if (!model) {
        return 1;
    }
    g_model = model;
    return 0;
}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_prepare(
        JNIEnv * /*env*/, jobject /*unused*/, jint context_size, jfloat temperature, jint top_k, jfloat top_p) {
    auto *context = init_context(g_model, context_size);
    if (!context) { return 1; }
    g_context = context;
    g_batch   = llama_batch_init(BATCH_SIZE, 0, 1);
    g_sampler = new_sampler(temperature, top_k, top_p);
    return 0;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_systemInfo(JNIEnv *env, jobject /*unused*/) {
    return env->NewStringUTF(llama_print_system_info());
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_benchModel(
        JNIEnv *env, jobject /*unused*/, jint pp, jint tg, jint pl, jint nr) {
    auto *context = init_context(g_model, pp);
    if (!context) {
        const auto *const err_msg = "Fail to init_context! Bench aborted.";
        LOGe("%s", err_msg);
        return env->NewStringUTF(err_msg);
    }

    auto pp_avg = 0.0;
    auto tg_avg = 0.0;
    auto pp_std = 0.0;
    auto tg_std = 0.0;

    for (int nri = 0; nri < nr; nri++) {
        batch_clear(g_batch);
        for (int i = 0; i < pp; i++) {
            batch_add(g_batch, 0, i, 0, false);
        }
        g_batch.logits[g_batch.n_tokens - 1] = 1;
        llama_memory_clear(llama_get_memory(context), false);

        const auto t_pp_start = ggml_time_us();
        if (llama_decode(context, g_batch) != 0) {
            LOGe("llama_decode() failed during prompt processing");
        }
        const auto t_pp_end = ggml_time_us();

        llama_memory_clear(llama_get_memory(context), false);
        const auto t_tg_start = ggml_time_us();
        for (int i = 0; i < tg; i++) {
            batch_clear(g_batch);
            for (int j = 0; j < pl; j++) {
                batch_add(g_batch, 0, i, j, true);
            }
            if (llama_decode(context, g_batch) != 0) {
                LOGe("llama_decode() failed during text generation");
            }
        }
        const auto t_tg_end = ggml_time_us();
        llama_memory_clear(llama_get_memory(context), false);

        const auto t_pp = double(t_pp_end - t_pp_start) / 1000000.0;
        const auto t_tg = double(t_tg_end - t_tg_start) / 1000000.0;
        const auto speed_pp = double(pp) / t_pp;
        const auto speed_tg = double(pl * tg) / t_tg;
        pp_avg += speed_pp;
        tg_avg += speed_tg;
        pp_std += speed_pp * speed_pp;
        tg_std += speed_tg * speed_tg;
    }

    llama_free(context);

    pp_avg /= double(nr);
    tg_avg /= double(nr);
    if (nr > 1) {
        pp_std = sqrt(pp_std / double(nr - 1) - pp_avg * pp_avg * double(nr) / double(nr - 1));
        tg_std = sqrt(tg_std / double(nr - 1) - tg_avg * tg_avg * double(nr) / double(nr - 1));
    } else {
        pp_std = 0;
        tg_std = 0;
    }

    char model_desc[128];
    llama_model_desc(g_model, model_desc, sizeof(model_desc));
    const auto model_size     = double(llama_model_size(g_model)) / 1024.0 / 1024.0 / 1024.0;
    const auto model_n_params = double(llama_model_n_params(g_model)) / 1e9;
    const auto backend        = get_backend();

    std::stringstream result;
    result << std::setprecision(3);
    result << "| model | size | params | backend | test | t/s |\n";
    result << "| --- | --- | --- | --- | --- | --- |\n";
    result << "| " << model_desc << " | " << model_size << "GiB | " << model_n_params << "B | "
           << backend << " | pp " << pp << " | " << pp_avg << " ± " << pp_std << " |\n";
    result << "| " << model_desc << " | " << model_size << "GiB | " << model_n_params << "B | "
           << backend << " | tg " << tg << " | " << tg_avg << " ± " << tg_std << " |\n";
    return env->NewStringUTF(result.str().c_str());
}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_processSystemPrompt(
        JNIEnv *env, jobject /*unused*/, jstring jsystem_prompt) {
    reset_long_term_states();
    reset_short_term_states();

    const auto *system_prompt = env->GetStringUTFChars(jsystem_prompt, nullptr);
    std::string formatted_system_prompt(system_prompt);
    const bool has_chat_template = g_model && llama_model_chat_template(g_model, nullptr) != nullptr;
    if (has_chat_template) {
        formatted_system_prompt = chat_add_and_format(ROLE_SYSTEM, system_prompt);
    }
    env->ReleaseStringUTFChars(jsystem_prompt, system_prompt);

    const auto system_tokens = tokenize_text(g_model, formatted_system_prompt, has_chat_template, has_chat_template);
    const int max_batch_size = static_cast<int>(llama_n_ctx(g_context)) - OVERFLOW_HEADROOM;
    if (static_cast<int>(system_tokens.size()) > max_batch_size) {
        LOGe("%s: System prompt too long for context! %d tokens, max: %d",
             __func__, static_cast<int>(system_tokens.size()), max_batch_size);
        return 1;
    }
    if (decode_tokens_in_batches(g_context, g_batch, system_tokens, g_current_position)) {
        LOGe("%s: llama_decode() failed!", __func__);
        return 2;
    }
    g_system_prompt_position = g_current_position = static_cast<llama_pos>(system_tokens.size());
    return 0;
}

extern "C" JNIEXPORT jint JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_processUserPrompt(
        JNIEnv *env, jobject /*unused*/, jstring juser_prompt, jint n_predict) {
    reset_short_term_states();
    if (g_context != nullptr && g_current_position > g_system_prompt_position) {
        llama_memory_seq_rm(llama_get_memory(g_context), 0, g_system_prompt_position, -1);
        g_current_position = g_system_prompt_position;
    }
    if (!g_chat_msgs.empty() && g_chat_msgs.front().role == ROLE_SYSTEM) {
        g_chat_msgs.resize(1);
    } else {
        g_chat_msgs.clear();
    }

    const auto *const user_prompt = env->GetStringUTFChars(juser_prompt, nullptr);
    std::string formatted_user_prompt(user_prompt);
    const bool has_chat_template = g_model && llama_model_chat_template(g_model, nullptr) != nullptr;
    if (has_chat_template) {
        formatted_user_prompt = chat_add_and_format(ROLE_USER, user_prompt);
    }
    env->ReleaseStringUTFChars(juser_prompt, user_prompt);

    auto user_tokens = tokenize_text(g_model, formatted_user_prompt, has_chat_template, has_chat_template);
    const int user_prompt_size = static_cast<int>(user_tokens.size());
    const int context_limit = (g_context ? static_cast<int>(llama_n_ctx(g_context)) : DEFAULT_CONTEXT_SIZE) - OVERFLOW_HEADROOM;
    const int max_batch_size = std::max(1, context_limit - g_current_position);
    if (user_prompt_size > max_batch_size) {
        const int skipped_tokens = user_prompt_size - max_batch_size;
        user_tokens.resize(static_cast<size_t>(max_batch_size));
        LOGw("%s: User prompt too long! Skipped %d tokens!", __func__, skipped_tokens);
    }
    if (decode_tokens_in_batches(g_context, g_batch, user_tokens, g_current_position, true)) {
        LOGe("%s: llama_decode() failed!", __func__);
        return 2;
    }
    g_current_position += static_cast<llama_pos>(user_tokens.size());
    g_stop_generation_position = g_current_position + n_predict;
    return 0;
}

extern "C" JNIEXPORT jstring JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_generateNextToken(JNIEnv *env, jobject /*unused*/) {
    const int context_limit = (g_context ? static_cast<int>(llama_n_ctx(g_context)) : DEFAULT_CONTEXT_SIZE) - OVERFLOW_HEADROOM;
    if (g_current_position >= context_limit) {
        LOGw("%s: Context full! Shifting...", __func__);
        shift_context();
    }
    if (g_current_position >= g_stop_generation_position) {
        LOGw("%s: STOP: hitting stop position: %d", __func__, g_stop_generation_position);
        return nullptr;
    }

    const llama_token new_token_id = llama_sampler_sample(g_sampler, g_context, -1);
    llama_sampler_accept(g_sampler, new_token_id);

    batch_clear(g_batch);
    batch_add(g_batch, new_token_id, g_current_position, 0, true);
    if (llama_decode(g_context, g_batch) != 0) {
        LOGe("%s: llama_decode() failed for generated token", __func__);
        return nullptr;
    }
    g_current_position++;

    if (llama_vocab_is_eog(llama_model_get_vocab(g_model), new_token_id)) {
        LOGd("id: %d, IS EOG! STOP.", new_token_id);
        chat_add_and_format(ROLE_ASSISTANT, g_assistant_ss.str());
        return nullptr;
    }

    g_cached_token_chars += token_to_piece(g_model, new_token_id);
    if (is_valid_utf8(g_cached_token_chars.c_str())) {
        jstring result = env->NewStringUTF(g_cached_token_chars.c_str());
        g_assistant_ss << g_cached_token_chars;
        g_cached_token_chars.clear();
        return result;
    }
    return env->NewStringUTF("");
}

extern "C" JNIEXPORT void JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_unload(JNIEnv * /*unused*/, jobject /*unused*/) {
    reset_long_term_states(false);
    reset_short_term_states();

    if (g_sampler != nullptr) {
        llama_sampler_free(g_sampler);
        g_sampler = nullptr;
    }
    if (g_batch.token != nullptr) {
        llama_batch_free(g_batch);
    }
    g_batch = {};
    if (g_context != nullptr) {
        llama_free(g_context);
        g_context = nullptr;
    }
    if (g_model != nullptr) {
        llama_model_free(g_model);
        g_model = nullptr;
    }
}

extern "C" JNIEXPORT void JNICALL
Java_com_arm_aichat_internal_InferenceEngineImpl_shutdown(JNIEnv *, jobject /*unused*/) {
    llama_backend_free();
}

#endif // NOLA_LLAMA_STUB

#include "conversation.h"
#include "embedding_engine.h"
#include <cstring>

// Each C API factory transfers ownership through an output pointer. Release
// handles in reverse order on every error path as well as after success.
template <class T, void (*Release)(T*)> struct Handle {
    T* ptr = nullptr;
    ~Handle() { if (ptr) Release(ptr); }
    Handle() = default;
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
};

#define CHECK(call) do { auto status = (call); if (status != kLiteRtLmStatusOk) return status; } while (false)

extern "C" int waft_litert_embed(const char* model, const char* text,
                                 float* output, size_t capacity, size_t* size) {
    Handle<LiteRtLmEmbeddingEngineSettings, litert_lm_embedding_engine_settings_delete> settings;
    Handle<LiteRtLmEmbeddingEngine, litert_lm_embedding_engine_delete> engine;
    Handle<LiteRtLmInputData, litert_lm_input_data_delete> input;
    Handle<LiteRtLmEmbeddingResponse, litert_lm_embedding_response_delete> response;
    CHECK(litert_lm_embedding_engine_settings_create(model, "cpu", nullptr, nullptr, &settings.ptr));
    CHECK(litert_lm_embedding_engine_settings_set_num_threads(settings.ptr, 2));
    CHECK(litert_lm_embedding_engine_create(settings.ptr, &engine.ptr));
    CHECK(litert_lm_input_data_create(kLiteRtLmInputDataTypeText, text, std::strlen(text), &input.ptr));
    const LiteRtLmInputData* inputs[] = {input.ptr};
    CHECK(litert_lm_embedding_engine_compute_embedding(engine.ptr, inputs, 1, nullptr, &response.ptr));
    const float* values = nullptr;
    CHECK(litert_lm_embedding_response_get_size(response.ptr, size));
    CHECK(litert_lm_embedding_response_get_values(response.ptr, &values));
    if (!values || *size == 0 || *size > capacity) return -1;
    std::memcpy(output, values, *size * sizeof(float));
    return 0;
}

extern "C" int waft_litert_chat(const char* model, const char* message,
                                char* output, size_t capacity, size_t* size) {
    Handle<LiteRtLmEngineSettings, litert_lm_engine_settings_delete> settings;
    Handle<LiteRtLmEngine, litert_lm_engine_delete> engine;
    Handle<LiteRtLmConversationConfig, litert_lm_conversation_config_delete> config;
    Handle<LiteRtLmConversation, litert_lm_conversation_delete> conversation;
    Handle<LiteRtLmJsonResponse, litert_lm_json_response_delete> response;
    CHECK(litert_lm_engine_settings_create(model, "cpu", nullptr, nullptr, &settings.ptr));
    Handle<LiteRtLmConversationOptionalArgs, litert_lm_conversation_optional_args_delete> args;
    CHECK(litert_lm_conversation_optional_args_create(&args.ptr));
    CHECK(litert_lm_conversation_optional_args_set_max_output_tokens(args.ptr, 128));
    CHECK(litert_lm_engine_create(settings.ptr, &engine.ptr));
    CHECK(litert_lm_conversation_config_create(&config.ptr));
    CHECK(litert_lm_conversation_create(engine.ptr, config.ptr, &conversation.ptr));
    CHECK(litert_lm_conversation_send_message(conversation.ptr, message, nullptr, args.ptr, &response.ptr));
    const char* json = nullptr;
    CHECK(litert_lm_json_response_get_string(response.ptr, &json));
    if (!json) return -1;
    *size = std::strlen(json);
    if (*size > capacity) return -1;
    std::memcpy(output, json, *size);
    return 0;
}

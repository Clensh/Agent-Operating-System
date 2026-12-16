// Linux x86-64 bridge. Defer to the normal runner for unsupported input.
// Node-API owns every JS value. Never call JS or retain a pointer after use.
#include "../node-input.h"
#include "aos_bytes.h"

static napi_value reduce(napi_env env, napi_callback_info info) {
    napi_value args[4], output;
    size_t argc = 4, len;
    uint32_t code, arg;
    uint8_t members[AOS_BYTE_MASK_SIZE];
    void *data;
    napi_valuetype kind;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 3 ||
        !integer(env, args[1], UINT8_MAX, &code) || napi_typeof(env, args[2], &kind) != napi_ok)
        return NULL;
    if (kind == napi_number) {
        if (!integer(env, args[2], UINT16_MAX, &arg)) return NULL;
    } else {
        if (!view(env, args[2], napi_uint8_array, sizeof(members), &data, &len) ||
            len != sizeof(members)) return NULL;
        // No borrowed pointer survives the next call into the VM.
        memcpy(members, data, sizeof(members));
    }
    if (!view(env, args[0], napi_uint8_array, UINT32_MAX, &data, &len)) return NULL;
    uint64_t value = kind == napi_number
        ? aos_reduce_bytes_v1(data, len, code, arg)
        : aos_classify_bytes_v1(data, len, code, members);
    if (value == UINT64_MAX || napi_create_double(env, (double)value, &output) != napi_ok)
        return NULL;
    return output;
}

enum layout { NUMBERS, MASKS, MIXED };

static napi_value batch(napi_env env, napi_callback_info info, enum layout kind) {
    napi_value args[4], storage, output;
    size_t argc = 4, size, len;
    void *data;
    union {
        uint32_t pairs[2 * AOS_MAX_BYTE_CHECKS];
        uint8_t masks[AOS_BYTE_SET_RECORD_SIZE * AOS_MAX_BYTE_CHECKS];
    } ops;
    uint64_t values[AOS_MAX_BYTE_CHECKS];
    const bool sets = kind != NUMBERS;
    const size_t width = sets ? AOS_BYTE_SET_RECORD_SIZE : 2;
    const napi_typedarray_type type = sets ? napi_uint8_array : napi_uint32_array;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != (kind == MIXED ? 3U : 2U) ||
        !view(env, args[1], type, width * AOS_MAX_BYTE_CHECKS, &data, &size) ||
        !size || size % width)
        return NULL;
    // The small copy supplies alignment even for an external ArrayBuffer.
    // No borrowed pointer survives the next call into the VM.
    if (sets) memcpy(ops.masks, data, size);
    else memcpy(ops.pairs, data, size * sizeof(*ops.pairs));
    size_t count = size / width;
    if (!view(env, args[0], napi_uint8_array, UINT32_MAX, &data, &len)) return NULL;
    uint32_t written;
    if (kind == MIXED) written = aos_check_many_v1(data, len, ops.masks, count, values);
    else if (sets) written = aos_classify_many_v1(data, len, ops.masks, count, values);
    else written = aos_reduce_many_v1(data, len, ops.pairs, count, values);
    if (written != count) return NULL;

    if (kind == MIXED) {
        // All reads are complete. Validate the entire destination before
        // writing, including for direct users of this private entry point.
        if (!view(env, args[2], napi_float64_array, count, &data, &len) || len != count)
            return NULL;
    } else if (napi_create_arraybuffer(env, count * sizeof(double), &data, &storage) != napi_ok)
        return NULL;
    for (size_t i = 0; i < count; ++i) {
        // Even the largest sum fits in 40 bits and is exact in binary64.
        double v = (double)values[i];
        memcpy((unsigned char *)data + i * sizeof(v), &v, sizeof(v));
    }
    if (kind == MIXED) return args[2];
    if (napi_create_typedarray(env, napi_float64_array, count, storage, 0, &output) != napi_ok)
        return NULL;
    return output;
}

static napi_value many(napi_env env, napi_callback_info info) {
    return batch(env, info, NUMBERS);
}

static napi_value sets(napi_env env, napi_callback_info info) {
    return batch(env, info, MASKS);
}

static napi_value mixed(napi_env env, napi_callback_info info) {
    return batch(env, info, MIXED);
}

NAPI_MODULE_INIT() {
    (void)exports;
    napi_value fn;
    napi_property_descriptor methods[] = {
        {.utf8name = "many", .method = many},
        {.utf8name = "sets", .method = sets},
        {.utf8name = "mixed", .method = mixed},
    };
    if (napi_create_function(env, "reduce", NAPI_AUTO_LENGTH, reduce, NULL, &fn) != napi_ok ||
        napi_define_properties(env, fn, sizeof(methods) / sizeof(*methods), methods) != napi_ok)
        return NULL;
    return fn;
}

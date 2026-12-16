// Linux x86-64 bridge. Defer to the normal runner for unsupported input.
// Node-API owns every JS value. Never call JS or retain a pointer after use.
#include "../node-input.h"
#include "aos_bytes.h"

static napi_value reduce(napi_env env, napi_callback_info info) {
    napi_value args[4], output;
    size_t argc = 4, len;
    uint32_t code, arg;
    void *data;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 3 ||
        !integer(env, args[1], UINT8_MAX, &code) || !integer(env, args[2], UINT16_MAX, &arg) ||
        !view(env, args[0], napi_uint8_array, UINT32_MAX, &data, &len))
        return NULL;

    uint64_t value = aos_reduce_bytes_v1(data, len, code, arg);
    if (value == UINT64_MAX || napi_create_double(env, (double)value, &output) != napi_ok)
        return NULL;
    return output;
}

static napi_value many(napi_env env, napi_callback_info info) {
    napi_value args[3], storage, output;
    size_t argc = 3, size, len;
    void *data;
    uint32_t ops[2 * AOS_MAX_BYTE_CHECKS];
    uint64_t values[AOS_MAX_BYTE_CHECKS];

    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 2 ||
        !view(env, args[1], napi_uint32_array, 2 * AOS_MAX_BYTE_CHECKS, &data, &size) ||
        !size || size % 2)
        return NULL;
    // The small copy supplies alignment even for an external ArrayBuffer.
    // No borrowed pointer survives the next call into the VM.
    memcpy(ops, data, size * sizeof(*ops));
    size_t count = size / 2;
    if (!view(env, args[0], napi_uint8_array, UINT32_MAX, &data, &len) ||
        aos_reduce_many_v1(data, len, ops, count, values) != count)
        return NULL;

    if (napi_create_arraybuffer(env, count * sizeof(double), &data, &storage) != napi_ok)
        return NULL;
    for (size_t i = 0; i < count; ++i) {
        // Even the largest sum fits in 40 bits and is exact in binary64.
        double v = (double)values[i];
        memcpy((unsigned char *)data + i * sizeof(v), &v, sizeof(v));
    }
    if (napi_create_typedarray(env, napi_float64_array, count, storage, 0, &output) != napi_ok)
        return NULL;
    return output;
}

NAPI_MODULE_INIT() {
    (void)exports;
    napi_value fn;
    napi_property_descriptor method = {.utf8name = "many", .method = many};
    if (napi_create_function(env, "reduce", NAPI_AUTO_LENGTH, reduce, NULL, &fn) != napi_ok ||
        napi_define_properties(env, fn, 1, &method) != napi_ok)
        return NULL;
    return fn;
}

// Linux x86-64 bridge. Defer to the normal runner for unsupported input.
// Node-API owns every JS value. Never call JS or retain a pointer after use.
#define NAPI_VERSION 8
#include <node_api.h>
#include "aos_bytes.h"

static bool integer(napi_env env, napi_value value, uint32_t maximum, uint32_t *out) {
    double number;
    if (napi_get_value_double(env, value, &number) != napi_ok ||
        !(number >= 0 && number <= maximum))
        return false;
    *out = (uint32_t)number;
    return number == *out;
}

static napi_value reduce(napi_env env, napi_callback_info info) {
    napi_value args[4], storage, output;
    size_t argc = 4, len = 0;
    uint32_t code, arg;
    bool valid;
    napi_typedarray_type type;
    void *data;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 3 ||
        !integer(env, args[1], UINT8_MAX, &code) || !integer(env, args[2], UINT16_MAX, &arg) ||
        napi_is_typedarray(env, args[0], &valid) != napi_ok || !valid ||
        napi_get_typedarray_info(env, args[0], &type, &len, NULL, &storage, NULL) != napi_ok ||
        type != napi_uint8_array || len > UINT32_MAX ||
        napi_is_arraybuffer(env, storage, &valid) != napi_ok || !valid ||
        napi_is_detached_arraybuffer(env, storage, &valid) != napi_ok || valid)
        return NULL;

    // The local handles keep the view and its non-shared backing store alive.
    // The returned pointer already includes the view's offset. The SDK requires
    // exclusive access while this synchronous read is in progress.
    if (napi_get_typedarray_info(env, args[0], NULL, &len, &data, NULL, NULL) != napi_ok)
        return NULL;
    uint64_t value = aos_reduce_bytes_v1(data, len, code, arg);
    if (value == UINT64_MAX || napi_create_double(env, (double)value, &output) != napi_ok)
        return NULL;
    return output;
}

NAPI_MODULE_INIT() {
    (void)exports;
    napi_value fn;
    if (napi_create_function(env, "reduce", NAPI_AUTO_LENGTH, reduce, NULL, &fn) != napi_ok)
        return NULL;
    return fn;
}

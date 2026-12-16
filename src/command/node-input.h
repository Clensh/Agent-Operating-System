#ifndef AGENT_OS_NODE_INPUT_H
#define AGENT_OS_NODE_INPUT_H

#define NAPI_VERSION 8
#include <node_api.h>
#include <string.h>

static bool integer(napi_env env, napi_value value, uint32_t maximum, uint32_t *out) {
    double number;
    if (napi_get_value_double(env, value, &number) != napi_ok ||
        !(number >= 0 && number <= maximum))
        return false;
    *out = (uint32_t)number;
    return number == *out;
}

// Keep the local handles alive. Check for an ordinary, attached backing store
// before taking the pointer, which already includes the view's byte offset.
static bool view(napi_env env, napi_value value, napi_typedarray_type expected,
                 size_t limit, void **data, size_t *len) {
    napi_value storage;
    bool valid;
    napi_typedarray_type type;
    if (napi_is_typedarray(env, value, &valid) != napi_ok || !valid ||
        napi_get_typedarray_info(env, value, &type, len, NULL, &storage, NULL) != napi_ok ||
        type != expected || *len > limit ||
        napi_is_arraybuffer(env, storage, &valid) != napi_ok || !valid ||
        napi_is_detached_arraybuffer(env, storage, &valid) != napi_ok || valid)
        return false;

    return napi_get_typedarray_info(env, value, NULL, len, data, NULL, NULL) == napi_ok &&
        *len <= limit && (!*len || *data);
}

#endif

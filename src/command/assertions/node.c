// An opaque, typed object owns the native handle. A worker can tear down
// its environment at any time, so cleanup must not require calling JS.
#include "../node-input.h"
#include <stdlib.h>
#include "aos_json.h"
#include "aos_records.h"

typedef struct {
    uint64_t handle;
    bool records;
    const napi_type_tag *owner;
} reference;

static const napi_type_tag tag = {0x8ff54ebec7aa44cb, 0x96a648ec05a32ffa};
static const uint8_t empty;

static napi_value fail(napi_env env, const char *why) {
    napi_throw_error(env, "ERR_AOS_CHECK", why);
    return NULL;
}

static napi_value bad_input(napi_env env) {
    napi_throw_type_error(env, "ERR_AOS_INPUT", "Expected an attached, unshared Uint8Array");
    return NULL;
}

static int release(reference *ref) {
    uint64_t id = ref->handle;
    ref->handle = 0;
    if (!id) return 0;
    return ref->records ? aos_records_close_v1(id) : aos_json_close_v1(id);
}

static void finalize(napi_env env, void *data, void *hint) {
    (void)env;
    (void)hint;
    release(data);
    free(data);
}

static reference *lookup(napi_env env, napi_value object) {
    bool tagged;
    void *state;
    if (napi_check_object_type_tag(env, object, &tag, &tagged) != napi_ok || !tagged ||
        napi_unwrap(env, object, &state) != napi_ok)
        return NULL;
    reference *ref = state;
    return ref && ref->owner == &tag ? ref : NULL;
}

static napi_value prepare(napi_env env, napi_callback_info info) {
    napi_value args[5], object;
    size_t argc = 5, size;
    uint32_t max_mib, option;
    bool records;
    void *bytes;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 4 ||
        napi_get_value_bool(env, args[0], &records) != napi_ok ||
        !integer(env, args[2], 16, &max_mib) || !max_mib ||
        !integer(env, args[3], UINT32_MAX, &option) ||
        (records && option != 0 && option != 10))
        return fail(env, "Invalid reference settings");
    if (napi_create_object(env, &object) != napi_ok ||
        napi_type_tag_object(env, object, &tag) != napi_ok)
        return fail(env, "Cannot create a reference");
    if (!view(env, args[1], napi_uint8_array, SIZE_MAX, &bytes, &size))
        return bad_input(env);
    uint64_t id = records ? aos_records_open_v1(bytes, size, max_mib, option)
                          : aos_json_open_v1(bytes, size, max_mib, option);
    if (!id) return fail(env, "Cannot compile reference within limits");

    reference *ref = malloc(sizeof(*ref));
    if (ref) {
        *ref = (reference){id, records, &tag};
        if (napi_wrap(env, object, ref, finalize, NULL, NULL) == napi_ok)
            return object;
        free(ref);
    }
    release(&(reference){id, records, &tag});
    return fail(env, "Cannot attach reference");
}

static napi_value compare(napi_env env, napi_callback_info info) {
    napi_value args[4], result;
    size_t argc = 4, size;
    uint32_t index;
    void *bytes;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 3 ||
        !integer(env, args[2], UINT32_MAX, &index))
        return fail(env, "Invalid comparison index");
    reference *ref = lookup(env, args[0]);
    if (!ref || !ref->handle || (ref->records && index))
        return fail(env, "Invalid reference or index");
    if (!view(env, args[1], napi_uint8_array, SIZE_MAX, &bytes, &size))
        return bad_input(env);
    // The Rust ABI requires a non-null address even for an empty slice.
    const void *input = size ? bytes : &empty;
    size_t pos = ref->records ? aos_records_check_v1(ref->handle, input, size)
                              : aos_json_check_v1(ref->handle, index, input, size);
    if (pos == SIZE_MAX || napi_create_double(env, (double)pos, &result) != napi_ok)
        return fail(env, "Invalid index, expired check or output over limit");
    return result;
}

static napi_value close_ref(napi_env env, napi_callback_info info) {
    napi_value args[2], result;
    size_t argc = 2;
    if (napi_get_cb_info(env, info, &argc, args, NULL, NULL) != napi_ok || argc != 1)
        return fail(env, "Expected a reference");
    reference *ref = lookup(env, args[0]);
    if (!ref || release(ref) != 0 || napi_get_undefined(env, &result) != napi_ok)
        return fail(env, "Cannot close reference");
    return result;
}

NAPI_MODULE_INIT() {
    napi_property_descriptor methods[] = {
        {.utf8name = "prepare", .method = prepare},
        {.utf8name = "compare", .method = compare},
        {.utf8name = "close", .method = close_ref},
    };
    if (napi_define_properties(env, exports, 3, methods) != napi_ok)
        return fail(env, "Cannot register native checks");
    return exports;
}

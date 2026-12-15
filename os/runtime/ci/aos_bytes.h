#ifndef AGENT_OS_BYTES_H
#define AGENT_OS_BYTES_H
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* 0 if equal, the one-based first differing position otherwise.
 * A missing or extra byte differs at the first missing position.
 * NULL with nonzero length or length above PTRDIFF_MAX returns SIZE_MAX.
 * Each nonempty buffer must be initialized, readable, contiguous and unchanged
 * in one allocation for the duration of this call. No ownership is transferred.
 * For public test data only. The comparison can stop at the first difference. */
size_t aos_compare_bytes_v1(const void *expected, size_t expected_len,
                            const void *actual, size_t actual_len);

#ifdef __cplusplus
}
#endif
#endif

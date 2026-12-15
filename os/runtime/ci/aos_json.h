#ifndef AGENT_OS_JSON_H
#define AGENT_OS_JSON_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Test data only. Callers must supply non-null readable byte ranges in a
 * single allocation. Keep each range unchanged for the duration of a call.
 * These functions are not constant-time. Use a single loaded library for
 * the lifetime of a handle. Never share a handle between processes.
 *
 * max_mib bounds each document (1..16). count=0 compiles one reference.
 * A positive count requires an array of exactly count documents. The whole
 * array must fit max_mib. Returns a nonzero handle, or 0 on failure.
 * The reference is copied. Release each successful handle exactly once. */
uint64_t aos_json_open_v1(const void *reference, size_t length,
                          uint32_t max_mib, uint32_t count);

/* index=0 for one reference, 1..count for a sequence. Order and coverage
 * belong to the test harness. The actual bytes are borrowed for this call.
 * Returns 0 on equality, a one-based byte position for a difference,
 * or SIZE_MAX for invalid arguments, an expired check or a stale handle.
 * A passing assertion requires exactly 0. */
size_t aos_json_check_v1(uint64_t handle, uint32_t index,
                         const void *actual, size_t length);

/* Returns 0 on success, -1 if invalid. A comparison that already acquired
 * its reference can finish after close. Later lookups fail. */
int32_t aos_json_close_v1(uint64_t handle);

#ifdef __cplusplus
}
#endif

#endif

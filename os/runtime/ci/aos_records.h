#ifndef AGENT_OS_RECORDS_H
#define AGENT_OS_RECORDS_H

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
 * max_mib bounds both inputs separately (1..16). delimiter is 10 (LF) or
 * 0 (NUL). Every record including the last must end with the delimiter.
 * Compile 1..1048576 records, each at most 65536 bytes before its delimiter.
 * The reference is copied. Returns a nonzero handle, or 0 on failure. */
uint64_t aos_records_open_v1(const void *reference, size_t length,
                             uint32_t max_mib, uint32_t delimiter);

/* The actual bytes are borrowed. Order is irrelevant. Duplicate counts,
 * empty records and all other bytes must match. Returns 0 on equality,
 * a one-based byte position for a difference, or SIZE_MAX for invalid
 * arguments, resource failure, an expired check or a stale handle. */
size_t aos_records_check_v1(uint64_t handle, const void *actual, size_t length);

/* Release each successful handle exactly once. Returns 0 on success,
 * -1 for an invalid handle. Active lookups can complete after close. */
int32_t aos_records_close_v1(uint64_t handle);

#ifdef __cplusplus
}
#endif

#endif

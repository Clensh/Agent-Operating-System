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

/* The result is exact. MIN, MAX, AND and OR may finish reading early
 * when no later byte can change the answer. SUM keeps the full integer.
 * Empty inputs return 0 for SUM, XOR, OR, COUNT and MAX and 255
 * for AND and MIN. Pass a byte for COUNT and 0 for the other reductions.
 * FIRST/LAST searches take (lo << 8) | hi, where 0 <= lo <= hi <= 255.
 * IN matches lo <= byte <= hi. OUT matches the complement. Return the
 * one-based position, or 0 for an empty buffer or no match. Searches can
 * finish early. Use public test data only.
 * Invalid op/arg, NULL with nonzero length or length above UINT32_MAX
 * or PTRDIFF_MAX returns UINT64_MAX. Same ownership rules as above. */
enum aos_reduction {
    AOS_SUM = 0, AOS_XOR = 1, AOS_OR = 2, AOS_AND = 3,
    AOS_COUNT = 4, AOS_MIN = 5, AOS_MAX = 6,
    AOS_FIRST_IN = 16, AOS_FIRST_OUT = 17, AOS_LAST_IN = 18, AOS_LAST_OUT = 19
};
uint64_t aos_reduce_bytes_v1(const void *data, size_t len, uint32_t op, uint32_t arg);

/* An arbitrary byte set. Start with 32 zero bytes and include each byte b
 * with members[b >> 3] |= 1u << (b & 7). Pass AOS_COUNT, AOS_FIRST_IN,
 * AOS_FIRST_OUT, AOS_LAST_IN or AOS_LAST_OUT. Search positions are one-based
 * or zero when absent. A null mask or invalid request returns UINT64_MAX.
 * All 32 mask bytes follow the same input rules and may overlap data. */
#define AOS_BYTE_MASK_SIZE 32
uint64_t aos_classify_bytes_v1(const void *data, size_t len, uint32_t op,
                              const uint8_t members[AOS_BYTE_MASK_SIZE]);

/* For 1 to 32 ordered operations, pass 2 * count consecutive uint32_t
 * values (operation, argument) and a separate writable buffer for count
 * uint64_t results. Inputs remain stable and cannot overlap the output.
 * Return count on success, or 0 without writing any results on invalid
 * operation, argument, length, null or misaligned array pointer. */
#define AOS_MAX_BYTE_CHECKS 32
uint32_t aos_reduce_many_v1(const void *data, size_t len, const uint32_t *operations,
                            size_t count, uint64_t *results);

/* Same limits, non-overlap rules and return convention as aos_reduce_many_v1.
 * Each record contains a one-byte classify opcode and 32 membership bytes.
 * Pack records consecutively with no padding. */
#define AOS_BYTE_SET_RECORD_SIZE (1 + AOS_BYTE_MASK_SIZE)
uint32_t aos_classify_many_v1(const void *data, size_t len, const uint8_t *operations,
                              size_t count, uint64_t *results);

/* Evaluate numeric and set checks together in request order. Same limits
 * and result rules as aos_reduce_many_v1. Every record is 33 bytes.
 * Numeric: one opcode, four little-endian argument bytes, then 28 zeros.
 * Set: AOS_BYTE_SET_FLAG | opcode, then the 32 membership bytes. */
#define AOS_BYTE_SET_FLAG 128u
uint32_t aos_check_many_v1(const void *data, size_t len, const uint8_t *operations,
                           size_t count, uint64_t *results);

#ifdef __cplusplus
}
#endif
#endif

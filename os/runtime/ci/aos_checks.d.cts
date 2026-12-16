/** Positions are one-based. An invalid invocation throws. */
export interface Reference {
  firstDifference(actual: Uint8Array, index?: number): number | null
  assertEqual(actual: Uint8Array, index?: number): void
  close(): void
}

/** A positive count selects a reference array indexed from 1 to count. */
export function json(data: Uint8Array, options?: { maxMiB?: number, count?: number }): Reference
/** Supply complete LF or NUL terminated records, including the last. */
export function records(data: Uint8Array, options?: { maxMiB?: number, delimiter?: 0 | 10 }): Reference

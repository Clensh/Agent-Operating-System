/** A prepared list accepts a private, fixed-length Uint8Array or Buffer.
 * Results are ordered. Positions start at one and zero denotes no match. */
export function batch(spec: string): (input: Uint8Array) => Float64Array
export const backend: 'node-api' | 'wasm' | 'none'

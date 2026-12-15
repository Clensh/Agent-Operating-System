'use strict'

// Explicit API only. No global method replacement or access to user callbacks.
const {isUint8Array} = require('node:util').types
const {backend, compute, many, storage, lengthOf} = require('./byte-kernel.cjs')
const FloatView = Float64Array
const View = Uint8Array
const simple = ['sum', 'xor', 'or', 'and', 'count', 'min', 'max']
const ranges = ['first-in', 'first-out', 'last-in', 'last-out']
const detached = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'detached')?.get
const {apply} = Reflect

function byte(s) {
    if (!s || s.length > 3) throw new TypeError('Expected a decimal byte')
    for (const c of s) {
        if (c < '0' || c > '9') throw new TypeError('Expected a decimal byte')
    }
    if (+s > 255) throw new TypeError('Expected a byte from 0 to 255')
    return +s
}

function decode(name) {
    const code = simple.indexOf(name)
    if (code >= 0 && code !== 4) return {code, arg: 0, initial: code === 3 || code === 5 ? 255 : 0}
    const parts = name.split('=')
    if (parts.length !== 2) throw new TypeError('Unknown byte operation')
    if (parts[0] === 'count') return {code: 4, arg: byte(parts[1]), initial: 0}
    const index = ranges.indexOf(parts[0])
    const interval = parts[1].split('..')
    if (index < 0 || interval.length > 2) throw new TypeError('Invalid byte range')
    const lo = byte(interval[0])
    const hi = interval.length === 2 ? byte(interval[1]) : lo
    if (lo > hi) throw new TypeError('Byte range is reversed')
    return {code: 16 + index, arg: (lo << 8) | hi, initial: 0}
}

function batch(spec) {
    if (typeof spec !== 'string' || spec.length > 1024) throw new TypeError('Expected a short list of byte operations')
    const names = spec.split(',', 33)
    if (names.length > 32) throw new TypeError('At most 32 operations per buffer')
    const ops = names.map(decode)
    const pairs = new Uint32Array(2 * ops.length)
    for (let i = 0; i < ops.length; i++) {
        pairs[2 * i] = ops[i].code
        pairs[2 * i + 1] = ops[i].arg
    }
    return function check(data) {
        const buffer = isUint8Array(data) && storage(data)
        if (!buffer || (detached && apply(detached, buffer, [])))
            throw new TypeError('Expected an attached, private, fixed-length Uint8Array')
        if (!detached) new View(buffer, 0, 0) // Older runtimes throw here on detachment.
        const n = lengthOf(data)
        if (n > 0xffffffff) throw new RangeError('Too many input bytes')
        if (many) {
            const values = many(data, pairs)
            if (values === undefined) throw new Error('Native batch rejected')
            return values
        }
        // On builds without add-ons the bounded WebAssembly kernel handles
        // each operation separately. Keep the same result and error contract.
        const values = new FloatView(ops.length)
        for (let i = 0; i < ops.length; i++) {
            const value = compute(data, n, ops[i], buffer, ops[i].code)
            if (value === undefined) throw new Error('Byte check failed')
            values[i] = value
        }
        return values
    }
}

module.exports = Object.freeze({batch, backend})

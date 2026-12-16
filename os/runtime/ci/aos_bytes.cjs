'use strict'

// Explicit API only. No global method replacement or access to user callbacks.
const {isUint8Array} = require('node:util').types
const {backend, compute, many, sets, together, storage, lengthOf} = require('./byte-kernel.cjs')
const FloatView = Float64Array
const View = Uint8Array
const copy = View.prototype.set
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

function interval(term) {
    const pair = term.split('..')
    if (pair.length > 2) throw new TypeError('Invalid byte range')
    const lo = byte(pair[0])
    const hi = pair.length === 2 ? byte(pair[1]) : lo
    if (lo > hi) throw new TypeError('Byte range is reversed')
    return [lo, hi]
}

function decode(name) {
    const code = simple.indexOf(name)
    if (code >= 0 && code !== 4) return {code, arg: 0, initial: code === 3 || code === 5 ? 255 : 0}
    const parts = name.split('=')
    if (parts.length !== 2) throw new TypeError('Unknown byte operation')
    if (parts[0] === 'count') return {code: 4, arg: byte(parts[1]), initial: 0}
    const index = ranges.indexOf(parts[0])
    const count = parts[0] === 'count-in' || parts[0] === 'count-out'
    if (index < 0 && !count) throw new TypeError('Unknown byte operation')
    const terms = parts[1].split('+')
    if (terms.length === 1 && !count) {
        const [lo, hi] = interval(terms[0])
        return {code: 16 + index, arg: (lo << 8) | hi, initial: 0}
    }
    const arg = new View(32)
    for (const term of terms) {
        const [lo, hi] = interval(term)
        for (let b = lo; b <= hi; b++) arg[b >> 3] |= 1 << (b & 7)
    }
    if (parts[0] === 'count-out') {
        for (let i = 0; i < 32; i++) arg[i] ^= 255
    }
    return {code: count ? 4 : 16 + index, arg, initial: 0}
}

function batch(spec) {
    if (typeof spec !== 'string' || spec.length > 1024) throw new TypeError('Expected a short list of byte operations')
    const names = spec.split(',', 33)
    if (names.length > 32) throw new TypeError('At most 32 operations per buffer')
    const ops = names.map(decode)
    const combined = together && ops.length > 1 && ops.some(op => op.code === 4 || op.code < 2)
        ? together(ops) : null
    const ordinary = many ? ops.filter(op => typeof op.arg === 'number') : []
    const pairs = ordinary.length ? new Uint32Array(2 * ordinary.length) : null
    for (let i = 0; i < ordinary.length; i++) {
        pairs[2 * i] = ordinary[i].code
        pairs[2 * i + 1] = ordinary[i].arg
    }
    const groups = sets && ops.length - ordinary.length > 1 ?
        ops.filter(op => typeof op.arg !== 'number') : []
    const packed = groups.length ? new View(33 * groups.length) : null
    for (let i = 0; i < groups.length; i++) {
        packed[i * 33] = groups[i].code
        apply(copy, packed, [groups[i].arg, i * 33 + 1])
    }
    return function check(data) {
        const buffer = isUint8Array(data) && storage(data)
        if (!buffer || (detached && apply(detached, buffer, [])))
            throw new TypeError('Expected an attached, private, fixed-length Uint8Array')
        if (!detached) new View(buffer, 0, 0) // Older runtimes throw here on detachment.
        const n = lengthOf(data)
        if (n > 0xffffffff) throw new RangeError('Too many input bytes')
        if (combined) return combined(data, n, buffer)
        let plain, selected
        if (pairs) {
            plain = many(data, pairs)
            if (plain === undefined) throw new Error('Native batch rejected')
            if (ordinary.length === ops.length) return plain
        }
        if (packed) {
            selected = sets(data, packed)
            if (selected === undefined) throw new Error('Native byte set batch rejected')
            if (!ordinary.length) return selected
        }
        // Merge in the original order. Separate searches and individual masks
        // use the single operation entry point.
        const values = new FloatView(ops.length)
        for (let i = 0, j = 0, k = 0; i < ops.length; i++) {
            const op = ops[i]
            const value = plain && typeof op.arg === 'number' ? plain[j++] :
                selected && typeof op.arg !== 'number' ? selected[k++] : compute(data, n, op, buffer, op.code)
            if (value === undefined) throw new Error('Byte check failed')
            values[i] = value
        }
        return values
    }
}

module.exports = Object.freeze({batch, backend})

'use strict'

// The optional preload and explicit batch API share one kernel per isolate.
const {join} = require('node:path')
const {readFileSync} = require('node:fs')
const {isArrayBuffer} = require('node:util').types
const {getOwnPropertyDescriptor: descriptor} = Object
const {apply} = Reflect
const proto = Object.getPrototypeOf(Uint8Array.prototype)
const bufferOf = Function.prototype.call.bind(descriptor(proto, 'buffer').get)
const lengthOf = Function.prototype.call.bind(descriptor(proto, 'length').get)
const resizable = descriptor(ArrayBuffer.prototype, 'resizable')?.get

function storage(view) {
    const buffer = bufferOf(view)
    if (isArrayBuffer(buffer) && !(resizable && apply(resizable, buffer, []))) return buffer
}

const get = Function.prototype.call.bind(WeakMap.prototype.get)
const put = Function.prototype.call.bind(WeakMap.prototype.set)
const octet = Function.prototype.call.bind(String.prototype.charCodeAt)
const masks = new WeakMap()
const Bytes = Uint8Array
const copy = proto.set

function argument(op) {
    if (typeof op.arg !== 'string') return op.arg
    let mask = get(masks, op)
    if (!mask) {
        mask = new Bytes(32)
        for (let b = 0; b < 32; b++) mask[b] = octet(op.arg, b)
        put(masks, op, mask)
    }
    return mask
}

function packOperations(ops) {
    const count = ops.length
    const packed = new Bytes(count * 33)
    for (let i = 0; i < count; i++) {
        const {code, arg} = ops[i]
        if (typeof arg === 'number') {
            packed[33 * i] = code
            for (let j = 0; j < 4; j++) packed[33 * i + 1 + j] = arg >>> (8 * j)
        } else {
            packed[33 * i] = code | 128
            apply(copy, packed, [arg, 33 * i + 1])
        }
    }
    return packed
}

let many, sets, together
let backend = 'none'
function kernel(View, proto) {
    if (process.platform === 'linux' && ['x64', 'arm64'].includes(process.arch) && !process.execArgv.includes('--no-addons')) {
        try {
            const native = require('./bytes.node')
            if (typeof native === 'function') {
                backend = 'node-api'
                many = native.many
                sets = native.sets
                const Result = Float64Array
                const clear = Result.prototype.fill
                const mixed = native.mixed
                if (typeof mixed === 'function') {
                    together = function prepare(ops) {
                        const packed = packOperations(ops)
                        // One private, fixed-length destination per plan. A
                        // successful call overwrites every slot before copying.
                        const array = new Result(ops.length)
                        return function check(self) {
                            const values = mixed(self, packed, array)
                            if (values === undefined) throw new Error('Native batch rejected')
                            try {
                                return new Result(values)
                            } finally {
                                apply(clear, array, [0])
                            }
                        }
                    }
                }
                return (self, _n, op, _buffer, code) => native(self, code, argument(op))
            }
        } catch { /* Optional on runtimes without Node-API support. */ }
    }
    const offsetOf = descriptor(proto, 'byteOffset').get
    const set = proto.set
    const module = new WebAssembly.Module(readFileSync(join(__dirname, 'bytes.wasm')))
    const {memory, start, reduce, mask_start, classify, request_start, output_start, extend} =
        new WebAssembly.Instance(module).exports
    const chunk = 65536
    const scratch = new View(memory.buffer, start(), chunk)
    if (typeof reduce !== 'function') return
    const members = typeof mask_start === 'function' && new View(memory.buffer, mask_start(), 32)
    if (typeof extend === 'function') {
        const Results = Float64Array
        const write = Results.prototype.set
        const program = new View(memory.buffer, request_start(), 33 * 32)
        const result = output_start()
        together = function prepare(ops) {
            // Search-only lists can finish early without staging a full input.
            if (!ops.some(op => op.code === 4 || op.code < 2)) return
            const count = ops.length
            const packed = packOperations(ops)
            const values = new Results(memory.buffer, result, count)
            return function check(self, n, buffer) {
                const out = new Results(count)
                if (n <= 4096) {
                    apply(set, scratch, [self])
                    for (let i = 0; i < count; i++) {
                        const {code, arg} = ops[i]
                        if (typeof arg === 'number') out[i] = reduce(code, arg, n)
                        else {
                            apply(set, members, [arg])
                            out[i] = classify(code, n)
                        }
                    }
                    return out
                }
                const base = apply(offsetOf, self, [])
                apply(set, program, [packed])
                for (let i = 0; i < n; i += chunk) {
                    const len = n - i < chunk ? n - i : chunk
                    apply(set, scratch, [len === n ? self : new View(buffer, base + i, len)])
                    if (!extend(count, len, i)) throw new Error('Invalid byte query result')
                }
                apply(write, out, [values])
                return out
            }
        }
    }
    backend = 'wasm'
    return function compute(self, n, op, buffer, code) {
        const arg = argument(op)
        const masked = typeof arg !== 'number'
        if (masked) {
            if (!members || typeof classify !== 'function') return
            apply(set, members, [arg])
        }
        const base = apply(offsetOf, self, [])
        let value = op.initial
        for (let i = 0; i < n;) {
            // Avoid copying 64 KiB for an early hit in either direction.
            const block = !i && code >= 16 && n > 1024 ? 64 : chunk
            const len = n - i < block ? n - i : block
            const offset = code >= 18 ? n - i - len : i
            // Use only typed-array intrinsics. No .subarray(), species calls,
            // user-defined properties, raw host pointers or borrowed memory.
            apply(set, scratch, [len === n ? self : new View(buffer, base + offset, len)])
            const part = masked ? classify(code, len) : reduce(code, arg, len)
            if (masked && part > len) return undefined
            i += len
            if (code >= 16) {
                if (part > len) return undefined
                if (part) return offset + part
                continue
            }
            switch (code) {
                case 0: case 4: value += part; break
                case 1: value ^= part; break
                case 2: value |= part; break
                case 3: value &= part; break
                case 5: if (part < value) value = part; break
                case 6: if (part > value) value = part; break
            }
            if ((value === 0 && (op.code === 3 || op.code === 5)) ||
                (value === 255 && (op.code === 2 || op.code === 6))) break
        }
        return value
    }
}

const compute = kernel(Uint8Array, proto)
module.exports = Object.freeze({backend, compute, many, sets, together, storage, lengthOf})

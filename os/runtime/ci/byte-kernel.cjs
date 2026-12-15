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

let many
let backend = 'none'
function kernel(View, proto) {
    if (process.platform === 'linux' && process.arch === 'x64' && !process.execArgv.includes('--no-addons')) {
        try {
            const native = require('./bytes.node')
            if (typeof native === 'function') {
                backend = 'node-api'
                many = native.many
                return (self, _n, op, _buffer, code) => native(self, code, op.arg)
            }
        } catch { /* Optional on runtimes without Node-API support. */ }
    }
    const offsetOf = descriptor(proto, 'byteOffset').get
    const set = proto.set
    const module = new WebAssembly.Module(readFileSync(join(__dirname, 'bytes.wasm')))
    const {memory, start, reduce} = new WebAssembly.Instance(module, {}).exports
    const chunk = 65536
    const scratch = new View(memory.buffer, start(), chunk)
    if (typeof reduce !== 'function') return
    backend = 'wasm'
    return function compute(self, n, op, buffer, code) {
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
            const part = reduce(code, op.arg, len)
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
module.exports = Object.freeze({backend, compute, many, storage, lengthOf})

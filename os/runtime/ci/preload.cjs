'use strict'

// Explicit --require only. Instrumented runs must see every callback.
const {resolve, join} = require('node:path')
const {readFileSync} = require('node:fs')
const {isArrayBuffer, isUint8Array} = require('node:util').types
const {defineProperty, getOwnPropertyDescriptor: descriptor, is} = Object
const {apply} = Reflect
const queries = ['every', 'some', 'findIndex', 'findLastIndex', 'find', 'findLast']
const ops = ['sum', 'xor', 'or', 'and', 'count', 'min', 'max', ...queries]
const hits = ops.map(() => 0)
let calls = 0, bytes = 0, fallback = 0

function eligible() {
    const {execArgv: args, env} = process
    if (env.NODE_OPTIONS || env.NODE_V8_COVERAGE || env.NYC_CONFIG || env.NODE_INSPECT_RESUME_ON_START) return false
    let found = false
    for (let i = 0; i < args.length; i++) {
        const arg = args[i]
        if (arg === '--require' || arg === '-r' || arg.startsWith('--require=')) {
            const name = arg.startsWith('--require=') ? arg.slice(10) : args[++i]
            if (!name || resolve(name) !== __filename) return false
            found = true
        } else {
            // Node's test workers also pass default coverage thresholds, an
            // inactive inspector port and repeated copies of our own preload.
            const option = arg.split('=', 1)[0]
            if (arg.startsWith('-r') || ['--import', '--loader', '--experimental-loader',
                '--permission', '--experimental-permission', '--env-file', '--env-file-if-exists',
                '--inspect', '--inspect-brk', '--inspect-wait', '--prof', '--cpu-prof', '--heap-prof',
                '--experimental-test-coverage', '--test-coverage', '--jitless', '--frozen-intrinsics'
            ].includes(option)) return false
        }
    }
    return found
}

let backend = 'none'
function kernel(View, proto) {
    if (process.platform === 'linux' && process.arch === 'x64' && !process.execArgv.includes('--no-addons')) {
        try {
            const native = require('./bytes.node')
            if (typeof native === 'function') {
                backend = 'node-api'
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

function enable() {
    if (!eligible()) return 'options'
    const View = Uint8Array
    const proto = Object.getPrototypeOf(View.prototype)
    const names = ['reduce', 'reduceRight', ...queries]
    for (const name of names) {
        const d = descriptor(proto, name)
        if (!d?.configurable || !d.writable || typeof d.value !== 'function' ||
            apply(Function.prototype.toString, d.value, []) !== 'function ' + name + '() { [native code] }') return 'modified'
    }
    const bufferOf = Function.prototype.call.bind(descriptor(proto, 'buffer').get)
    const lengthOf = Function.prototype.call.bind(descriptor(proto, 'length').get)
    const resizable = descriptor(ArrayBuffer.prototype, 'resizable')?.get
    const operation = require('./byte-callback.cjs')
    const compute = kernel(View, proto)
    if (!compute) return 'unavailable'

    // A one-parameter predicate and a two-parameter reducer have different
    // callback contracts. Never reuse one method's plan for the other.
    function handler(name) {
        const search = name !== 'reduce' && name !== 'reduceRight'
        const slot = search ? ops.indexOf(name) : -1
        const adjust = name === 'every' ? 1 : (name === 'findLast' || name === 'findLastIndex' ? 2 : 0)
        const minimum = search ? 1024 : 64
        function evaluate(self, args) {
            if (args.length < 1 || args.length > 2 || !isUint8Array(self)) return
            const n = lengthOf(self)
            if (n < minimum || n > 0xffffffff) return
            const op = operation(args[0])
            if (!op || (op.code >= 16) !== search) return
            if (!search && (args.length === 1 ? op.code === 4 : !is(args[1], op.initial))) return
            const buffer = bufferOf(self)
            if (!isArrayBuffer(buffer) || (resizable && apply(resizable, buffer, []))) return

            // EVERY asks for a counterexample. Reverse searches change only
            // the direction bit. The backend always returns a number on success.
            const value = compute(self, n, op, buffer, op.code ^ adjust)
            if (value !== undefined) {
                hits[search ? slot : op.code]++
                calls++
                bytes += n
            }
            return value
        }

        const target = proto[name]
        const wrapper = {
            [name](callback) {
                const value = evaluate(this, arguments)
                if (value === undefined) {
                    fallback++
                    return apply(target, this, arguments)
                }
                switch (name) {
                    case 'some': return value !== 0
                    case 'every': return value === 0
                    case 'findIndex': case 'findLastIndex': return value - 1
                    case 'find': case 'findLast': return value ? this[value - 1] : undefined
                    default: return value
                }
            }
        }
        return wrapper[name]
    }

    for (const name of names) {
        defineProperty(proto, name, {value: handler(name)})
    }
    return 'enabled'
}

let state
try { state = enable() } catch { state = 'unavailable' }
module.exports = Object.freeze({
    stats() {
        const operations = {}
        for (let i = 0; i < ops.length; i++) operations[ops[i]] = hits[i]
        return {enabled: state === 'enabled', state, backend, calls, bytes, fallback, operations}
    }
})

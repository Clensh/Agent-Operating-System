'use strict'

// Explicit --require only. Instrumented runs must see every callback.
const {resolve, join} = require('node:path')
const {readFileSync} = require('node:fs')
const {isArrayBuffer, isUint8Array} = require('node:util').types
const {defineProperty, getOwnPropertyDescriptor: descriptor, is} = Object
const {apply} = Reflect
const ops = ['sum', 'xor', 'or', 'and', 'count', 'min', 'max']
const hits = [0, 0, 0, 0, 0, 0, 0]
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
                return (self, _n, op) => native(self, op.code, op.arg)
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
    return function compute(self, n, op, buffer) {
        const base = apply(offsetOf, self, [])
        let value = op.initial
        for (let i = 0; i < n; i += chunk) {
            const len = n - i < chunk ? n - i : chunk
            // Use only typed-array intrinsics. No .subarray(), species calls,
            // user-defined properties, raw host pointers or borrowed memory.
            apply(set, scratch, [len === n ? self : new View(buffer, base + i, len)])
            const part = reduce(op.code, op.arg, len)
            switch (op.code) {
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
    const names = ['reduce', 'reduceRight']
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

    function dispatch(target, self, args) {
        if (isUint8Array(self) && (args.length === 1 || args.length === 2)) {
            const n = lengthOf(self)
            if (n >= 64 && n <= 0xffffffff) {
                const op = operation(args[0])
                if (op && (args.length === 1 ? op.code !== 4 : is(args[1], op.initial))) {
                    const buffer = bufferOf(self)
                    if (isArrayBuffer(buffer) && !(resizable && apply(resizable, buffer, []))) {
                        const value = compute(self, n, op, buffer)
                        if (value !== undefined) {
                            hits[op.code]++
                            calls++
                            bytes += n
                            return value
                        }
                    }
                }
            }
        }
        fallback++
        return apply(target, self, args)
    }

    for (const name of names) {
        defineProperty(proto, name, {value: new Proxy(proto[name], {__proto__: null, apply: dispatch})})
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

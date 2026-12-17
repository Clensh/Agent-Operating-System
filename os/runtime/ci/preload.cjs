'use strict'

// Explicit --require only. Instrumented runs must see every callback.
const {resolve} = require('node:path')
const {defineProperty, getOwnPropertyDescriptor: descriptor, is} = Object
const {apply} = Reflect
const queries = ['every', 'some', 'findIndex', 'findLastIndex', 'find', 'findLast']
const ops = ['sum', 'xor', 'or', 'and', 'count', 'min', 'max', ...queries]
const hits = ops.map(() => 0)
let calls = 0, edges = 0, bytes = 0, fallback = 0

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
            const option = arg.split('=', 1)[0].replaceAll('_', '-')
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

function enable() {
    if (!eligible()) return 'options'
    const octet = Function.prototype.call.bind(String.prototype.charCodeAt)
    const call = Function.prototype.call.bind(Function.prototype.call)
    const View = Uint8Array
    const proto = Object.getPrototypeOf(View.prototype)
    // The intrinsic reads the internal typed-array name. It never consults
    // a view's own Symbol.toStringTag or unwraps a proxy.
    const typeOf = Function.prototype.call.bind(descriptor(proto, Symbol.toStringTag).get)
    const names = ['reduce', 'reduceRight', ...queries]
    for (const name of names) {
        if (descriptor(View.prototype, name) !== undefined) return 'modified'
        const d = descriptor(proto, name)
        if (!d?.configurable || !d.writable || typeof d.value !== 'function' ||
            apply(Function.prototype.toString, d.value, []) !== 'function ' + name + '() { [native code] }') return 'modified'
    }
    const operation = require('./byte-callback.cjs')
    const {shortPlan} = operation
    const kernel = require('./byte-kernel.cjs')
    backend = kernel.backend
    const {compute, lengthOf, storage} = kernel
    if (!compute) return 'unavailable'

    // A one-parameter predicate and a two-parameter reducer have different
    // callback contracts. Never reuse one method's plan for the other.
    function handler(name) {
        const search = name !== 'reduce' && name !== 'reduceRight'
        const slot = search ? ops.indexOf(name) : -1
        const adjust = name === 'every' ? 1 : (name === 'findLast' || name === 'findLastIndex' ? 2 : 0)
        // Keep two distinct predicates that reached the backend on a
        // long view with this method. An early hit cannot promote one.
        let recent, earlier
        const longSearch = 1024
        let minimum = search ? longSearch : 64
        function evaluate(self, callback, count, initial) {
            if (count < 1 || count > 2 || typeOf(self) !== 'Uint8Array') return
            const n = lengthOf(self)
            if (n < minimum || n > 0xffffffff) return
            const op = search && n < longSearch
                ? shortPlan(callback, recent, earlier) : operation(callback)
            if (!op || (op.code >= 16) !== search) return
            if (!search && (count === 1 ? op.code === 4 : !is(initial, op.initial))) return
            const buffer = storage(self)
            if (!buffer) return

            // EVERY asks for a counterexample. Reverse searches change only
            // the direction bit. The backend always returns a number on success.
            const code = op.code ^ adjust
            let value
            if (search && n >= longSearch) {
                // A proven, side-effect-free comparison can often decide
                // immediately. Inspect only the requested end of this view.
                const masked = typeof op.arg === 'string'
                const low = masked ? 0 : op.arg >> 8
                const high = masked ? 0 : op.arg & 255
                const inside = (code & 1) === 0
                for (let i = 0; i < 24; i++) {
                    const at = code < 18 ? i : n - 1 - i
                    const byte = self[at]
                    const member = masked ? (octet(op.arg, byte >> 3) & (1 << (byte & 7))) !== 0 :
                        byte >= low && byte <= high
                    if (member === inside) {
                        value = at + 1
                        edges++
                        break
                    }
                }
            }
            if (value === undefined) {
                value = compute(self, n, op, buffer, code)
                if (search && n >= longSearch && value !== undefined && recent?.spelling !== op.spelling) {
                    earlier = recent
                    recent = op
                    minimum = 128
                }
            }
            if (value !== undefined) {
                hits[search ? slot : op.code]++
                calls++
                bytes += n
            }
            return value
        }

        const target = proto[name]
        const wrapper = {
            [name](callback, initial = undefined) {
                const count = arguments.length
                const value = evaluate(this, callback, count, count === 2 ? initial : undefined)
                if (value === undefined) {
                    fallback++
                    if (count === 1) return call(target, this, callback)
                    if (count === 2) return call(target, this, callback, initial)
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
        defineProperty(View.prototype, name, {value: handler(name), writable: true, configurable: true})
    }
    return 'enabled'
}

let state
try { state = enable() } catch { state = 'unavailable' }
module.exports = Object.freeze({
    stats() {
        const operations = {}
        for (let i = 0; i < ops.length; i++) operations[ops[i]] = hits[i]
        return {enabled: state === 'enabled', state, backend, calls, edges, bytes, fallback, operations}
    }
})

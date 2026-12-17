'use strict'

// Match exact arrow expressions with ordinary, distinct parameters.
// Read the engine's original source. Never execute, decompile or rewrite code.
// A regex here would overwrite the user's legacy RegExp match state.
const {isProxy} = require('node:util').types
const unbind = fn => Function.prototype.call.bind(fn)
const source = unbind(Function.prototype.toString)
const get = unbind(WeakMap.prototype.get)
const set = unbind(WeakMap.prototype.set)
const cache = new WeakMap()
const maxSource = 384
const octet = unbind(String.prototype.charCodeAt)
const slice = unbind(String.prototype.slice)
const startsWith = unbind(String.prototype.startsWith)
const endsWith = unbind(String.prototype.endsWith)
const binary = unbind(BigInt.prototype.toString)
const integer = BigInt
const number = Number
const {fromCharCode} = String
const all = (1n << 256n) - 1n

function letter(c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c === '_' || c === '$'
}

function wordChar(c) {
    return letter(c) || (c >= '0' && c <= '9')
}

function identify(s) {
    if (!s.length) return null
    const list = s[0] === '('
    let i = list ? 1 : 0
    function space() {
        while (i < s.length && (s[i] === ' ' || s[i] === '\n' || s[i] === '\r' || s[i] === '\t')) i++
    }
    function word() {
        space()
        let name = ''
        while (i < s.length) {
            const c = s[i]
            if (name.length ? wordChar(c) : letter(c)) name += c
            else break
            i++
        }
        space()
        return name
    }
    const a = word()
    if (!a || i >= s.length) return null
    let b
    if (list) {
        if (s[i] === ',') {
            i++
            b = word()
            if (!b || a === b) return null
        }
        if (i >= s.length || s[i++] !== ')') return null
        space()
    }
    if (i + 2 >= s.length || s[i++] !== '=' || s[i++] !== '>') return null
    let body = ''
    while (i < s.length) {
        const start = i
        space()
        if (i === s.length) break
        // Operators such as "typeof x" and "new X" can read external
        // names or run user code. Joining their tokens changes the program.
        if (i > start && body.length && wordChar(body[body.length - 1]) && wordChar(s[i])) return null
        body += s[i++]
    }
    if (!b) return predicate(a, body, false)
    // Code, identity and optional COUNT argument mirror aos_bytes.h.
    switch (body) {
        case a + '+' + b: return {code: 0, initial: 0, arg: 0}
        case a + '^' + b: return {code: 1, initial: 0, arg: 0}
        case a + '|' + b: return {code: 2, initial: 0, arg: 0}
        case a + '&' + b: return {code: 3, initial: 255, arg: 0}
        case a + '<' + b + '?' + a + ':' + b: return {code: 5, initial: 255, arg: 0}
        case a + '>' + b + '?' + a + ':' + b: return {code: 6, initial: 0, arg: 0}
    }
    const prefix = a + '+('
    if (startsWith(body, prefix) && endsWith(body, ')')) {
        const invert = endsWith(body, '?0:1)')
        const end = invert || endsWith(body, '?1:0)') ? -5 : -1
        return predicate(b, slice(body, prefix.length, end), true, invert)
    }
    // Both branches must return the bare accumulator or add exactly
    // one. Only the byte parameter may appear in the condition.
    const add = '?' + a + '+1:' + a
    const skip = '?' + a + ':' + a + '+1'
    const invert = endsWith(body, skip)
    if (!invert && !endsWith(body, add)) return null
    return predicate(b, slice(body, 0, -add.length), true, invert)
}

// Bits in the table are answers for byte values 0..255. Each input bit
// partitions it into adjacent low/high runs of length 1, 2, 4, ..., 128.
// AND copies the low half, OR copies the high half, XOR swaps them.
// Compose at most eight such steps when recognizing a new callback.
function project(table, op, operand) {
    for (let bit = 1; bit < 256; bit *= 2) {
        if (op === '&' ? (operand & bit) !== 0 : (operand & bit) === 0) continue
        const shift = integer(bit)
        const low = all / ((1n << shift) + 1n)
        const a = table & low
        const b = table & (all ^ low)
        if (op === '&') table = a | (a << shift)
        else if (op === '|') table = b | (b >> shift)
        else table = (a << shift) | (b >> shift)
    }
    return table
}

function comparison(op, bit) {
    switch (op) {
        case '===': return bit
        case '!==': return all ^ bit
        case '<': return bit - 1n
        case '>=': return all ^ (bit - 1n)
        case '<=': return 2n * bit - 1n
        case '>': return all ^ (2n * bit - 1n)
    }
}

// A comparison of a byte and a literal has exactly 256 possible inputs.
// Combine their truth tables with normal JS precedence. Reject the entire
// plan on anything outside this grammar, including a partial match.
function predicate(key, body, count, invert = false) {
    let i = 0
    function take(text) {
        if (!startsWith(body, text, i)) return false
        i += text.length
        return true
    }
    function literal() {
        let radix = 10
        if (take('0x') || take('0X')) radix = 16
        else if (take('0b') || take('0B')) radix = 2
        const digits = i
        let n = 0
        while (i < body.length) {
            const c = octet(body, i)
            let digit
            if (c >= 48 && c <= 57) digit = c - 48
            else if (c >= 65 && c <= 70) digit = c - 55
            else if (c >= 97 && c <= 102) digit = c - 87
            else break
            if (digit >= radix) return null
            n = n * radix + digit
            if (n > 255) return null
            i++
        }
        if (digits === i || (radix === 10 && i - digits > 1 && body[digits] === '0')) return null
        return n
    }
    function operator() {
        const start = i
        if (!take('===') && !take('!==') && !take('<=') && !take('>=') && !take('<') && !take('>')) return null
        return slice(body, start, i)
    }
    function atom() {
        // Require an explicit boolean expression inside the parentheses.
        // !b === 0 negates the byte itself and must stay in JavaScript.
        if (take('!(')) {
            const value = union()
            return value !== null && take(')') ? all ^ value : null
        }
        let bitwise, operand
        if (take('(')) {
            const start = i
            // JS equality binds more tightly than &, | or ^. Require
            // parentheses around the entire field before a comparison.
            if (take(key) && (take('&') || take('|') || take('^'))) {
                bitwise = body[i - 1]
                operand = literal()
                if (operand === null || !take(')')) return null
            } else {
                i = start
                const value = union()
                return take(')') ? value : null
            }
        } else if (!take(key)) {
            const n = literal()
            if (n === null) return null
            let op = operator()
            if (!op || !take(key)) return null
            if (op[0] === '<') op = '>' + slice(op, 1)
            else if (op[0] === '>') op = '<' + slice(op, 1)
            return comparison(op, 1n << integer(n))
        }
        const op = operator()
        if (!op) return null
        const n = literal()
        if (n === null) return null
        const flags = comparison(op, 1n << integer(n))
        return bitwise ? project(flags, bitwise, operand) : flags
    }
    function intersection() {
        let left = atom()
        while (left !== null && take('&&')) {
            const right = atom()
            if (right === null) return null
            left &= right
        }
        return left
    }
    function union() {
        let left = intersection()
        while (left !== null && take('||')) {
            const right = intersection()
            if (right === null) return null
            left |= right
        }
        return left
    }
    const truth = union()
    if (truth === null || i !== body.length) return null
    const mask = invert ? all ^ truth : truth
    if (count) {
        if (mask && (mask & (mask - 1n)) === 0n) return {code: 4, initial: 0, arg: index(mask)}
    } else {
        const contiguous = interval(mask, 16) || interval(all ^ mask, 17)
        if (contiguous) return contiguous
    }
    // A cached operation is public and frozen. Keep the 32 bytes immutable
    // even if a test imports this module and retains a reference to its plan.
    let arg = ''
    for (let b = 0n; b < 256n; b += 8n) arg += fromCharCode(number((mask >> b) & 255n))
    return {code: count ? 4 : 16, initial: 0, arg}
}

function index(bit) {
    return binary(bit, 2).length - 1
}

function interval(bits, code) {
    // Adding the lowest set bit to a single run leaves a power of two.
    if (!bits) return null
    const first = bits & -bits
    const end = bits + first
    if (end & (end - 1n)) return null
    return {code, initial: 0, arg: (index(first) << 8) | (index(end) - 1)}
}

// A loop can create the same inline arrow on every invocation. Reuse its
// last plan without filling the WeakMap with short-lived closures. Keep
// a small ring of successful spellings for loops running several checks.
// Neither a function nor its input or result goes into the ring.
const {freeze} = Object
const lookup = unbind(Map.prototype.get)
const save = unbind(Map.prototype.set)
const forget = unbind(Map.prototype.delete)
const recent = new Map()
const keys = new Array(16).fill(undefined)
let next = 0
let previous, plan, declined
module.exports = function operation(fn) {
    if (typeof fn !== 'function') return null
    const old = get(cache, fn)
    if (old !== undefined) return old
    if (isProxy(fn)) return null
    const s = source(fn)
    if (s === previous) return plan
    if (s === declined) return null
    if (s.length > maxSource) {
        set(cache, fn, null)
        return null
    }
    const prepared = lookup(recent, s)
    if (prepared) {
        previous = prepared.spelling
        plan = prepared
        return prepared
    }
    const matched = identify(s)
    const op = matched && freeze({...matched, spelling: s})
    if (op) {
        if (keys[next] !== undefined) forget(recent, keys[next])
        keys[next] = s
        next = (next + 1) % keys.length
        save(recent, s, op)
        previous = s
        plan = op
    } else {
        // Repeated closures can capture different values. Only remember
        // to delegate. Never cache a user callback or reuse its result.
        declined = s
    }
    set(cache, fn, op)
    return op
}

// A new closure can have the same proven source on every iteration.
// Use exact strings here. A miss does not parse the callback or change
// the cache that handles full-size inputs.
module.exports.shortPlan = function shortPlan(fn, recent, earlier) {
    if (typeof fn !== 'function' || isProxy(fn)) return null
    const cached = get(cache, fn)
    if (cached !== undefined) {
        if (!cached) return null
        if (cached === recent || cached.spelling === recent.spelling) return recent
        return earlier && (cached === earlier || cached.spelling === earlier.spelling)
            ? earlier
            : null
    }
    const s = source(fn)
    if (s === recent.spelling) return recent
    return earlier && s === earlier.spelling ? earlier : null
}

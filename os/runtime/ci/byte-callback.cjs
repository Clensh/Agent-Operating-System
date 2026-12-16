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

function letter(c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c === '_' || c === '$'
}

function wordChar(c) {
    return letter(c) || (c >= '0' && c <= '9')
}

function identify(s) {
    if (!s.length || s.length > 192) return null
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
    if (!b) return predicate(a, body)
    // Code, identity and optional COUNT argument mirror aos_bytes.h.
    switch (body) {
        case a + '+' + b: return {code: 0, initial: 0, arg: 0}
        case a + '^' + b: return {code: 1, initial: 0, arg: 0}
        case a + '|' + b: return {code: 2, initial: 0, arg: 0}
        case a + '&' + b: return {code: 3, initial: 255, arg: 0}
        case a + '<' + b + '?' + a + ':' + b: return {code: 5, initial: 255, arg: 0}
        case a + '>' + b + '?' + a + ':' + b: return {code: 6, initial: 0, arg: 0}
    }
    const prefix = a + '+(' + b + '==='
    if (body.length <= prefix.length) return null
    for (let j = 0; j < prefix.length; j++) if (prefix[j] !== body[j]) return null
    let n = 0
    i = prefix.length
    while (i < body.length && body[i] >= '0' && body[i] <= '9') {
        n = n * 10 + (body[i++] - '0')
        if (n > 255) return null
    }
    // Exact decimal spelling excludes octal literals and extra expressions.
    if (body === prefix + n + '?1:0)' || body === prefix + n + ')') {
        return {code: 4, initial: 0, arg: n}
    }
    return null
}

// Require the entire spelling, including both parameter references and
// decimal literals. The parser never resolves a closure or invokes the arrow.
function predicate(key, body) {
    let i = key.length
    function number() {
        while (i < body.length && (body[i] === '<' || body[i] === '>' || body[i] === '=' || body[i] === '!')) i++
        const start = i
        let n = 0
        while (i < body.length && body[i] >= '0' && body[i] <= '9') {
            n = n * 10 + (body[i++] - '0')
            if (n > 255) return -1
        }
        return i > start ? n : -1
    }
    const a = number()
    if (a < 0) return null
    switch (body) {
        case key + '===' + a: return range(a, a, false)
        case key + '!==' + a: return range(a, a, true)
        case key + '<' + a: return range(a, 255, true)
        case key + '>=' + a: return range(a, 255, false)
        case key + '>' + a: return range(0, a, true)
        case key + '<=' + a: return range(0, a, false)
    }
    i += 2 + key.length
    const b = number()
    if (b < a) return null
    if (body === key + '>=' + a + '&&' + key + '<=' + b) return range(a, b, false)
    if (body === key + '<' + a + '||' + key + '>' + b) return range(a, b, true)
    if (a + 1 < b) {
        if (body === key + '>' + a + '&&' + key + '<' + b) return range(a + 1, b - 1, false)
        if (body === key + '<=' + a + '||' + key + '>=' + b) return range(a + 1, b - 1, true)
    }
    return null
}

function range(lo, hi, outside) {
    return {code: outside ? 17 : 16, arg: (lo << 8) | hi, initial: 0}
}

// A loop can create the same inline arrow on every invocation. Reuse its
// last plan without filling the WeakMap with short-lived closures.
const {freeze} = Object
let previous, plan, declined
module.exports = function operation(fn) {
    if (typeof fn !== 'function') return null
    const old = get(cache, fn)
    if (old !== undefined) return old
    if (isProxy(fn)) return null
    const s = source(fn)
    if (s === previous) return plan
    if (s === declined) return null
    const op = identify(s)
    if (op) {
        previous = s
        plan = freeze(op)
    } else if (s.length <= 192) {
        // Repeated closures can capture different values. Only remember
        // to delegate. Never cache a user callback or reuse its result.
        declined = s
    }
    set(cache, fn, op)
    return op
}

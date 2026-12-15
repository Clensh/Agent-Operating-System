'use strict'

// Match only these expression bodies on two ordinary, distinct parameters.
// Read the engine's original source. Never execute, decompile or rewrite code.
// A regex here would overwrite the user's legacy RegExp match state.
const {isProxy} = require('node:util').types
const unbind = fn => Function.prototype.call.bind(fn)
const source = unbind(Function.prototype.toString)
const get = unbind(WeakMap.prototype.get)
const set = unbind(WeakMap.prototype.set)
const cache = new WeakMap()

function identify(s) {
    if (s.length > 192 || s[0] !== '(') return null
    let i = 1
    function space() {
        while (i < s.length && (s[i] === ' ' || s[i] === '\n' || s[i] === '\r' || s[i] === '\t')) i++
    }
    function word() {
        space()
        let name = ''
        while (i < s.length) {
            const c = s[i]
            if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c === '_' || c === '$' ||
                (name.length > 0 && c >= '0' && c <= '9')) name += c
            else break
            i++
        }
        space()
        return name
    }
    const a = word()
    if (!a || i >= s.length || s[i++] !== ',') return null
    const b = word()
    if (!b || a === b || i >= s.length || s[i++] !== ')') return null
    space()
    if (i + 2 >= s.length || s[i++] !== '=' || s[i++] !== '>') return null
    let body = ''
    while (i < s.length) {
        space()
        if (i < s.length) body += s[i++]
    }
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

// A loop can create the same inline arrow on every invocation. Reuse its
// last plan without filling the WeakMap with short-lived closures.
const {freeze} = Object
let previous, plan
module.exports = function operation(fn) {
    if (typeof fn !== 'function') return null
    const old = get(cache, fn)
    if (old !== undefined) return old
    if (isProxy(fn)) return null
    const s = source(fn)
    if (s === previous) return plan
    const op = identify(s)
    if (op) {
        previous = s
        plan = freeze(op)
    }
    set(cache, fn, op)
    return op
}

'use strict'
// Invoked by check-runners in a disposable Node project. Compare the exact
// integer results, observed calls, exceptional paths and fallback decisions.
const {test, mock} = require('node:test')
const assert = require('node:assert/strict')
const {join} = require('node:path')
const {stats} = require(join(process.env.AOS_BYTES_SDK, 'preload.cjs'))
const bytes = Buffer.alloc(131180, 255).subarray(37, 131110)
bytes[1] = 0
const add = (a, b) => a + b
const total = (bytes.length - 1) * 255

test('each reduction sees just the requested slice, including partial blocks', () => {
    const input = new Uint8Array(131090)
    for (let i = 0; i < input.length; i++) input[i] = (i * 13 + (i >> 7)) & 255
    const cases = [
        [add, 0],
        [(a, b) => a ^ b, 0],
        [(a, b) => a | b, 0],
        [(a, b) => a & b, 255],
        [(sum, x) => sum + (x === 10 ? 1 : 0), 0],
        [(min, x) => min < x ? min : x, 255],
        [(max, x) => max > x ? max : x, 0],
    ]
    const sizes = [64, 65, 127, 128, 272, 1024, 1025, 65535, 65536, 65537, 131073]
    const before = stats()
    for (const n of sizes) {
        const data = input.subarray(13, n + 13)
        for (const [fn, seed] of cases) {
            let expected = seed
            for (const byte of data) expected = fn(expected, byte)
            assert.equal(data.reduce(fn, seed), expected)
            assert.equal(data.reduceRight(fn, seed), expected)
        }
    }
    const after = stats()
    assert.equal(after.enabled, true)
    assert.equal(after.calls - before.calls, cases.length * sizes.length * 2)
    assert.equal(after.bytes - before.bytes, sizes.reduce(add, 0) * cases.length * 2)
})

test('fallback preserves callbacks, exceptions, seeds and mutable backing stores', () => {
    const before = stats().calls
    const seen = mock.fn(add)
    const piece = bytes.subarray(0, 2048)
    assert.equal(piece.reduce(seen, 0), 2047 * 255)
    assert.equal(seen.mock.callCount(), piece.length)
    let count = 0
    const copy = Buffer.from(bytes)
    const side = (a, b, i, data) => { count++; if (i === 0) data[3] = 0; return a + b }
    assert.equal(copy.reduce(side, 0), total - 255)
    assert.equal(count, bytes.length)
    assert.equal(piece.reduce(add, 'prefix').slice(0, 10), 'prefix2550')
    assert.equal(bytes.reduce(add, -6), total - 6)
    assert.equal(piece.reduce((a, b) => a + (b === 0)), 256)
    assert.throws(() => bytes.reduce(() => { throw Error('sentinel') }, 0), /sentinel/)
    assert.throws(() => new Proxy(bytes, {}).reduce(add, 0), TypeError)
    assert.throws(() => new Uint8Array().reduce(add), TypeError)
    assert.throws(() => bytes.reduce(null, 0), TypeError)
    assert.equal(new Int8Array(2048).fill(-1).reduce(add, 0), -2048)
    const fixed = new Uint8Array(2048)
    structuredClone(fixed.buffer, {transfer: [fixed.buffer]})
    assert.throws(() => fixed.reduce(add, 0), TypeError)
    for (const store of [new SharedArrayBuffer(2048), new ArrayBuffer(2048, {maxByteLength: 4096})]) {
        assert.equal(new Uint8Array(store).fill(5).reduce(add, 0), 10240)
    }
    assert.equal(stats().calls, before)
})

test('classification preserves match state and avoids user accessors', () => {
    const data = new Uint8Array(bytes)
    for (const key of ['length', 'byteOffset', 'buffer', 'byteLength', 'constructor']) {
        Object.defineProperty(data, key, {get() { throw Error('getter ' + key) }})
    }
    const before = stats().calls
    ;/^(first)(second)/.test('firstsecond')
    const actual = data.reduce((sum, byte) => sum + byte)
    const capture = RegExp.$1
    assert.equal(actual, total)
    assert.equal(capture, 'first')
    assert.equal(stats().calls, before + 1)
    assert.equal(Uint8Array.prototype.reduce.name, 'reduce')
    assert.equal(Uint8Array.prototype.reduce.length, 1)
    assert.throws(() => new Uint8Array.prototype.reduce(), TypeError)
})

test('plans stay immutable and new closures keep the selected operation', () => {
    const classify = require(join(process.env.AOS_BYTES_SDK, 'byte-callback.cjs'))
    const op = classify(add)
    assert.throws(() => { op.code = 1 }, TypeError)
    assert.throws(() => { op.initial = 1 }, TypeError)
    const input = new Uint8Array(64).fill(2)
    const before = stats().calls
    for (let i = 0; i < 10; i++) {
        assert.equal(input.reduce((s, b) => s + b, 0), 128)
    }
    assert.equal(stats().calls, before + 10)
    assert.equal(input.subarray(0, 63).reduce(add, 0), 126)
    assert.equal(stats().calls, before + 10)
})

test('the installed backend validates input types even when called directly', () => {
    const backend = process.platform === 'linux' && process.arch === 'x64' &&
        !process.execArgv.includes('--no-addons') ? 'node-api' : 'wasm'
    assert.equal(stats().backend, backend)
    if (backend !== 'node-api') return
    const reduce = require(join(process.env.AOS_BYTES_SDK, 'bytes.node'))
    assert.equal(reduce(bytes, 0, 0), total)
    assert.equal(reduce(new Uint8Array(), 3, 0), 255)
    const old = new Uint8Array(128)
    structuredClone(old.buffer, {transfer: [old.buffer]})
    for (const bad of [old, new Uint8Array(new SharedArrayBuffer(2048)), new Int8Array(4),
        new DataView(new ArrayBuffer(16)), {}, null, new Proxy(bytes, {})]) {
        assert.equal(reduce(bad, 0, 0), undefined)
    }
    for (const bad of [NaN, -1, 0.3, 256, Infinity, '0', 2 ** 32, null, {}, 0n]) {
        assert.equal(reduce(bytes, bad, 0), undefined)
        assert.equal(reduce(bytes, 4, bad), undefined)
    }
    assert.equal(reduce(bytes, 0, 1), undefined)
    assert.equal(reduce(bytes, 7, 0), undefined)
    assert.equal(reduce(bytes), undefined)
})

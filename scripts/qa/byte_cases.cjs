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

test('byte predicates preserve results, direction, view offsets and signed boundaries', () => {
    const data = Buffer.alloc(3 * 65536 + 181, 65).subarray(73, -45)
    data[65536] = 9
    data[data.length - 65537] = 230
    data[114] = 127
    const methods = ['every', 'some', 'findIndex', 'findLastIndex', 'find', 'findLast']
    const predicates = [
        b => b === 9, (x) => x !== 65, x => x >= 127, x => x < 9,
        x => x <= 128, x => x > 200, b => b === 255, b => b >= 0 && b <= 255,
        value => value >= 32 && value <= 126, x => x < 32 || x > 126,
        b => b >= 65 && b <= 65, x => x < 0 || x > 255,
        n => n > 64 && n < 128, n => n <= 0 || n >= 250,
    ]
    const before = stats()
    for (const predicate of predicates) {
        for (const name of methods) {
            // The closure with a captured variable must use the ordinary callback.
            const reference = data[name](b => predicate(b))
            assert.equal(data[name](predicate, {}), reference, name + ' ' + predicate)
        }
    }
    const after = stats()
    for (const name of methods) assert.equal(after.operations[name] - before.operations[name], predicates.length)
    assert.equal(after.calls - before.calls, methods.length * predicates.length)
    assert.equal(after.bytes - before.bytes, methods.length * predicates.length * data.length)
    ;/^(first)(second)/.test('firstsecond')
    const index = data.findLastIndex(octet => octet >= 229 && octet <= 231)
    const capture = RegExp.$1
    assert.equal(index, data.length - 65537)
    assert.equal(capture, 'first')
})

test('fallback keeps arbitrary predicates, short circuits and exceptional calls intact', () => {
    const data = new Uint8Array(4096).fill(65)
    const match = b => b === 65
    assert.equal(data.findIndex(match), 0)
    const before = stats().calls
    const calls = []
    const receiver = {}
    assert.equal(data.findIndex(function (v, i, a) {
        calls.push(i)
        assert.equal(this, receiver)
        if (!i) a[2] = 0
        return !v
    }, receiver), 2)
    assert.deepEqual(calls, [0, 1, 2])
    const seen = mock.fn(match)
    assert.equal(data.findLastIndex(seen), data.length - 1)
    assert.equal(seen.mock.callCount(), 1)
    const both = (a, b) => a + b
    assert.equal(data.some(both), true)
    assert.equal(data.reduce(match, 65), false)
    // Identical source text can close over different values. Only the
    // decision to delegate may be reused, never the closure or its answer.
    for (const limit of [65, 66, 0, 40]) {
        assert.equal(data.some(x => x === limit), limit === 65 || limit === 0)
    }
    const cutoff = 2
    assert.equal(data.every(b => b >= cutoff), false)
    assert.equal(data.some(x => x === 256), false)
    assert.equal(data.some(b => b > 128 && b < 129), false)
    assert.equal(data.some(match, 1, 2), true)
    assert.equal(data.some(x => x === 0xff), false)
    assert.equal(data.some(x => x === 0 || x === 255), true)
    assert.equal(data.some(x => x /* space */ === 0), true)
    assert.equal(data.some(x => x < 65 || x > 5), true)
    // Whitespace between identifiers must not change token boundaries.
    const extra = 1
    assert.equal(data.some(typeofextra => typeof extra === 65), false)
    assert.equal(data.reduce((n, typeofextra) => n + (typeof extra === 65), 0), 0)
    let observed = 0
    function Read() { observed++ }
    assert.equal(data.some(newRead => new Read === 65), false)
    assert.equal(observed, data.length)
    assert.equal(data.some(async x => x === 22), true)
    assert.equal(new Int8Array(4096).fill(-1).every(b => b < 0), true)
    assert.equal(data.subarray(0, 1).some(match), true)
    assert.throws(() => data.every(() => { throw Error('sentinel') }), /sentinel/)
    assert.throws(() => data.some(undefined), TypeError)
    assert.throws(() => new Proxy(data, {}).find(match), TypeError)
    const fixed = new Uint8Array(4096)
    structuredClone(fixed.buffer, {transfer: [fixed.buffer]})
    assert.throws(() => fixed.every(match), TypeError)
    for (const store of [new SharedArrayBuffer(4096), new ArrayBuffer(4096, {maxByteLength: 8192})]) {
        assert.equal(new Uint8Array(store).fill(65).every(match), true)
    }
    assert.equal(stats().calls, before)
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
    for (const key of ['length', 'byteOffset', 'buffer', 'byteLength', 'constructor', Symbol.toStringTag]) {
        Object.defineProperty(data, key, {get() { throw Error('getter ' + String(key)) }})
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

test('immediate decisions do not cross the adapter boundary or inspect the wrong end', () => {
    const data = Buffer.alloc(32784, 66).subarray(3, 32780)
    data[0] = 4
    data[data.length - 1] = 254
    const before = stats()
    assert.equal(data.findIndex(b => b === 4), 0)
    assert.equal(data.findLastIndex(b => b >= 127), data.length - 1)
    assert.equal(data.every(b => b >= 32 && b <= 127), false)
    assert.equal(data.some(b => b < 9), true)
    assert.equal(data.find(b => b < 5), 4)
    assert.equal(data.findLast(b => b !== 66), 254)
    assert.equal(data.some(b => b === 99), false)
    assert.equal(data.findIndex(b => b > 240), data.length - 1)
    assert.equal(data.findLastIndex(b => b < 31), 0)
    const after = stats()
    assert.equal(after.edges - before.edges, 6)
    assert.equal(after.calls - before.calls, 9)
})

test('compiled checks stay ordered across calls and reject unstable or malformed inputs', () => {
    const {batch, backend} = require(join(process.env.AOS_BYTES_SDK, 'aos_bytes.cjs'))
    assert.equal(backend, stats().backend)
    const run = batch('sum,count=255,min,max,xor,and,or,first-in=0,last-in=0,first-out=255..255,sum')
    const result = run(bytes)
    assert.ok(result instanceof Float64Array)
    assert.deepEqual([...result], [total, bytes.length - 1, 0, 255, 0, 0, 255, 2, 2, 2, total])
    assert.deepEqual([...run(new Uint8Array())], [0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 0])
    result[0] = 4
    assert.equal(run(bytes)[0], total)
    assert.deepEqual([...batch(Array(32).fill('count=0').join(','))(bytes)], Array(32).fill(1))
    for (const spec of [null, [], '', ',sum', 'sum,', 'sum,constructor', 'or=1', 'count',
        'count=-1', 'count=256', 'count=1e1', 'first-in=..5', 'last-out=3..2',
        'last-in=1..2..3', 'count=1..2', Array(33).fill('max').join(',')]) {
        assert.throws(() => batch(spec), TypeError)
    }
    const detached = new Uint8Array(8)
    structuredClone(detached.buffer, {transfer: [detached.buffer]})
    for (const invalid of [detached, new Uint8Array(new SharedArrayBuffer(2048)),
        new Uint8Array(new ArrayBuffer(16, {maxByteLength: 32})), new Uint32Array(2),
        new Proxy(bytes, {}), null, []]) assert.throws(() => run(invalid), TypeError)
    if (backend !== 'node-api') return
    const {many} = require(join(process.env.AOS_BYTES_SDK, 'bytes.node'))
    const codes = new Uint32Array([0, 0, 4, 0])
    assert.deepEqual([...many(bytes, codes)], [total, 1])
    for (const invalid of [null, [0, 0], new Uint32Array(), new Uint32Array(3),
        new Uint32Array(66), new Uint32Array([0, 0, 4, 256]), new Uint32Array(new SharedArrayBuffer(8)),
        new Uint8Array(4), new Proxy(codes, {})]) {
        assert.equal(many(bytes, invalid), undefined)
    }
    assert.equal(many(detached, codes), undefined)
    assert.equal(many(new Uint8Array(new SharedArrayBuffer(8)), codes), undefined)
    assert.equal(many(bytes, codes, 1), undefined)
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
    assert.equal(reduce(bytes, 16, 0xffff), 1)
    assert.equal(reduce(bytes, 19, 0xffff), 2)
    for (const arg of [0x0100, -1, 0.1, 65536, 2 ** 32, '0', NaN]) {
        assert.equal(reduce(bytes, 16, arg), undefined)
    }
    assert.equal(reduce(bytes), undefined)
})

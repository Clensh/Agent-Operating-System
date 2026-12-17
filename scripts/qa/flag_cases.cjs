'use strict'

const {test} = require('node:test')
const assert = require('node:assert/strict')
const {join} = require('node:path')
const {stats} = require(join(process.env.AOS_BYTES_SDK, 'preload.cjs'))

test('literal byte fields agree with JS for every input and comparison direction', () => {
    const checks = [
        b => (b & 0xC0) === 0x80,
        b => (b | 0b00100000) !== 0x61,
        b => (b ^ 255) < 0b11011,
        b => (b & 0x99) <= 0x09,
        b => (b | 0x02) > 17,
        b => (b ^ 0X88) >= 0B10000101,
        b => ((b & 128) === 0 && (b | 32) >= 0x61 && (b | 32) <= 0x7a) || b === 0x5F,
        b => (b & 0) === 0,
        b => (b | 255) < 0xff
    ]
    const view = Buffer.alloc(1049).subarray(9, 1040)
    const before = stats().calls
    for (let b = 0; b < 256; b++) {
        view.fill(b)
        for (const predicate of checks) {
            assert.equal(view.every(predicate), predicate(b))
            assert.equal(view.findLastIndex(predicate), predicate(b) ? view.length - 1 : -1)
        }
    }
    assert.equal(stats().calls - before, checks.length * 512)
})

test('singletons, disjoint classes and ranges keep the view offset and direction', () => {
    const data = new Uint8Array(4099).subarray(2, 4098)
    for (let i = 0; i < data.length; i++) data[i] = i
    const before = stats().calls
    assert.equal(data.findIndex(b => (b ^ 0xff) === 0), 255)
    assert.equal(data.findLastIndex(b => (b & 0xc0) === 0x80), 4031)
    assert.equal(data.find(b => (b | 32) === 0x61), 65)
    assert.equal(data.findLast(b => b < 0x0A), 9)
    assert.equal(data.reduce((n, b) => n + ((b & 0b0111) === 5), 0), 512)
    assert.equal(data.reduceRight((n, b) => n + ((b | 0x20) === 0x61 ? 1 : 0), 0), 32)
    assert.equal(data.reduce((n, b) => n + ((b ^ 85) <= 0x1f || b > 0xF9), 0), 38 * 16)
    assert.equal(stats().calls - before, 7)
})

test('long masked counts exclude padding and scan the whole view in both directions', () => {
    const data = new Uint8Array(65560).fill(4).subarray(3, 65542)
    const before = stats().calls
    data.fill(129)
    assert.equal(data.reduce((n, b) => n + ((b & 3) === 1), 0), data.length)
    assert.equal(data.reduceRight((n, b) => n + ((b & 0x84) !== 4), 0), data.length)
    assert.equal(data.findIndex(b => (b & 0x84) === 4), -1)
    data[1] = 4
    assert.equal(data.findLastIndex(b => (b & 0x84) === 4), 1)
    data[1] = 129
    data[data.length - 1] = 4
    assert.equal(data.findIndex(b => (b & 0x84) === 4), data.length - 1)

    // Almost a single field, with 0x13 replaced by 0x14.
    for (let i = 0; i < data.length; i++) data[i] = i % 3 === 0 ? 0x13 : 0x14
    assert.equal(data.reduce((n, b) => n + (((b & 0x55) === 0x11 && b !== 0x13) || b === 0x14), 0),
        data.length - Math.ceil(data.length / 3))
    assert.equal(stats().calls - before, 6)
})

test('precedence, captured values, numeric expressions and side effects stay in JS', () => {
    const bytes = new Uint8Array(2048).fill(2)
    const before = stats().calls
    const flag = 2
    let calls = 0
    assert.equal(bytes.some(x => x & 2 === 2), false)
    assert.equal(bytes.every(x => (x & flag) === 2), true)
    assert.equal(bytes.some(x => (x & 2) === flag), true)
    assert.equal(bytes.every(x => (x & 256) === 0), true)
    assert.equal(bytes.every(x => x === 0x1_0), false)
    assert.equal(bytes.every(x => x === 2n), false)
    assert.equal(bytes.reduce((n, x) => n + (x & 3), 0), 4096)
    assert.equal(bytes.some(x => (x & 2) === (calls++, 3)), false)
    assert.equal(calls, bytes.length)
    assert.equal(stats().calls, before)
})

test('conditional increments, complements and literal-first comparisons use the same byte domain', () => {
    const data = new Uint8Array(65592).subarray(7, 65543)
    for (let i = 0; i < data.length; i++) data[i] = i
    const before = stats().calls
    assert.equal(data.reduce((n, b) => 48 <= b && b < 58 ? n + 1 : n, 0), 2560)
    assert.equal(data.reduceRight((n, b) => b < 32 || 126 < b ? n : n + 1, 0), 24320)
    assert.equal(data.reduce((n, b) => n + (b >= 65 && b <= 90 ? 0 : 1), 0), 58880)
    assert.equal(data.reduce((n, b) => !((b | 32) < 97 || (b | 32) > 122) ? n + 1 : n, 0), 13312)
    assert.equal(data.reduce((total, byte) => (0b11 === byte) ? total + 1 : total, 0), 256)
    assert.equal(data.reduceRight((n, b) => b === 0xff ? n : n + 1, 0), 65280)
    assert.equal(data.reduce((n, b) => n + (!(b === 0 || 0xff === b)), 0), 65024)
    assert.equal(data.findIndex(b => 0x7f < b), 128)
    assert.equal(data.findLastIndex(b => !(0x7f < b)), data.length - 129)
    assert.equal(stats().calls - before, 9)
})

test('literal-first comparisons preserve direction at every boundary', () => {
    const checks = [b => 0 > b, b => 1 >= b, b => 128 !== b,
        b => 254 < b, b => 255 <= b, b => !(32 > b || 126 < b)]
    const data = Buffer.alloc(2057)
    const before = stats().calls
    for (let i = 0; i <= 255; i++) {
        data.fill(i)
        for (const predicate of checks) assert.equal(data.some(predicate), predicate(i))
    }
    assert.equal(stats().calls - before, 256 * checks.length)
})

test('similar branches with side effects, captured limits and nonzero seeds stay in JS', () => {
    const data = new Uint8Array(2048).fill(11)
    const before = stats().calls
    const low = 10
    let calls = 0
    assert.equal(data.reduce((n, b) => b > 10 ? (calls++, n + 1) : n, 0), data.length)
    assert.equal(calls, data.length)
    assert.equal(data.reduce((n, b) => low < b ? n + 1 : n, 0), data.length)
    assert.equal(data.reduce((n, b) => b > 10 ? n + 2 : n, 0), 2 * data.length)
    assert.equal(data.reduce((n, b) => b > 10 ? n + 1 : n, 13), data.length + 13)
    assert.equal(data.reduce((n, b) => b > 10 ? n + 1 : n), data.length + 10)
    assert.equal(data.reduce((n, b) => b > 10 ? n + 1 : n, '0').length, data.length + 1)
    assert.equal(data.reduce((n, b) => n + (b > 10 ? 0 : 2), 0), 0)
    assert.equal(data.some(b => !(b === 11) || ++calls), true)
    assert.equal(calls, data.length + 1)
    assert.equal(data.every(b => !b === false), true)
    assert.equal(stats().calls, before)
})

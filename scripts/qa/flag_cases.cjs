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

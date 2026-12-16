// Real add-on calls. Inputs are bytes. No JS parser or mock is involved.
'use strict'
const assert = require('node:assert/strict')
const { join } = require('node:path')
const { json, records } = require(join(process.argv[2], 'aos_checks.cjs'))
const u8 = (text) => Buffer.from(text)
const fixture = u8('xx[{"n":1,"a":true},{"":"z"}]yy').subarray(2, -2)
const ref = json(fixture, { count: 2 })
fixture.fill(0)
try {
  const part = u8('xx{"": "z"}yy').subarray(2, -2)
  ref.assertEqual(part, 2)
  const data = u8('{"a":true,"n":1}')
  ref.assertEqual(data, 1)
  data[14] = 50
  assert.equal(ref.firstDifference(data, 1), 15)
  assert.throws(() => ref.assertEqual(data, 1), { code: 'ERR_ASSERTION' })
  for (const index of [0, 3, 1.5, '1', 2 ** 32 + 1, NaN, undefined]) {
    assert.throws(() => ref.firstDifference(part, index))
  }
  assert.throws(() => ref.assertEqual(new Uint8Array(1024 * 1024 + 1), 1))
} finally {
  ref.close()
}
ref.close()
assert.throws(() => ref.assertEqual(u8('{"":"z"}'), 2))
assert.throws(() => json(u8('{"a":1,"\\u0061":1}')))
assert.throws(() => json(u8('[]'), {count: 1}))
assert.throws(() => records(u8('abc\n'), {delimiter: 13}))
assert.throws(() => json(u8('false'), {maxMiB: 17}))

const single = json(u8('{"a":1}'))
try {
  const bytes = u8('{"a":1}')
  assert.equal(single.firstDifference(new Uint8Array(bytes)), null)
  for (const wrong of ['', '{"a":1.0}', '{"a":1,"\\u0061":1}', '{"a":1}\0']) {
    assert.throws(() => single.assertEqual(u8(wrong)), { code:'ERR_ASSERTION' })
  }
  const detached = new Uint8Array(bytes)
  structuredClone(detached.buffer, {transfer:[detached.buffer]})
  for (const bad of [null, '{}', {}, new DataView(new ArrayBuffer(8)), new Int8Array(bytes),
    detached, new Uint8Array(new SharedArrayBuffer(7))]) {
    assert.throws(() => single.firstDifference(bad), TypeError)
  }
} finally {
  single.close()
}

for (const delimiter of [0, 10]) {
  const pack = (...rows) => u8([...rows, ''].join(String.fromCharCode(delimiter)))
  const set = records(pack('a','b','a',''), {delimiter})
  try {
    set.assertEqual(pack('', 'a', 'a', 'b'))
    assert.throws(() => set.assertEqual(pack('a','a','a','')), {code:'ERR_ASSERTION'})
    assert.throws(() => set.firstDifference(pack('a','b','a',''), 1))
  } finally {
    set.close()
  }
}

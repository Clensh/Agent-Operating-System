// Compile against the published declaration and run with the actual add-on.
import { json, records, type Reference } from './sdk/aos_checks.cjs'
import { batch, backend } from './sdk/aos_bytes.cjs'

const bytes = (value: string) => new TextEncoder().encode(value)
const check = batch('count-in=9+10+32,first-out=48..57+65..90,last-in=65..90+95')
const counts: Float64Array = check(bytes('A1\n\tB2'))
if (backend !== 'node-api' || counts.length !== 3 ||
    counts[0] !== 2 || counts[1] !== 3 || counts[2] !== 5) throw Error('Wrong byte set result')
const items = json(bytes('[{"n":1,"a":0},false]'), { count: 2 })
const lines = records(bytes("a\0b\0"), { delimiter: 0 })
try {
  items.assertEqual(bytes('{"a":0,"n":1}'), 1)
  items.assertEqual(bytes('false'), 2)
  const pos: number | null = items.firstDifference(bytes('true'), 2)
  if (pos !== 1) throw Error('Wrong mismatch position')
  lines.assertEqual(bytes("b\0a\0"))
} finally {
  items.close()
  lines.close()
}

function rejectUnsafeCalls(ref: Reference) {
  // @ts-expect-error This API needs the original bytes
  check('text')
  // @ts-expect-error The argument is a list of operations in a single string
  batch(['count=0'])
  // @ts-expect-error A string would lose the original byte offsets
  ref.assertEqual('true')
  // @ts-expect-error An unsupported delimiter cannot be inferred as a number
  records(bytes("a,b,"), { delimiter: 44 })
  // @ts-expect-error A JSON sequence is a separate input mode
  records(bytes('[]'), { count: 1 })
}

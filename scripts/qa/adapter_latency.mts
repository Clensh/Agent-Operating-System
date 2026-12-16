// The same assertions run in JS and TS, using node:test in a fresh process.
// All fixtures and expected results are provided by the independent driver.
import { after, test } from 'node:test'
import { readFileSync, writeFileSync } from 'node:fs'
import { strictEqual as equal } from 'node:assert'
import { createRequire } from 'node:module'

const sdk = process.env.AOS_BYTES_SDK
const api = sdk && createRequire(import.meta.url)(sdk + '/preload.cjs')
const data = JSON.parse(readFileSync('checks.json', 'utf8'))
const cases = []
for (const {file, count, repeats, results} of data) {
    // Each scan covers a view with an offset and unrelated bytes on both sides.
    const input: Uint8Array = readFileSync(file).subarray(37, -41)
    equal(input.length, count)
    let visited = 0
    const methods = {
        sum: () => input.reduce((n: number, b: number) => n + b, 0),
        parity: () => input.reduce((n: number, b: number) => n ^ b, 0),
        lines: () => input.reduce((n: number, b: number) => n + (b === 10 ? 1 : 0), 0),
        alnum: () => input.reduce((n: number, b: number) =>
            n + ((b >= 48 && b <= 57) || (b >= 65 && b <= 90) ? 1 : 0), 0),
        ascii: () => input.every((b: number) => b <= 127),
        invalid: () => input.findIndex((b: number) => b > 127),
        previous: () => input.findLastIndex((b: number) => b === 0),
        // Must execute the callback for every byte, with all side effects.
        visits: () => input.reduce((n: number, b: number) => {
            visited++
            return n + b
        }, 0)
    }
    for (const [operation, run] of Object.entries(methods)) {
        const name = file + '/' + operation
        test(name, () => {
            const start = api && api.stats()
            const begin = process.hrtime.bigint()
            for (let i = 0; i < repeats; i++) equal(run(), results[operation])
            const elapsed = Number(process.hrtime.bigint() - begin)
            if (operation === 'visits') equal(visited, count * repeats)
            const end = api && api.stats()
            cases.push({name, repeats, ns: elapsed, calls: api ? end.calls - start.calls : 0})
        })
    }
}
after(() => {
    equal(cases.length, data.length * 8)
    const result = {version: process.version, arch: process.arch, cases, stats: api ? api.stats() : null}
    writeFileSync('observations.json', JSON.stringify(result), {flag: 'wx'})
})

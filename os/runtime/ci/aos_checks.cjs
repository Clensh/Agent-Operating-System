'use strict'

// Keep the input as a byte view. Parsing it in JS would lose duplicate
// keys, exact number spellings and the byte position of a difference.
const native = require('./checks.node')
const { AssertionError } = require('node:assert')

class Reference {
  #state

  constructor(isRecords, data, options) {
    const option = isRecords ? 'delimiter' : 'count'
    if (options === null || typeof options !== 'object' || Array.isArray(options) ||
        Object.keys(options).some(name => name !== 'maxMiB' && name !== option)) {
      throw new TypeError('Invalid native check settings')
    }
    const { maxMiB = 1, [option]: extra = isRecords ? 10 : 0 } = options
    this.#state = native.prepare(isRecords, data, maxMiB, extra)
  }

  firstDifference(actual, index = 0) {
    const pos = native.compare(this.#state, actual, index)
    return pos === 0 ? null : pos
  }

  assertEqual(actual, index = 0) {
    const pos = native.compare(this.#state, actual, index)
    if (pos !== 0) {
      throw new AssertionError({
        message: `Output differs at byte ${pos}`,
        stackStartFn: Reference.prototype.assertEqual
      })
    }
  }

  close() {
    native.close(this.#state)
  }
}

exports.json = (data, options = {}) => new Reference(false, data, options)
exports.records = (data, options = {}) => new Reference(true, data, options)

'use strict'
const assert = require('node:assert/strict')
const fs = require('node:fs')
const path = require('node:path')
const { Engine, retain, release } = require('../../javascript')
const load = (name) => fs.readFileSync(path.join(process.argv[2], name + '.vprog'))
const callbacks = load('callbacks')
let saved
const engine = new Engine()
  .register('save', (f) => { saved = retain(f) })
  .register('invoke', (f) => f())
  .register('data', (n) => new Float32Array(n).fill(0.5))
  .register('probe', (xs) => {
    assert(xs instanceof Float32Array && xs[0] === 0.5 && xs[xs.length - 1] === 0.5)
    return xs.length
  })
  .register('add', (a, b) => a + b)

function measure(src, name, count, ...args) {
  const vm = engine.open(src)
  const expected = args.length ? args[0] + 1 : 42
  try {
    for (let i = 0; i < 23; i++) {
      const t = process.hrtime.bigint()
      for (let j = 0; j < count; j++) assert.equal(vm.call(name, ...args), expected)
      console.log(name, count, Number(process.hrtime.bigint() - t), expected)
    }
  } finally {
    vm.close()
  }
}

if (process.argv[3] === 'stress') {
  for (let i = 0; i < 100; i++) {
    const vm = engine.open(callbacks)
    for (let j = 0; j < 1000; j++) {
      vm.call('make')
      assert.equal(saved(), 11)
      release(saved)
    }
    vm.close()
  }
  console.log('100 instances, 100000 closures invoked and released')
} else {
  measure('vela! 0.9; extern function add(a,b); export function scalar(){return add(20,22);}', 'scalar', 1000)
  measure(callbacks, 'roundtrip', 1000)
  for (const n of [12288, 96000]) measure(load('batch'), 'batch', 100, n)
}

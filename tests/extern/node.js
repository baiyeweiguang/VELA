'use strict'
const { Engine, kind, retain, release } = require('../../javascript')
const assert = require('node:assert/strict')
const fs = require('node:fs'),
  path = require('node:path')
const [, , dir, ext] = process.argv
assert(['vela', 'vprog'].includes(ext))
const load = (name) => fs.readFileSync(path.join(dir, name + '.' + ext))
function test(name, run) {
  try {
    run(load(name))
    console.log(name, 'PASS')
  } catch (error) {
    console.error(name, 'FAIL', error)
    process.exitCode = 1
  }
}
const check = (fn, code) => assert.throws(fn, { code })
const expected = '42\n42\n7\n'
test('plain', (s) => assert.equal(new Engine().run(s).stdout, expected))
test('extern', (s) => {
  let count = 0
  for (const wrong of [false, true]) {
    const e = new Engine().register('sub', (a, b) => ++count)
    if (wrong) e.register('add', (a) => ++count)
    assert.throws(() => e.run(s), { code: wrong ? 'E_SIGNATURE' : 'E_BINDING', at: 43 })
    assert.equal(count, 0)
  }
  const e = new Engine().register('add', (a, b) => a + b).register('sub', (a, b) => a - b)
  check(() => e.register('add', () => 0), 'E_BINDING')
  assert.equal(e.run(s).stdout, expected)
})
test('modules', (s) => {
  const e = new Engine()
    .register('f', (x) => x + 1, { module: 'a.vela' })
    .register('f', (x) => x - 1, { module: 'b.vela' })
  assert.equal(
    e.run(
      s,
      ext === 'vela'
        ? { root: path.resolve(dir), filename: path.resolve(dir, 'modules.vela') }
        : {},
    ).stdout,
    '4\n2\n',
  )
})
test('values', (s) => {
  let negative = false,
    borrow
  const engine = new Engine()
    .register('echo', (v) => {
      if (Object.is(v, -0)) negative = true
      if (Array.isArray(v)) {
        assert.equal(v[0], v[1])
        assert.equal(v[0].self, v[0])
        borrow = v
      }
      return v
    })
    .register('copy', (x) => ({ color: x.color }))
  const a = engine.open(s),
    b = engine.open(s)
  assert.equal(a.call('check'), true)
  assert(negative)
  check(() => borrow[0], 'E_HANDLE')
  const obj = a.call('object')
  check(() => b.call('pass', obj), 'E_HANDLE')
  const cycle = {}
  cycle.self = cycle
  const x = a.call('pass', cycle)
  assert.equal(kind(x.self), 'Object')
  a.reset()
  check(() => a.call('pass', obj), 'E_HANDLE')
  a.close()
  b.close()
})
test('write', (s) => {
  let calls = 0
  const e = new Engine()
    .register('change', (a, b) => calls++, { writable: ['a'] })
    .register('read', (a, b) => {
      assert.equal(a, b)
      a.nested.color = 'green'
    })
    .register(
      'paint',
      (a) => {
        a.nested.color = 'blue'
        throw Error('paint failed')
      },
      { writable: ['a'] },
    )
  const i = e.open(s),
    j = e.open(s)
  for (const name of ['direct', 'nested', 'readonly']) check(() => i.call(name), 'E_READONLY')
  const a = new Float32Array(4)
  check(() => i.call('buffers', a, a.subarray(1)), 'E_READONLY')
  assert.equal(calls, 0)
  assert.throws(
    () => i.call('write'),
    (e) => e.code === 'E_HOST' && e.message.includes('paint failed') && e.at > 0,
  )
  assert.equal(i.call('color'), 'blue')
  assert.equal(j.call('color'), 'red')
  i.close()
  j.close()
})
test('callbacks', (s) => {
  let fn
  const i = new Engine()
    .register('save', (f) => {
      fn = retain(f)
    })
    .register('invoke', (f) => f())
    .open(s, { depth: Number(process.env.VELA_TEST_DEPTH || 6) })
  i.call('make')
  global.gc?.()
  assert.equal(fn(), 11)
  assert.equal(fn(), 12)
  const registered = i.call('registered')
  const closure = i.call('closure')
  assert.equal(registered(closure), 42)
  assert.equal(i.call('forward', registered), 42)
  release(closure)
  release(registered)
  assert.equal(i.call('roundtrip'), 42)
  let failure
  try {
    i.call('recurse')
  } catch (e) {
    failure = e
    console.log('budget', e.code, e.message)
  }
  assert.equal(i.call('roundtrip'), 42)
  console.log('after recursion', 42)
  assert.equal(failure?.code, 'E_BUDGET')
  assert.match(failure.message, /depth/)
  release(fn)
  check(() => fn(), 'E_HANDLE')
  i.call('make')
  i.reset()
  check(() => fn(), 'E_HANDLE')
  i.call('make')
  i.close()
  check(() => fn(), 'E_HANDLE')
})
test('batch', (s) => {
  const i = new Engine()
    .register('data', (n) => new Float32Array(n).fill(0.5))
    .register('probe', (xs) => {
      assert(xs instanceof Float32Array)
      assert(xs.every((v) => v === 0.5))
      xs.fill(9)
      return xs.length
    })
    .open(s)
  for (const n of [12288, 96000]) assert.equal(i.call('batch', n), n + 1)
  for (const T of [Float32Array, Float64Array, Uint16Array, Uint32Array, Uint8Array]) {
    const a = new T([0, 1, 2, 3])
    for (const view of [a.subarray(1, 3), a.subarray(2, 2)]) {
      const out = i.call('pass', view)
      assert(out instanceof T)
      assert.equal(out.byteOffset, view.byteOffset)
      assert.deepEqual([...out], [...view])
    }
  }
  i.close()
})
test('views', (s) => {
  const a = new Float32Array(new ArrayBuffer(32), 0, 4),
    buf = a.buffer
  const views = [
    a,
    new Float32Array(buf, 0, 4),
    new Float32Array(buf, 12, 2),
    new Uint16Array(buf, 14, 2),
    new Float32Array(buf, 16, 4),
    new Float32Array(buf, 8, 0),
    new Float32Array(4),
  ]
  for (const [index, b] of views.entries()) {
    let touched = 0,
      seen = 0
    const i = new Engine()
      .register(
        'touch',
        (x, y) => {
          touched++
          return 42
        },
        { writable: ['a'] },
      )
      .register('observe', (x, y) => {
        seen++
        assert.equal(x === y, a === b)
        assert.equal(x.buffer === y.buffer, a.buffer === b.buffer)
        for (const [v, orig] of [
          [x, a],
          [y, b],
        ]) {
          assert.equal(v.constructor, orig.constructor)
          assert.equal(v.byteOffset, orig.byteOffset)
          assert.equal(v.length, orig.length)
          assert(v.every((n) => n === 0))
        }
        return [x, y]
      })
      .open(s)
    if (index < 4) check(() => i.call('conflict', a, b), 'E_READONLY')
    else assert.equal(i.call('conflict', a, b), 42)
    assert.equal(touched, index < 4 ? 0 : 1)
    assert.equal(i.call(index ? 'distinct' : 'readonly', a, b), true)
    assert.equal(seen, 1)
    i.close()
    console.log('view', index, 'PASS')
  }
})
test('pcm', (s) => {
  for (const bad of [false, true]) {
    let calls = 0
    const e = new Engine()
      .register('source', (f) => ({ sampleRate: 48000, channels: 2, frames: 3, read: f }))
      .register('read', (start, n) => {
        calls++
        return new Float32Array(
          bad ? [] : [1, -1, 0.5, -0.5, 0, 0].slice(start * 2, (start + n) * 2),
        )
      })
    const run = () => e.audio(s, { start: 1 / 48000, duration: 2 / 48000 })
    if (bad) check(run, 'E_AUDIO_SAMPLE')
    else assert.deepEqual([...run()], [0.5, -0.5, 0, 0])
    assert.equal(calls, 1)
  }
})
test('fragment', (s) => {
  const svg = new Engine()
    .register('make', (factory, oscillator) => {
      const dot = factory(4)
      assert.equal(kind(dot), 'Fragment')
      assert.equal(kind(oscillator(440)), 'Wave')
      return dot
    })
    .svg(s)
  assert.equal(svg.match(/<circle/g).length, 2)
})
test('media', (s) => {
  let hits = 0
  const e = new Engine().register('once', (x) => {
    hits++
    return x
  })
  if (ext === 'vela') e.build(s)
  assert.equal(hits, 0)
  const scene = e.scene(s)
  assert.equal(hits, 2)
  const frames = [2, 0, 1, 2].map((t) => scene.frame(t))
  assert.deepEqual(frames[0], frames[3])
  assert.notDeepEqual(frames[0], frames[1])
  assert.equal(hits, 2)
  assert.match(e.svg(s), /animate/)
  assert.equal(hits, 4)
})
if (ext === 'vela')
  test('changing', (s) => {
    let hits = 0
    check(() => new Engine().register('once', (x) => ++hits).scene(s), 'E_STAGE_EFFECT')
    assert.equal(hits, 0)
  })

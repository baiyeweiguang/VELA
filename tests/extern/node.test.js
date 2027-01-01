'use strict'
const assert = require('node:assert/strict')
const {
  Engine,
  bytes,
  construct,
  elements,
  inspect,
  kind,
  matrix,
  method,
  retain,
  release,
} = require('../../javascript')
const script = 'vela! 0.9;extern function host();export function main(){return host();}'
const error = (fn, code) =>
  assert.throws(fn, (e) => {
    assert.equal(e.code, code)
    assert.equal(e.at, script.lastIndexOf('()'))
    assert.equal(e.file, 0)
    assert.match(e.message, /main.vela::host/)
    assert.deepEqual(e.stack.at(-1), ['host', e.at])
    return true
  })
for (const value of [
  Promise.resolve(1),
  Promise.reject(Error('no')),
  NaN,
  Infinity,
  BigInt(1),
  Symbol(),
  () => 0,
  new Int32Array(2),
  new Date(),
]) {
  error(() => new Engine().register('host', () => value).run(script), 'E_INPUT')
}
error(
  () =>
    new Engine()
      .register('host', () => {
        throw Error('failed')
      })
      .run(script),
  'E_HOST',
)
console.log('exceptions, call site and unsupported values PASS')

const domains = new Engine().register('host', () => {
  const path = construct('Path2D', 'M0 0L3 4')
  assert.equal(method(path, 'getTotalLength'), 5)
  const m = matrix(1, 0, 0, 0, 1, 0, 0, 0, 1)
  assert.deepEqual(elements(m), elements(method(m, 'T')))
  const map = construct('Map')
  method(map, 'set', path, m)
  assert.equal(method(map, 'get', path), m)
  return { m, path, map, raw: bytes(new Uint8Array([1, 2, 3])) }
})
const lib = domains.open(
  'vela! 0.9;extern function host();export function get(){return host();}export function pass(x){return x;}',
)
const result = lib.call('get')
assert.equal(kind(result.path), 'Path2D')
assert.equal(kind(result.raw), 'Bytes')
assert.deepEqual([...result.raw], [1, 2, 3])
assert.equal(kind(result.map), 'Collection')
assert.equal(kind(result.m), 'Matrix')
assert.equal(method(result.path, 'getTotalLength'), 5)
for (const value of ['a\0木😃', '\ud800', '\udc00', undefined, null, -0, false])
  assert(Object.is(lib.call('pass', value), value))
const cycle = {}
cycle.self = cycle
assert.equal(kind(lib.call('pass', cycle).self.self), 'Object')
lib.close()
console.log('domains, nested roots, cycles, UTF-16 PASS')

const frames = new Engine().register(
  'paint',
  (a) => {
    a.x = 9
    throw Error('after write')
  },
  { writable: ['target'] },
)
const view = frames.open(`vela! 0.9;extern function paint(target);
const state={x:2},alias=state;
export function draw(){const x=alias.x;return fragment {circle! $x 1 1;};}
export function fail(){paint(state);}`)
const old = inspect(view.call('draw'))
assert.throws(() => view.call('fail'), { code: 'E_HOST' })
const fresh = inspect(view.call('draw'))
assert.equal(fresh.children[0].geometry.cx, 9)
assert.equal(old.children[0].geometry.cx, 2)
view.close()
console.log('writes survive failure, old observation unchanged PASS')

const guarded = new Engine().register('attempt', (a, f) => f())
const instance = guarded.open(`vela! 0.9;extern function attempt(a,f);
export function edit(){const x={};attempt(x,()=>x.a=1);}
export function push(){const a=[];attempt(a,()=>a.push(1));}
export function setMap(){const m=new Map();attempt(m,()=>m.set(1,1));}
export function next(){const c=[1].values();attempt(c,()=>c.next());}`)
for (const name of ['edit', 'push', 'setMap', 'next'])
  assert.throws(() => instance.call(name), { code: 'E_READONLY' })
instance.close()
console.log('reentrant write barriers PASS')

async function gcTest() {
  assert(global.gc, 'run node --expose-gc')
  let saved
  const i = new Engine()
    .register('save', (f) => {
      saved = retain(f)
    })
    .open('vela! 0.9;extern function save(f);export function make(){let n=10;save(()=>++n);}')
  i.call('make')
  const tick = () => new Promise((resolve) => setImmediate(resolve))
  await tick()
  global.gc()
  assert.equal(saved(), 11)
  const weak = new WeakRef(saved)
  release(saved)
  assert.throws(() => saved(), { code: 'E_HANDLE' })
  saved = null
  for (let n = 0; n < 8; n++) {
    await tick()
    global.gc()
  }
  assert.equal(weak.deref(), undefined)
  i.close()
  console.log('retention, release and GC PASS')
}
gcTest().catch((e) => {
  console.error(e)
  process.exitCode = 1
})

'use strict'
const native = require('./vela.node')
const { isPromise } = require('node:util').types
const types = { B: Uint8Array, f: Float32Array, d: Float64Array, H: Uint16Array, I: Uint32Array }
const handles = new WeakMap()
let current

function fail(code, message) {
  throw Object.assign(new Error(message), { code })
}
function checked(fn) {
  try {
    return fn()
  } catch (error) {
    let info
    try {
      info = JSON.parse(error.message)
    } catch {}
    if (info?.code) throw Object.assign(new Error(info.message), info)
    throw error
  }
}
function op(action, key, ...args) {
  return checked(() => native.op(action, key, args))
}
function meta(value) {
  const ref = handles.get(value)
  if (
    !ref ||
    !ref.raw ||
    ref.owner.closed ||
    ref.generation !== ref.owner.generation ||
    (ref.borrow && ref.borrow !== current) ||
    (current && current.owner !== ref.owner)
  )
    fail('E_HANDLE', 'Expired or foreign Vela handle')
  return ref
}

// One conversion graph per synchronous entry. Set the placeholder before
// descending so cycles and shared subobjects are preserved.
function encode(value) {
  if (typeof value === 'string' && !value.isWellFormed()) return op('utf16', '', value)
  if (typeof value === 'number' && !Number.isFinite(value))
    fail('E_INPUT', 'Expected a finite number')
  if (value == null || ['string', 'number', 'boolean'].includes(typeof value)) return value
  if (handles.has(value)) return meta(value).raw
  if (isPromise(value)) {
    // A rejected async callback must not become an unhandled rejection.
    Promise.prototype.catch.call(value, () => {})
    fail('E_INPUT', 'Promise results are unsupported')
  }
  if (typeof value !== 'object')
    fail('E_INPUT', 'Expected a Vela value. Register functions explicitly')
  const { objects, storage } = current
  if (objects.has(value)) return objects.get(value)
  if (ArrayBuffer.isView(value)) {
    const kind = Object.keys(types).find((k) => value instanceof types[k])
    if (!kind || !(value.buffer instanceof ArrayBuffer) || value.buffer.detached)
      fail('E_INPUT', 'Expected a supported, attached, unshared typed array')
    if (!storage.has(value.buffer))
      storage.set(value.buffer, op('bytes', '', Buffer.from(value.buffer)))
    const raw = op('typed', kind, storage.get(value.buffer), value.byteOffset, value.length)
    objects.set(value, raw)
    return raw
  }
  const array = Array.isArray(value)
  if (!array && ![Object.prototype, null].includes(Object.getPrototypeOf(value)))
    fail('E_INPUT', 'Expected a plain record or array')
  const raw = array ? op('array', '') : op('object', '')
  objects.set(value, raw)
  if (array) {
    for (let i = 0; i < value.length; i++) op('method', 'push', raw, encode(value[i]))
  } else {
    for (const key of Object.keys(value)) op('set', key, raw, encode(value[key]))
  }
  return raw
}

function enter(owner, job) {
  const parent = current
  current = { owner, objects: new Map(), storage: new Map(), seen: [], binary: [] }
  try {
    return job()
  } finally {
    // A saved, expired proxy must not keep its siblings alive.
    for (const [, , value] of current.seen) {
      const ref = handles.get(value)
      if (ref.borrow) {
        ref.raw = null
        ref.borrow = null
        ref.owner = null
      }
    }
    current = parent
  }
}
function bind(value, raw, kind, pinned) {
  const owner = current.owner
  if (pinned) raw = op('retain', '', raw)
  handles.set(value, {
    raw,
    kind,
    owner,
    generation: owner.generation,
    borrow: pinned ? null : current,
  })
  current.seen.push([raw, kind, value])
  return value
}
function decode(raw, pinned = false) {
  if (raw === null || typeof raw !== 'object') return raw
  const kind = op('kind', '', raw)
  if (kind === 'Units') return op('units', '', raw)
  for (const [prior, k, obj] of current.seen)
    if (kind === k && op('same', '', prior, raw)) return obj
  if (kind === 'Typed' || kind === 'Bytes') {
    const bytes = op('buffer', '', raw)
    const offset = bytes.offsetBytes
    const size = offset + bytes.length
    const T = types[bytes.kind]
    // The native buffer already owns a detached VM copy. A single dense
    // argument can use it directly without a second payload copy.
    if (current.single && !offset && !bytes.byteOffset && bytes.buffer.byteLength === bytes.length)
      return bind(new T(bytes.buffer), raw, kind, pinned)
    let backing = current.binary.find(([v]) => op('storage', '', v, raw))?.[1]
    if (!backing) {
      backing = new ArrayBuffer(size, { maxByteLength: Math.max(size, 2 ** 32) })
      current.binary.push([raw, backing])
    } else if (backing.byteLength < size) backing.resize(size)
    new Uint8Array(backing, offset, bytes.length).set(bytes)
    const array = new T(backing, offset, bytes.length / T.BYTES_PER_ELEMENT)
    return bind(array, raw, kind, pinned)
  }
  const callable = ['Function', 'Native', 'Curve', 'Wave'].includes(kind)
  const target = callable
    ? (...args) => invoke(proxy, args)
    : kind === 'Array'
      ? []
      : Object.create(null)
  const proxy = new Proxy(target, {
    get(_, key) {
      if (key === Symbol.toStringTag) return kind
      if (key === Symbol.iterator && kind === 'Array') return Array.prototype[Symbol.iterator]
      if (typeof key !== 'string') return undefined
      return access(proxy, (r) => decode(op('get', key, r), !current.callback))
    },
    set(_, key, value) {
      if (typeof key !== 'string') fail('E_INPUT', 'Expected a string property')
      return access(proxy, (r) => {
        op('set', key, r, encode(value))
        return true
      })
    },
    defineProperty() {
      fail('E_READONLY', 'Use property assignment')
    },
    deleteProperty() {
      fail('E_READONLY', 'Deletion is unsupported')
    },
    setPrototypeOf() {
      return false
    },
    preventExtensions() {
      return false
    },
  })
  return bind(proxy, raw, kind, pinned)
}
function access(value, fn) {
  const ref = meta(value)
  return current ? fn(ref.raw) : ref.owner.scope(() => fn(ref.raw))
}
function invoke(value, args) {
  const ref = meta(value)
  if (!current) return ref.owner.invoke('handle', '', [value, ...args])
  return decode(op('call', '', ref.raw, ...args.map(encode)))
}
function retain(value) {
  const ref = meta(value)
  if (ref.borrow) {
    ref.raw = op('retain', '', ref.raw)
    ref.borrow = null
  }
  return value
}
function release(value) {
  const ref = handles.get(value)
  if (ref) {
    ref.raw = null
    ref.owner = null
    ref.borrow = null
  }
}
function kind(value) {
  return handles.has(value) ? meta(value).kind : typeof value
}
function method(value, key, ...args) {
  return access(value, (r) => decode(op('method', key, r, ...args.map(encode)), !current.callback))
}
function inspect(value, options) {
  return access(value, (r) => decode(op('inspect', '', r, encode(options)), !current.callback))
}
function identity(value) {
  return access(value, (r) => decode(op('identity', '', r), !current.callback))
}
function construct(name, ...args) {
  return decode(op('construct', name, ...args.map(encode)))
}
function bytes(view) {
  if (
    !(view instanceof Uint8Array) ||
    !(view.buffer instanceof ArrayBuffer) ||
    view.buffer.detached
  )
    fail('E_INPUT', 'Expected a Uint8Array backed by an attached ArrayBuffer')
  return decode(op('bytes', '', Buffer.from(view.buffer, view.byteOffset, view.byteLength)))
}
function matrix(...args) {
  return decode(op('matrix', '', ...args))
}
function elements(value) {
  return access(value, (r) => op('elements', '', r))
}

class Instance {
  constructor(bindings) {
    this.generation = 0
    this.router = (index, ...args) =>
      enter(this, () => {
        current.callback = true
        try {
          current.single = args.length === 1
          const values = args.map((v) => decode(v))
          current.single = false
          return { value: encode(bindings[index].fn(...values)) }
        } catch (e) {
          return {
            failure: JSON.stringify({
              code: e?.code?.startsWith?.('E_') ? e.code : 'E_HOST',
              message: String(e?.message ?? e),
              at: e?.at ?? 0,
              file: e?.file ?? null,
              stack: Array.isArray(e?.stack) ? e.stack : [],
              call_files: e?.call_files ?? [],
              details: {},
              frame: null,
            }),
          }
        }
      })
  }
  native(action, name = '', args = [], job = () => {}) {
    if (this.closed) fail('E_HANDLE', 'Instance is closed')
    return checked(() =>
      native.instance(this.cell, action, name, args, this.time ?? 0, this.router, job),
    )
  }
  scope(job) {
    let result, thrown, failed
    this.native('scope', '', [], () => {
      try {
        result = enter(this, job)
      } catch (e) {
        failed = true
        thrown = e
      }
    })
    if (failed) throw thrown
    return result
  }
  invoke(action, name, args) {
    const values = args.some(
      (v) =>
        v != null &&
        (typeof v === 'object' ||
          typeof v === 'function' ||
          (typeof v === 'string' && !v.isWellFormed())),
    )
      ? this.scope(() =>
          args.map((v) => {
            const raw = encode(v)
            return raw && typeof raw === 'object' ? op('retain', '', raw) : raw
          }),
        )
      : args.map(encode)
    const result = this.native(action, name, values)
    return result && typeof result === 'object'
      ? this.scope(() => {
          current.single = true
          return decode(result, true)
        })
      : result
  }
  call(name, ...args) {
    return this.invoke('call', name, args)
  }
  reset() {
    this.native('reset')
    this.generation++
  }
  close() {
    if (!this.closed) {
      this.native('close')
      this.closed = true
      this.cell = null
      this.router = null
    }
  }
}

class Engine {
  #bindings = []
  register(name, fn, { module = '', arity = fn.length, writable = [] } = {}) {
    if (typeof fn !== 'function' || !Number.isSafeInteger(arity) || arity < 0 || arity > 0xffffffff)
      fail('E_SIGNATURE', 'Expected a function with a valid arity')
    if (this.#bindings.some((b) => b.module === module && b.name === name))
      fail('E_BINDING', 'Duplicate registration ' + name)
    this.#bindings.push({ module, name, fn, arity, writable: [...writable] })
    return this
  }
  #execute(action, source, options) {
    const text =
      typeof source === 'string' ? source : new TextDecoder('utf8', { fatal: true }).decode(source)
    const bindings = this.#bindings.slice()
    const owner = new Instance(bindings)
    let result
    try {
      result = checked(() =>
        native.execute(
          action,
          text,
          { filename: 'main.vela', argv: [], ...options },
          bindings,
          owner.router,
        ),
      )
    } catch (error) {
      owner.closed = true
      throw error
    }
    if (action === 'open') {
      owner.cell = result
      return owner
    }
    owner.closed = true
    if (action === 'scene')
      return { frame: (seconds) => checked(() => native.frame(result, seconds)) }
    return result
  }
  build(src, opts) {
    return this.#execute('build', src, opts)
  }
  run(src, opts) {
    return this.#execute('run', src, opts)
  }
  open(src, opts) {
    return this.#execute('open', src, opts)
  }
  svg(src, opts) {
    return this.#execute('svg', src, opts).toString()
  }
  audio(src, opts) {
    const b = this.#execute('audio', src, opts)
    return new Float32Array(b.buffer, b.byteOffset, b.length / 4)
  }
  scene(src, opts) {
    return this.#execute('scene', src, opts)
  }
}

module.exports = {
  Engine,
  kind,
  retain,
  release,
  method,
  inspect,
  identity,
  construct,
  bytes,
  matrix,
  elements,
}

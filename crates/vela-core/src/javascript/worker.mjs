// One trusted Node process per compilation. The only inputs to the loader
// are paths and package specifiers. No VELA text is evaluated as JavaScript.
import { readSync } from "node:fs";
import * as modules from "node:module";
import { Socket, createConnection } from "node:net";
import { isAbsolute } from "node:path";
import { pathToFileURL } from "node:url";
import { types } from "node:util";

const MAX_METADATA = 16 * 1024 ** 2;
const MAX_BINARY = 128 * 1024 ** 2;
const MAX_DEPTH = 128;
const MAX_VALUES = 1_000_000;
// Native byte order, shared with the Rust VM on the same host.
const BINARY_TYPES = new Map([
  ["b", [Uint8Array, types.isUint8Array]],
  ["f", [Float32Array, types.isFloat32Array]],
  ["d", [Float64Array, types.isFloat64Array]],
  ["H", [Uint16Array, types.isUint16Array]],
  ["I", [Uint32Array, types.isUint32Array]],
]);
const functions = new Map();
const tokens = new Map();
const commonJS = new Set();
let links = 0;

function target(spec) {
  if (!spec.startsWith("npm:")) {
    if (!isAbsolute(spec) || !/\.(?:mjs|cjs|js)$/.test(spec)) {
      throw new Error("Expected an absolute JavaScript module path");
    }
    return pathToFileURL(spec).href;
  }
  const pkg = spec.slice(4);
  const parts = pkg.split("/");
  const name = parts.splice(0, pkg.startsWith("@") ? 2 : 1).join("/");
  if (!/^(?:@[\w-][\w.-]*\/)?[a-zA-Z0-9-][\w.-]*$/.test(name) ||
      name.toLowerCase() === "node_modules" ||
      parts.some(p => !/^[\w.~-]+$/.test(p) || /^(?:\.{1,2}|node_modules)$/i.test(p)) ||
      modules.isBuiltin(name) || modules.isBuiltin(pkg)) {
    throw new Error("Invalid npm package name or subpath");
  }
  return pkg;
}

async function link({ spec, parent, names }) {
  if (!modules.registerHooks) {
    throw new Error("Node.js 22.15+ (23.5+ on Node 23) is required for module resolution");
  }
  const request = target(spec);
  const parentURL = pathToFileURL(parent).href;
  // Static import avoids resolving an export called 'then' as a promise.
  const wrapper = "data:text/javascript," +
    encodeURIComponent('import * as namespace from "vela:module"; export { namespace };') +
    '#' + (++links);
  let resolved;
  // Only redirect the wrapper's static import. Node resolves it with the
  // importing .vela file's package scope, import conditions and module cache.
  const hooks = modules.registerHooks({
    resolve(id, context, nextResolve) {
      if (id !== "vela:module" || context.parentURL !== wrapper) {
        return nextResolve(id, context);
      }
      const result = nextResolve(request, { ...context, parentURL });
      resolved = result.url;
      return result;
    },
    load(url, context, nextLoad) {
      const result = nextLoad(url, context);
      if (result.format === "commonjs") commonJS.add(url);
      return result;
    },
  });
  try {
    const { namespace } = await import(wrapper);
    // CJS can assign properties dynamically, beyond Node's static analysis.
    const exports = commonJS.has(resolved) ? namespace.default : namespace;
    return names.map(name => {
      const fn = exports == null ? undefined : Object.getOwnPropertyDescriptor(exports, name)?.value;
      if (name === "default" || typeof fn !== "function" ||
          /^class\b/.test(Function.prototype.toString.call(fn))) {
        throw new Error(`Expected a named function export '${name}'`);
      }
      // Preserve function identity through aliases and re-exports.
      if (!tokens.has(fn)) {
        const id = String(functions.size);
        functions.set(id, fn);
        tokens.set(fn, id);
      }
      return tokens.get(fn);
    });
  } finally {
    hooks.deregister();
  }
}

// Values use codec.rs's tagged containers and a raw byte payload, in
// depth-first order. A user array or property can never forge a binary tag.
function decode(args, data) {
  let offset = 0;
  function read(value) {
    if (!Array.isArray(value)) return value;
    const [tag, body] = value;
    const binary = BINARY_TYPES.get(tag);
    if (binary) {
      const [Type] = binary;
      if (!Number.isSafeInteger(body) || body < 0 || body % Type.BYTES_PER_ELEMENT ||
          body > data.length - offset) throw new Error("Invalid Node.js binary length");
      const start = data.byteOffset + offset;
      offset += body;
      // Isolate each argument from the rest of the frame and the Buffer
      // pool. Slicing also aligns a view after an odd number of raw bytes.
      const buffer = body && body === data.buffer.byteLength
        ? data.buffer : data.buffer.slice(start, start + body);
      return tag === "b" ? Buffer.from(buffer) : new Type(buffer);
    }
    switch (tag) {
      case "z": return -0;
      case "s": return Buffer.from(body, "base64").toString("utf16le");
      case "a": return body.map(read);
      case "o": return Object.fromEntries(body.map(([k, v]) => [k, read(v)]));
      default: throw new Error("Invalid Node.js argument");
    }
  }
  const result = args.map(read);
  if (offset !== data.length) throw new Error("Unused Node.js binary data");
  return result;
}

function encode(result) {
  const active = new Set();
  const binary = [];
  let count = 0, bytes = 0, characters = 0;

  function string(s) {
    // Catch repeated references to large strings before JSON.stringify.
    characters += s.length;
    if (characters > MAX_METADATA) throw new Error("Node.js message too large");
    return s;
  }

  function read(value, depth) {
    if (++count > MAX_VALUES) throw new Error("Too many values in Node.js message");
    if (value === null || typeof value === "boolean") return value;
    if (typeof value === "string") {
      string(value);
      return value.isWellFormed() ? value : ["s", Buffer.from(value, "utf16le").toString("base64")];
    }
    if (typeof value === "number") {
      if (!Number.isFinite(value)) throw new Error("Node.js requires finite numbers");
      return Object.is(value, -0) ? ["z"] : value;
    }
    if (typeof value !== "object" || types.isProxy(value)) {
      throw new Error(`Unsupported Node.js result of type ${typeof value}`);
    }
    const proto = Object.getPrototypeOf(value);
    if (types.isTypedArray(value)) {
      for (const [tag, [Type, matches]] of BINARY_TYPES) {
        if (!matches(value)) continue;
        if (proto !== Type.prototype && !(tag === "b" && proto === Buffer.prototype)) break;
        if (["buffer", "byteOffset", "byteLength", "length"].some(k => Object.hasOwn(value, k))) {
          throw new Error("Invalid Node.js typed array");
        }
        const { buffer, byteOffset, byteLength } = value;
        bytes += byteLength;
        if (bytes > MAX_BINARY) throw new Error("Node.js binary data too large");
        binary.push(new Uint8Array(buffer, byteOffset, byteLength));
        return [tag, byteLength];
      }
      throw new Error("Unsupported Node.js typed array");
    }
    const array = Array.isArray(value);
    if (array ? proto !== Array.prototype : proto !== Object.prototype && proto !== null) {
      throw new Error("Expected a plain object, array, Buffer or supported typed array");
    }
    if (depth >= MAX_DEPTH) throw new Error("Node.js value nested too deeply");
    if (active.has(value)) throw new Error("Circular Node.js result");
    if (array && value.length > MAX_VALUES - count) throw new Error("Too many values in Node.js message");
    active.add(value);
    const keys = Reflect.ownKeys(value);
    if (array && (keys.pop() !== "length" || keys.length !== value.length)) {
      throw new Error("Expected a dense array without extra properties");
    }
    const items = keys.map(key => {
      if (typeof key !== "string" || key === "__proto__") {
        throw new Error("Invalid Node.js object property name");
      }
      const prop = Object.getOwnPropertyDescriptor(value, key);
      if (!prop.enumerable || !Object.hasOwn(prop, "value")) {
        throw new Error("Expected enumerable data properties without accessors");
      }
      const item = read(prop.value, depth + 1);
      return array ? item : [string(key), item];
    });
    active.delete(value);
    return [array ? "a" : "o", items];
  }
  const value = read(result, 0);
  // Snapshot all views once, before returning control to user microtasks.
  return { value, binary: Buffer.concat(binary, bytes) };
}

async function dispatch(request, data) {
  if (request.op === "link") return { value: await link(request) };
  if (request.op !== "call" || !functions.has(request.id)) throw new Error("Unknown Node.js call");
  const fn = functions.get(request.id);
  const result = fn(...decode(request.args, data));
  // Do not probe ordinary objects for a then getter.
  return encode(types.isPromise(result) ? await result : result);
}

// Logging from dependencies must never reach the protocol. POSIX inherits a
// socket pair. Windows authenticates the loopback connection via a stdin token.
function connect(endpoint) {
  if (process.platform !== "win32") return new Socket({ fd: endpoint });
  const token = Buffer.alloc(64);
  for (let n = 0; n < token.length;) {
    const size = readSync(0, token, n, token.length - n);
    if (!size) throw new Error("Missing Node.js handshake");
    n += size;
  }
  const socket = createConnection(endpoint, "127.0.0.1");
  socket.setNoDelay();
  socket.write(token);
  return socket;
}

const socket = connect(Number(process.argv[1]));
const chunks = socket[Symbol.asyncIterator]();
let pending = Buffer.alloc(0);

async function receive(n) {
  const data = Buffer.allocUnsafe(n);
  let offset = 0;
  while (offset < n) {
    if (!pending.length) {
      const chunk = await chunks.next();
      if (chunk.done) process.exit(0);
      pending = chunk.value;
    }
    const copied = pending.copy(data, offset);
    pending = pending.subarray(copied);
    offset += copied;
  }
  return data;
}

function send(reply, data = Buffer.alloc(0)) {
  const meta = Buffer.from(JSON.stringify(reply));
  if (meta.length > MAX_METADATA) throw new Error("Node.js message too large");
  const header = Buffer.alloc(8);
  header.writeUInt32BE(meta.length);
  header.writeUInt32BE(data.length, 4);
  socket.cork();
  socket.write(header);
  socket.write(meta);
  if (data.length) socket.write(data);
  socket.uncork();
}

for (;;) {
  const header = await receive(8);
  const size = header.readUInt32BE(), bytes = header.readUInt32BE(4);
  if (!size || size > MAX_METADATA || bytes > MAX_BINARY) throw new Error("Invalid Node.js frame");
  const request = JSON.parse(await receive(size));
  const data = await receive(bytes);
  try {
    const { value, binary } = await dispatch(request, data);
    send({ ok: true, value }, binary);
  } catch (error) {
    let message = "JavaScript exception", stack;
    try {
      // Coercing arbitrary thrown data to a string can expose raw image bytes.
      const detail = typeof error === "string" ? error : error?.message;
      if (typeof detail === "string") {
        message = detail.slice(0, 512);
        const trace = error.stack;
        if (typeof trace === "string") stack = trace.slice(0, 4096);
      }
    } catch {
      // Even a thrown value's .message or .stack can itself throw.
    }
    send({ ok: false, code: "E_NODE", error: message, stack });
  }
}

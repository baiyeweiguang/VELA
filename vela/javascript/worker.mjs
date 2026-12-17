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
  const wrapper = new URL(`./namespace.mjs?${++links}`, import.meta.url).href;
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

// Values use codec.py's tagged containers and a raw byte payload, in
// depth-first order. A user array or property can never forge a binary tag.
function decode(args, data) {
  let offset = 0;
  function read(value) {
    if (!Array.isArray(value)) return value;
    const [tag, body] = value;
    switch (tag) {
      case "z": return -0;
      case "a": return body.map(read);
      case "o": return Object.fromEntries(body.map(([k, v]) => [k, read(v)]));
      case "b": {
        const start = offset;
        offset += body;
        return Buffer.from(data.subarray(start, offset));
      }
      default: throw new Error("Invalid Node.js argument");
    }
  }
  return args.map(read);
}

function encode(result, binary) {
  const active = new Set();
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
    if (typeof value === "string") return string(value);
    if (typeof value === "number") {
      if (!Number.isFinite(value)) throw new Error("Node.js requires finite numbers");
      return Object.is(value, -0) ? ["z"] : value;
    }
    if (typeof value !== "object" || types.isProxy(value)) {
      throw new Error(`Unsupported Node.js result of type ${typeof value}`);
    }
    const proto = Object.getPrototypeOf(value);
    if (types.isUint8Array(value) && (proto === Buffer.prototype || proto === Uint8Array.prototype)) {
      if (Object.hasOwn(value, "byteLength")) throw new Error("Invalid byte array");
      bytes += value.byteLength;
      if (bytes > MAX_BINARY) throw new Error("Node.js binary data too large");
      const copy = new Uint8Array(value);
      binary.push(copy);
      return ["b", copy.byteLength];
    }
    const array = Array.isArray(value);
    if (array ? proto !== Array.prototype : proto !== Object.prototype && proto !== null) {
      throw new Error("Expected a plain object, array, Buffer or Uint8Array");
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
  return read(result, 0);
}

async function dispatch(request, data, binary) {
  if (request.op === "link") return link(request);
  if (request.op !== "call" || !functions.has(request.id)) throw new Error("Unknown Node.js call");
  const fn = functions.get(request.id);
  const result = fn(...decode(request.args, data));
  // Do not probe ordinary objects for a then getter.
  return encode(types.isPromise(result) ? await result : result, binary);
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

const socket = connect(Number(process.argv[2]));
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

function send(reply, binary = []) {
  const meta = Buffer.from(JSON.stringify(reply));
  if (meta.length > MAX_METADATA) throw new Error("Node.js message too large");
  const data = binary.length === 1 ? binary[0] : Buffer.concat(binary);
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
    const binary = [];
    const value = await dispatch(request, data, binary);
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

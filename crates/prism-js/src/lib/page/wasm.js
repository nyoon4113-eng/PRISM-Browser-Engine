
/* ---------- WebAssembly ----------
   Rust has the modules and what is in them, and knows each by a number (see
   wasm.rs). */
const NUMBERS = new WeakMap(), numberOf = (o) => NUMBERS.get(o) ?? cannot(), numbered = (o, n) => { NUMBERS.set(o, n); return o; };
const wasmError = (name) => { const C = { [name]: class extends Error { constructor(m, o) { super(m, o); } } }[name]; defineProperty(C.prototype, "name", { value: name, writable: true, configurable: true }); return C; };
const WASM = { CompileError: wasmError("CompileError"), LinkError: wasmError("LinkError"), RuntimeError: wasmError("RuntimeError"), RangeError };
N.on("wasmfail", (name, what) => { throw new WASM[name](what); });
const wasmBytes = (b, who) => (b instanceof ArrayBuffer || ArrayBuffer.isView(b) ? bytesOf(b) : fail(`${who}: Argument 0 must be a buffer source`));
const moduleFor = (n, who = "WebAssembly.Module()") => { if (typeof n === "string") throw new WASM.CompileError(`${who}: ${n}`); return numbered(Object.create(WasmModule.prototype), n); };
const things = (m) => { const k = keep(m); return (k.things ??= N.wasm("module", numberOf(m))); };
const WasmModule = class Module {
  constructor(b) { const m = moduleFor(N.wasm("compile", wasmBytes(b, "WebAssembly.Module()"))); setPrototypeOf(m, new.target.prototype); return m; }
  static imports(m) { return things(m).filter((t) => t[0] === "import").map(([, kind, module, name]) => ({ module, name, kind })); } static exports(m) { return things(m).filter((t) => t[0] === "export").map(([, kind, , name]) => ({ name, kind })); }
  static customSections(m, name) { return keep(m).bytes ? sectionsOf(keep(m).bytes, text(name)) : []; }
};
const sectionsOf = (b, name) => { const out = []; let i = 8; const n = () => { let v = 0, s = 0, x; do { x = b[i++]; v += (x & 127) * 2 ** s; s += 7; } while (x & 128); return v; }; while (i < b.length) { const id = b[i++], size = n(), end = i + size; if (id === 0) { const l = n(), at = i + l; if (fromUtf8(b.subarray(i, at)) === name) out.push(b.slice(at, end).buffer); } i = end; } return out; };
const limits = (o, who) => { if (!isObj(o)) fail(`${who}: Argument 0 must be a descriptor`); const n = (k) => { const v = o[k]; if (v === undefined) return undefined; const x = +v; if (!(x >= 0 && x < 2 ** 32)) fail(`${who}: Property '${k}': value ${text(v)} is out of range`); return Math.trunc(x); }, first = n("initial") ?? n("minimum"); if (first === undefined) fail(`${who}: Property 'initial' is required`); const most = n("maximum"); if (most !== undefined && most < first) throw new RangeError(`${who}: Property 'maximum': value ${most} is below the lower bound`); return [first, most]; };
const WasmMemory = class Memory { constructor(o) { const [a, b] = limits(o, "WebAssembly.Memory()"); if (o.shared) fail("WebAssembly.Memory(): memory shared between threads is not here yet"); numbered(this, N.wasm("memory", a, b)); } get buffer() { return N.wasm("buffer", numberOf(this)); } grow(n) { return N.wasm("grow", numberOf(this), +n || 0); } };
const WasmTable = class Table {
  constructor(o, v) { const [a, b] = limits(o, "WebAssembly.Table()"), kind = text(o.element); if (kind !== "anyfunc" && kind !== "externref") fail("WebAssembly.Table(): Argument 0: Property 'element' must be a WebAssembly reference type"); keep(this).kind = kind; numbered(this, N.wasm("table", kind, a, b, v === undefined && kind === "anyfunc" ? null : v)); }
  get length() { return N.wasm("size", numberOf(this)); } get(i) { return N.wasm("get", numberOf(this), +i || 0); } set(i, v = null) { N.wasm("set", numberOf(this), +i || 0, v); } grow(n, v = null) { return N.wasm("growtable", numberOf(this), +n || 0, v); }
};
const WasmGlobal = class Global { constructor(o, v) { if (!isObj(o)) fail("WebAssembly.Global(): Argument 0 must be a global type"); const kind = text(o.value); v ??= kind === "i64" ? 0n : /ref|func/.test(kind) ? v ?? null : 0; numbered(this, N.wasm("global", kind, !!o.mutable, v)); } get value() { return N.wasm("value", numberOf(this)); } set value(v) { N.wasm("write", numberOf(this), v); } valueOf() { return this.value; } };
const CLASSES = { memory: WasmMemory, table: WasmTable, global: WasmGlobal };
const WasmInstance = class Instance {
  constructor(m, given) {
    if (!(m instanceof WasmModule)) fail("WebAssembly.Instance(): Argument 0 must be a WebAssembly.Module"); const l = [], wants = things(m).filter((t) => t[0] === "import"), had = new Map(); if (wants.length && !isObj(given)) fail("WebAssembly.Instance(): Imports argument must be present and must be an object");
    wants.forEach(([, kind, module, name], i) => {
      const from = given[module], at = `WebAssembly.Instance(): Import #${i} "${module}"`; if (!isObj(from)) fail(`${at}: module is not an object or function`); const v = from[name], wrong = (what) => { throw new WASM.LinkError(`${at} "${name}": ${what}`); };
      if (kind === "function") { if (!isFn(v)) wrong("function import requires a callable"); l.push(v); } else if (kind === "global" && !(v instanceof WasmGlobal)) { if (typeof v !== "number" && typeof v !== "bigint" && !isObj(v) && v !== null) wrong("global import must be a number, valid Wasm reference, or WebAssembly.Global object"); l.push(v); }
      else { if (!CLASSES[kind] || !(v instanceof CLASSES[kind])) wrong(`${kind} import must be a WebAssembly.${kind[0].toUpperCase()}${kind.slice(1)} object`); l.push([numberOf(v)]); had.set(name, v); }
    });
    const exports = Object.create(null); for (const [name, kind, what] of N.wasm("start", numberOf(m), l)) { const C = CLASSES[kind]; exports[name] = C ? numbered(Object.create(C.prototype), what[0]) : what; } defineProperty(this, "exports", { value: Object.freeze(exports), enumerable: true, configurable: true });
  }
};
/* Compiled beside the page, which goes on meanwhile. */
const compiling = (b, who) => new Promise((y, n) => { b = wasmBytes(b, who); const own = b.slice(), id = N.wasm("later", own), look = () => { const r = N.wasm("ready", id); if (r === null) return setTimeout(look, 1); try { const m = moduleFor(r, who); keep(m).bytes = own; y(m); } catch (e) { n(e); } }; look(); });
const streamed = async (r, who) => { r = await r; if (!(r instanceof Response)) fail(`${who}: Argument 0 must be a Response or a Promise resolving to a Response`); if (!r.ok) fail(`${who}: HTTP status code is not ok`); if (!/^application\/wasm\s*(;|$)/i.test(r.headers.get("content-type") ?? "")) fail(`${who}: Incorrect response MIME type. Expected 'application/wasm'.`); return r.arrayBuffer(); };
const launched = async (b, given, who) => { if (b instanceof WasmModule) return new WasmInstance(b, given); const module = await compiling(b, who); return { module, instance: new WasmInstance(module, given) }; };
if (N.wasm("there")) {
  const WebAssembly = {}; tag(WebAssembly, "WebAssembly"); for (const C of [WasmModule, WasmInstance, WasmMemory, WasmTable, WasmGlobal, WASM.CompileError, WASM.LinkError, WASM.RuntimeError]) { const name = C.name; if (!/Error$/.test(name)) tag(C.prototype, `WebAssembly.${name}`); defineProperty(WebAssembly, name, { value: C, writable: true, configurable: true }); }
  def(WebAssembly, { validate(b) { return N.wasm("valid", wasmBytes(b, "WebAssembly.validate()")); }, async compile(b) { return compiling(b, "WebAssembly.compile()"); }, instantiate(b, given) { return launched(b, given, "WebAssembly.instantiate()"); }, async compileStreaming(r) { return compiling(await streamed(r, "WebAssembly.compileStreaming()"), "WebAssembly.compileStreaming()"); }, async instantiateStreaming(r, given) { return launched(await streamed(r, "WebAssembly.instantiateStreaming()"), given, "WebAssembly.instantiateStreaming()"); } });
  defineProperty(window, "WebAssembly", { value: WebAssembly, writable: true, configurable: true });
}

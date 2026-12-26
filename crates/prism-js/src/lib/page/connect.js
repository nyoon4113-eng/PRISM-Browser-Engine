
/* ---------- copies ----------
   What a value is as bytes, prism-js's pack.rs knows; here is what it does
   not: things of this library. `passing` is how ports go along. */
let passing = null; const refused = (what) => { throw new DOMException(`${what} could not be cloned.`, "DataCloneError"); };
N.on("refuse", (what) => { throw new DOMException(what, "DataCloneError"); });
N.on("view", (v, kind) => { setPrototypeOf(v, (kind === 11 ? DataView : VIEWS[kind]).prototype); });
const VIEWS = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array];
N.on("pack", (v) => {
  if (v instanceof DOMException) return ["DOMException", [v.message, v.name]]; if (v instanceof Error) return ["Error", { name: text(v.name), message: text(v.message), stack: text(v.stack), ...("cause" in v ? { cause: v.cause } : {}) }];
  if (v instanceof File) return ["File", { data: keep(v).data, type: v.type, name: v.name, lastModified: v.lastModified }]; if (v instanceof Blob) return ["Blob", { data: keep(v).data, type: v.type }];
  if (v instanceof ImageData) return ["ImageData", [v.data, v.width, v.height]]; const p = paper(v);
  if (v instanceof ImageBitmap) return ["ImageBitmap", { w: p.w, h: p.h, data: N.work("pixels", `${p.id} 0 0 ${p.w} ${p.h}`)?.[1] ?? refused("A tainted ImageBitmap") }];
  if (v instanceof MessagePort) return passing?.list.includes(v) ? ["MessagePort", passing.give(v)] : refused("A MessagePort that is not transferred"); if (v instanceof OffscreenCanvas) return passing?.list.includes(v) ? ["OffscreenCanvas", { w: p.w, h: p.h, shows: p.shows ?? null }] : refused("An OffscreenCanvas that is not transferred");
  if (v instanceof DOMRectReadOnly) return ["DOMRect", [v.x, v.y, v.width, v.height]]; if (v instanceof DOMMatrixReadOnly) return ["DOMMatrix", [v.a, v.b, v.c, v.d, v.e, v.f]]; if (v instanceof WasmModule) return ["WebAssembly.Module", N.wasm("send", numberOf(v))]; if (v[KEEP]) refused(`${v.constructor?.name ?? "This"} object`);
});
const made = {
  "WebAssembly.Module": (n) => moduleFor(N.wasm("take", n)), DOMException: ([m, n]) => new DOMException(m, n), Error: (v) => { const C = { TypeError, RangeError, SyntaxError, ReferenceError, EvalError, URIError }[v.name] ?? Error, e = Object.create(C.prototype); for (const k of ["message", "stack", "cause"]) if (k in v) defineProperty(e, k, { value: v[k], writable: true, configurable: true }); return e; },
  File: (v) => new File([v.data], v.name, v), Blob: (v) => new Blob([v.data], v), ImageData: (v) => new ImageData(...v), DOMRect: (v) => new DOMRect(...v), DOMMatrix: (v) => new DOMMatrix(v), MessagePort: (id) => passing.take(id),
  ImageBitmap: (v) => { const b = bitmap(v.w, v.h); N.work("putpixels", `${paper(b).id} ${v.w} ${v.h} 0 0 0 0 ${v.w} ${v.h}`, v.data); return b; }, OffscreenCanvas: (v) => { const c = new OffscreenCanvas(v.w, v.h); if (v.shows !== null) { paper(c).shows = v.shows; N.work("shows", `${paper(c).id} ${v.shows}`); } return c; },
};
N.on("unpack", (name, v) => made[name](v));
const given = (t) => (t === undefined || t === null ? [] : [...(isFn(t[Symbol.iterator]) ? t : t.transfer ?? [])]);
/* Buffers that go along are empty here from then on. */
const sent = (l, bytes) => { for (const b of l) if (b instanceof ArrayBuffer) L.detach(b); return bytes; };
const withPassing = (p, f) => { const was = passing; passing = p; try { return f(); } finally { passing = was; } };
/* In this window a port simply goes along. */
const clone = (v, t) => { if (!isObj(v)) { if (typeof v === "symbol") refused("A symbol"); return v; } const list = given(t); return withPassing({ list, give: (p) => list.indexOf(p), take: (i) => list[i] }, () => N.unpack(sent(list, N.pack(v)))); };
make("structuredClone", { structuredClone(v, o) { return clone(v, o); } }.structuredClone);

/* ---------- messages ---------- */
const portSend = (to, data, ports) => { const go = () => soon(() => fire(to, "message", MessageEvent, { data, ports })), k = keep(to); if (k.on) go(); else k.queue.push(go); };
const portsIn = (l) => l.filter((p) => p instanceof MessagePort);
const MessagePort = share("MessagePort", class MessagePort extends EventTarget {
  constructor(k) { super(); if (k !== OWN) cannot(); keep(this).queue = []; }
  postMessage(d, t) { const to = keep(this).to; if (!to) return; if (to.link) return to.link.post(to.id, d, t); portSend(to, clone(d, t), portsIn(given(t))); }
  start() { const k = keep(this); k.on = true; for (const f of k.queue.splice(0)) f(); } close() { const k = keep(this); if (k.to?.[KEEP]) keep(k.to).to = null; k.to = null; }
});
getter(MessagePort.prototype, "onmessage", function () { return handlerOf(this, "message"); }, function (f) { setHandler(this, "message", f); this.start(); }); on(MessagePort.prototype, "messageerror close"); share("MessageChannel", class MessageChannel { constructor() { this.port1 = new MessagePort(OWN); this.port2 = new MessagePort(OWN); keep(this.port1).to = this.port2; keep(this.port2).to = this.port1; } });
const channels = new Map(); share("BroadcastChannel", class BroadcastChannel extends EventTarget { constructor(n) { super(); this.name = text(n); channels.set(this.name, [...(channels.get(this.name) || []), this]); } postMessage(d) { for (const c of channels.get(this.name) || []) if (c !== this) { const data = clone(d); soon(() => fire(c, "message", MessageEvent, { data, origin: location.origin })); } } close() { channels.set(this.name, (channels.get(this.name) || []).filter((c) => c !== this)); } }); on(BroadcastChannel.prototype, "message messageerror");
/* The way to another thread. `send(port, bytes)` takes it there; port 0 is
   the worker itself. Ports that go over stay joined through their numbers. */
let ports = 0;
const linkTo = (side, send, hear) => {
  const known = new Map(), give = (p) => { const id = `${side}${++ports}`, k = keep(p), q = k.to; if (q?.[KEEP]) { keep(q).to = { link, id }; known.set(id, q); } else if (q?.link) { known.set(id, { pass: q }); } k.to = null; return id; }, take = (id) => { const p = new MessagePort(OWN); keep(p).to = { link, id }; known.set(id, p); return p; };
  const link = {
    post(port, d, t) { const list = given(t); send(port, withPassing({ list, give, take }, () => sent(list, N.pack([d, portsIn(list)])))); },
    got(port, bytes) { const [data, l] = withPassing({ list: [], give, take }, () => N.unpack(bytes)); if (port === "0") return hear(data, l); const to = known.get(port); if (to?.pass) to.pass.link.post(to.pass.id, data, l); else if (to) portSend(to, data, l); },
  }; return link;
};

/* ---------- workers ---------- */
const crew = new Map(); let hired = 0;
const Worker = share("Worker", class Worker extends EventTarget {
  constructor(u, o) {
    super(); const url = whole(u, null) ?? no("SyntaxError", `Failed to construct 'Worker': '${u}' is not a valid URL.`), id = ++hired, k = keep(this), type = text(o?.type ?? "classic");
    if (!/^(blob|data):/.test(url) && parse(url, "")?.[10] !== location.origin) no("SecurityError", `Failed to construct 'Worker': Script at '${url}' cannot be accessed from origin '${location.origin}'.`);
    k.id = id; k.early = []; k.link = linkTo("a", (port, bytes) => { if (k.over) return; if (k.early) k.early.push([port, bytes]); else N.work("post", `${id} ${port}`, bytes); }, (data, l) => fire(this, "message", MessageEvent, { data, ports: l })); crew.set(id, this);
    file(url, "script", (code) => {
      if (k.over) return; if (code === null || !N.work("worker", [id, url, type, text(o?.name ?? "").replace(/\n/g, " ")].join("\n"), toUtf8(code).buffer)) { crew.delete(id); return fire(this, "error", ErrorEvent, { message: "The worker could not be started" }); }
      for (const [port, bytes] of k.early) N.work("post", `${id} ${port}`, bytes); k.early = null;
    });
  }
  postMessage(d, t) { if (!arguments.length) fail("1 argument required, but only 0 present."); keep(this).link.post("0", d, t); } terminate() { const k = keep(this); if (k.over) return; k.over = true; crew.delete(k.id); N.work("dismiss", text(k.id)); }
}); on(Worker.prototype, "message messageerror error");

/* ---------- connections that stay open ---------- */
const lines = new Map(); let dialed = 0;
const WebSocket = share("WebSocket", class WebSocket extends EventTarget {
  constructor(u, p = []) {
    super(); const at = parse(text(u), document.baseURI); let url = at?.[0].replace(/^http/, "ws"); if (!at || !/^wss?:/.test(url)) no("SyntaxError", `Failed to construct 'WebSocket': The URL '${u}' is invalid.`); if (at[9]) no("SyntaxError", "The URL contains a fragment identifier.");
    p = (typeof p === "string" ? [p] : [...p]).map(text); if (new Set(p).size !== p.length || p.some((x) => !/^[!#$%&'*+\-.^\w`|~]+$/.test(x))) no("SyntaxError", "The subprotocol is invalid."); const id = ++dialed; Object.assign(keep(this), { id, url, state: 0, kind: "blob", protocol: "" }); lines.set(id, this); if (!N.work("socket", [id, url, ...p].join("\n"))) soon(() => lineHeard(id, "closed 1006 0", new ArrayBuffer(0)));
  }
  get url() { return keep(this).url; } get readyState() { return keep(this).state; } get protocol() { return keep(this).protocol; } get extensions() { return ""; } get bufferedAmount() { return 0; } get binaryType() { return keep(this).kind; } set binaryType(v) { if (v === "blob" || v === "arraybuffer") keep(this).kind = v; }
  send(d) { const k = keep(this); if (!k.state) no("InvalidStateError", "Failed to execute 'send' on 'WebSocket': Still in CONNECTING state."); if (k.state > 1) return; const words = !(d instanceof Blob || d instanceof ArrayBuffer || ArrayBuffer.isView(d)), b = words ? toUtf8(text(d)) : bytesOf(d); N.work("say", `${k.id} ${words ? "text" : "bytes"}`, b.byteLength === b.buffer.byteLength ? b.buffer : b.slice().buffer); }
  close(code, why = "") { if (code !== undefined && code !== 1000 && !(code >= 3000 && code <= 4999)) no("InvalidAccessError", `The code must be either 1000, or between 3000 and 4999. ${code} is neither.`); const w = toUtf8(text(why)); if (w.length > 123) no("SyntaxError", "The message must not be greater than 123 bytes."); const k = keep(this); if (k.state > 1) return; k.state = 2; N.work("say", `${k.id} close ${code ?? 0}`, w.buffer); }
}); on(WebSocket.prototype, "open message error close"); for (const o of [WebSocket, WebSocket.prototype]) def(o, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
const lineHeard = (id, what, bytes) => {
  const s = lines.get(id); if (!s) return; const k = keep(s), [kind, a, b] = what.split(" ");
  if (kind === "open") { if (k.state) return; k.state = 1; k.protocol = fromUtf8(new Uint8Array(bytes)); fire(s, "open"); }
  else if (kind === "closed") { lines.delete(id); k.state = 3; if (b !== "1") fire(s, "error"); fire(s, "close", CloseEvent, { code: +a, wasClean: b === "1", reason: fromUtf8(new Uint8Array(bytes)) }); }
  else if (k.state === 1) fire(s, "message", MessageEvent, { origin: parse(k.url.replace(/^ws/, "http"), "")?.[10].replace(/^http/, "ws"), data: kind === "text" ? fromUtf8(new Uint8Array(bytes)) : k.kind === "blob" ? new Blob([bytes]) : bytes });
};
/* News the server sends one after the other are not here yet: this fails, as
   if it were gone, and pages go on without. */
{ const C = share("EventSource", class EventSource extends EventTarget { constructor(u) { super(); this.url = whole(u, text(u)); this.readyState = 0; setTimeout(() => { if (this.readyState === 2) return; this.readyState = 2; fire(this, "error"); }, 50); } close() { this.readyState = 2; } }); on(C.prototype, "open message error"); for (const o of [C, C.prototype]) def(o, { CONNECTING: 0, OPEN: 1, CLOSED: 2 }); }
const hears = { socket: lineHeard };
hears.worker = (id, what, bytes) => {
  const w = crew.get(id); if (!w) return; const [kind, port] = what.split(" "); if (kind === "message") return keep(w).link.got(port, bytes);
  if (kind === "error") { const [message, filename, line] = N.unpack(bytes); if (fire(w, "error", ErrorEvent, { cancelable: true, message, filename, lineno: line })) N.report(new Error(message.replace(/^Uncaught (Error: )?/, ""))); } if (kind === "over") crew.delete(id);
};
N.on("heard", (what, id, more, bytes) => hears[what]?.(id, more, bytes));

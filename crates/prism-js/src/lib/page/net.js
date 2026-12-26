
/* ---------- addresses ---------- */
const PARTS = ["href", "protocol", "username", "password", "host", "hostname", "port", "pathname", "search", "hash", "origin"];
const parse = (u, base) => { const s = host("url", `${base}\n${text(u).replace(/[\n\r\t]/g, "")}`); return s ? s.split("\n") : null; };
const whole = (u, or) => { const p = parse(u, document.baseURI); return p ? p[0] : or; };
const blobs = new Map();
const URL = share("URL", class URL {
  #p; #q; constructor(u, base) { this.#p = parse(u, base === undefined ? "" : base); if (!this.#p) fail("Failed to construct 'URL': Invalid URL"); }
  static canParse(u, b) { return parse(u, b === undefined ? "" : b) !== null; } static parse(u, b) { return URL.canParse(u, b) ? new URL(u, b) : null; }
  static createObjectURL(b) { const u = `blob:${location.origin}/${crypto.randomUUID()}`; blobs.set(u, b); return u; } static revokeObjectURL(u) { blobs.delete(u); }
  get searchParams() { if (!this.#q) { this.#q = new URLSearchParams(this.#p[8]); keep(this.#q).tell = (s) => this.#set("search", s); } return this.#q; }
  #set(k, v) { const s = k === "href" ? host("url", "\n" + v) : host("urlset", `${this.#p[0]}\n${k}\n${v}`); if (s) this.#p = s.split("\n"); else if (k === "href") fail("Invalid URL"); }
  toString() { return this.#p[0]; } toJSON() { return this.#p[0]; }
  static { PARTS.forEach((k, i) => getter(this.prototype, k, function () { return this.#p[i]; }, k === "origin" ? undefined : function (v) { this.#set(k, text(v)); if (this.#q && (k === "search" || k === "href")) keep(this.#q).fill(this.#p[8]); })); }
}); make("webkitURL", URL); tag(URL.prototype, "URL");
const form = (s) => encodeURIComponent(s.toWellFormed ? s.toWellFormed() : s).replace(/%20/g, "+").replace(/[!'()~]/g, (c) => "%" + c.charCodeAt(0).toString(16).toUpperCase());
const unform = (s) => { s = s.replace(/\+/g, " "); try { return decodeURIComponent(s); } catch { return s; } };
const pairsOf = (v) => {
  if (isObj(v)) return isFn(v[Symbol.iterator]) ? [...v].map((p) => { const [k, x] = p; return [text(k), text(x)]; }) : Object.entries(v).map(([k, x]) => [k, text(x)]);
  return text(v).replace(/^\?/, "").split("&").filter(Boolean).map((p) => { const i = p.indexOf("="); return i < 0 ? [unform(p), ""] : [unform(p.slice(0, i)), unform(p.slice(i + 1))]; });
};
/* A list of pairs can be walked by itself. */
const pairs = (C, name) => { defineProperty(C.prototype, Symbol.iterator, { value: C.prototype.entries, writable: true, configurable: true }); tag(C.prototype, name); return C; };
const URLSearchParams = pairs(share("URLSearchParams", class URLSearchParams {
  #l; constructor(v = "") { this.#l = pairsOf(v); keep(this).fill = (s) => { this.#l = pairsOf(s); }; } #changed() { const f = keep(this).tell; if (f) { const s = this.toString(); f(s ? "?" + s : ""); } }
  append(k, v) { this.#l.push([text(k), text(v)]); this.#changed(); } delete(k, v) { k = text(k); this.#l = this.#l.filter((p) => p[0] !== k || (v !== undefined && p[1] !== text(v))); this.#changed(); } get(k) { k = text(k); return this.#l.find((p) => p[0] === k)?.[1] ?? null; } getAll(k) { k = text(k); return this.#l.filter((p) => p[0] === k).map((p) => p[1]); } has(k, v) { k = text(k); return this.#l.some((p) => p[0] === k && (v === undefined || p[1] === text(v))); }
  set(k, v) { k = text(k); const i = this.#l.findIndex((p) => p[0] === k); if (i < 0) this.#l.push([k, text(v)]); else { this.#l[i][1] = text(v); this.#l = this.#l.filter((p, n) => n <= i || p[0] !== k); } this.#changed(); } sort() { this.#l.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)); this.#changed(); }
  /* Walks go by place, so one may change the list it walks. */
  forEach(f, t) { for (let i = 0; i < this.#l.length; i++) apply(f, t, [this.#l[i][1], this.#l[i][0], this]); } *entries() { for (let i = 0; i < this.#l.length; i++) yield [this.#l[i][0], this.#l[i][1]]; } *keys() { for (let i = 0; i < this.#l.length; i++) yield this.#l[i][0]; } *values() { for (let i = 0; i < this.#l.length; i++) yield this.#l[i][1]; } get size() { return this.#l.length; } toString() { return this.#l.map(([k, v]) => `${form(k)}=${form(v)}`).join("&"); }
}), "URLSearchParams");

/* ---------- bytes and files ---------- */
const toUtf8 = (s) => new Uint8Array(N.toUtf8(text(s))), fromUtf8 = (b) => N.fromUtf8(b);
share("TextEncoder", class TextEncoder { get encoding() { return "utf-8"; } encode(s = "") { return toUtf8(s); } encodeInto(s, to) { const b = toUtf8(s), n = Math.min(b.length, to.length); to.set(b.subarray(0, n)); return { read: s.length, written: n }; } });
const viewOf = (b) => (b instanceof ArrayBuffer ? new Uint8Array(b) : new Uint8Array(b.buffer, b.byteOffset, b.byteLength));
const TextDecoder = share("TextDecoder", class TextDecoder {
  #rest = null; constructor(e = "utf-8", o) { this.encoding = text(e).toLowerCase().replace("utf8", "utf-8"); this.fatal = !!o?.fatal; this.ignoreBOM = !!o?.ignoreBOM; }
  decode(b, o) {
    let v = b === undefined ? new Uint8Array(0) : viewOf(b); if (/16/.test(this.encoding)) { let s = ""; for (let i = 0; i + 1 < v.length; i += 2) s += String.fromCharCode(v[i] | (v[i + 1] << 8)); return s; }
    if (this.#rest) { v = join([this.#rest, v]); this.#rest = null; }
    // A letter cut in two waits for its other half.
    if (o?.stream) for (let k = 1; k <= 3 && k <= v.length; k++) { const c = v[v.length - k]; if (c >= 0xc0) { if (k < (c >= 0xf0 ? 4 : c >= 0xe0 ? 3 : 2)) { this.#rest = v.slice(v.length - k); v = v.subarray(0, v.length - k); } break; } if (c < 0x80) break; }
    const s = fromUtf8(v); if (this.fatal && s.includes("\ufffd")) fail("The encoded data was not valid."); return s;
  }
});
const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/", method = (o) => { for (const k of ownKeys(o)) make(k, o[k]); };
method({
  btoa(s) { s = text(s); const out = []; for (let i = 0; i < s.length; i += 3) { const a = s.charCodeAt(i), b = s.charCodeAt(i + 1), c = s.charCodeAt(i + 2); if (a > 255 || b > 255 || c > 255) no("InvalidCharacterError", "The string to be encoded contains characters outside of the Latin1 range."); out.push(B64[a >> 2] + B64[((a & 3) << 4) | (b >> 4)] + (i + 1 < s.length ? B64[((b & 15) << 2) | (c >> 6)] : "=") + (i + 2 < s.length ? B64[c & 63] : "=")); } return out.join(""); },
  atob(s) { s = text(s).replace(/[\t\n\f\r ]/g, "").replace(/={1,2}$/, ""); if (s.length % 4 === 1 || /[^A-Za-z0-9+/]/.test(s)) no("InvalidCharacterError", "The string to be decoded is not correctly encoded."); const out = []; let bits = 0, n = 0; for (let i = 0; i < s.length; i++) { bits = ((bits << 6) | B64.indexOf(s[i])) & 0xffffff; n += 6; if (n >= 8) { n -= 8; out.push(String.fromCharCode((bits >> n) & 255)); } } return out.join(""); },
});
const join = (list) => { let n = 0; for (const b of list) n += b.length; const out = new Uint8Array(n); n = 0; for (const b of list) { out.set(b, n); n += b.length; } return out; };
const latin = (b) => { const l = []; for (let i = 0; i < b.length; i += 4096) l.push(String.fromCharCode(...b.subarray(i, i + 4096))); return l.join(""); };
const bytesOf = (p) => (p instanceof Blob ? keep(p).data : p instanceof ArrayBuffer || ArrayBuffer.isView(p) ? viewOf(p) : toUtf8(p));
const Blob = share("Blob", class Blob {
  constructor(parts = [], o) { const k = keep(this); k.data = join([...parts].map(bytesOf)); k.type = text(o?.type ?? "").toLowerCase(); } get size() { return keep(this).data.length; } get type() { return keep(this).type; } slice(a, b, type = "") { return new Blob([keep(this).data.slice(a, b)], { type }); }
  async arrayBuffer() { return keep(this).data.slice().buffer; } async bytes() { return keep(this).data.slice(); } async text() { return fromUtf8(keep(this).data); } stream() { return streamOf(keep(this).data); }
}); tag(Blob.prototype, "Blob");
const File = share("File", class File extends Blob { constructor(p, name, o) { super(p, o); this.name = text(name); this.lastModified = o?.lastModified ?? Date.now(); this.webkitRelativePath = ""; } }); tag(File.prototype, "File"); share("FileList", class FileList { });
share("FileReader", class FileReader extends EventTarget {
  constructor() { super(); this.readyState = 0; this.result = this.error = null; } #read(f) { this.readyState = 1; soon(() => { this.result = f(); this.readyState = 2; fire(this, "load", ProgressEvent); fire(this, "loadend", ProgressEvent); }); }
  readAsText(b) { this.#read(() => fromUtf8(bytesOf(b))); } readAsArrayBuffer(b) { this.#read(() => bytesOf(b).slice().buffer); } readAsDataURL(b) { this.#read(() => `data:${b.type || "application/octet-stream"};base64,${btoa(latin(bytesOf(b)))}`); } readAsBinaryString(b) { this.#read(() => latin(bytesOf(b))); } abort() { }
}); on(FileReader.prototype, "load loadend loadstart error abort progress"); def(FileReader, { EMPTY: 0, LOADING: 1, DONE: 2 });
const FormData = pairs(share("FormData", class FormData {
  #l = []; constructor(f, by) { if (!f) return; for (const e of f.elements) { const n = e.name; if (!n || e.disabled || /^(button|reset|image|file|fieldset)$/.test(e.type) || (e.type === "submit" && e !== by) || (/^(checkbox|radio)$/.test(e.type) && !e.checked)) continue; if (e.tagName === "SELECT") for (const o of e.selectedOptions) this.append(n, o.value); else if (e.value !== undefined) this.append(n, e.value); } fire(f, "formdata", FormDataEvent, { formData: this }); }
  #v(v, name) { return v instanceof Blob ? (v instanceof File && name === undefined ? v : new File([v], name ?? "blob", { type: v.type })) : text(v); } append(k, v, n) { this.#l.push([text(k), this.#v(v, n)]); } set(k, v, n) { k = text(k); const i = this.#l.findIndex((p) => p[0] === k); if (i < 0) return this.append(k, v, n); this.#l[i] = [k, this.#v(v, n)]; this.#l = this.#l.filter((p, x) => x <= i || p[0] !== k); }
  get(k) { return this.#l.find((p) => p[0] === k)?.[1] ?? null; } getAll(k) { return this.#l.filter((p) => p[0] === k).map((p) => p[1]); } has(k) { return this.#l.some((p) => p[0] === k); } delete(k) { this.#l = this.#l.filter((p) => p[0] !== k); } /* Walks go by place, so one may change the list it walks. */
  forEach(f, t) { for (let i = 0; i < this.#l.length; i++) apply(f, t, [this.#l[i][1], this.#l[i][0], this]); } *entries() { for (let i = 0; i < this.#l.length; i++) yield [this.#l[i][0], this.#l[i][1]]; } *keys() { for (let i = 0; i < this.#l.length; i++) yield this.#l[i][0]; } *values() { for (let i = 0; i < this.#l.length; i++) yield this.#l[i][1]; }
}), "FormData");

/* ---------- streams: enough to read an answer, or to make one ---------- */
const ReadableStream = share("ReadableStream", class ReadableStream {
  #queue = []; #wait = []; #over = false; #err = null; #from; #locked = false; #pulling = false;
  constructor(from) {
    this.#from = from ||= {}; const give = (r) => { const w = this.#wait.shift(); if (w) w[0](r); else return false; return true; };
    const c = keep(this).control = { enqueue: (v) => { if (!give({ value: v, done: false })) this.#queue.push(v); }, close: () => { this.#over = true; while (give({ value: undefined, done: true })); }, error: (e) => { this.#err = { e }; for (const w of this.#wait.splice(0)) w[1](e); }, get desiredSize() { return 1; } };
    let r; try { r = from.start?.(c); } catch (e) { c.error(e); } keep(this).ready = Promise.resolve(r);
  }
  get locked() { return this.#locked; }
  #read() { return new Promise((y, n) => { if (this.#queue.length) return y({ value: this.#queue.shift(), done: false }); if (this.#err) return n(this.#err.e); if (this.#over) return y({ value: undefined, done: true }); this.#wait.push([y, n]); this.#pull(); }); }
  #pull() { if (!this.#from.pull || this.#pulling) return; this.#pulling = true; const c = keep(this).control; keep(this).ready.then(() => this.#from.pull(c)).then(() => { this.#pulling = false; if (this.#wait.length && !this.#over) this.#pull(); }, (e) => c.error(e)); }
  getReader() { if (this.#locked) fail("ReadableStream is locked"); this.#locked = true; return { read: () => this.#read(), releaseLock: () => { this.#locked = false; }, cancel: (w) => this.cancel(w), closed: new Promise(() => { }) }; }
  async cancel(why) { this.#over = true; this.#queue = []; return this.#from.cancel?.(why); } async *[Symbol.asyncIterator]() { for (; ;) { const r = await this.#read(); if (r.done) return; yield r.value; } } values() { return this[Symbol.asyncIterator](); }
  tee() { const two = [new ReadableStream(), new ReadableStream()], all = two.map((s) => keep(s).control); (async () => { try { for await (const v of this) for (const c of all) c.enqueue(v); for (const c of all) c.close(); } catch (e) { for (const c of all) c.error(e); } })(); return two; }
  pipeThrough(t) { this.pipeTo(t.writable).catch(() => { }); return t.readable; } async pipeTo(w) { const to = w.getWriter(); for await (const v of this) await to.write(v); await to.close(); }
});
const WritableStream = share("WritableStream", class WritableStream { #to; constructor(to) { this.#to = to ||= {}; to.start?.({ error() { } }); } get locked() { return false; } getWriter() { const s = this.#to; return { write: async (v) => s.write?.(v, { error() { } }), close: async () => s.close?.(), abort: async (e) => s.abort?.(e), releaseLock() { }, ready: Promise.resolve(), closed: Promise.resolve(), desiredSize: 1 }; } });
const TransformStream = share("TransformStream", class TransformStream { constructor(t) { t ||= {}; const out = (this.readable = new ReadableStream()), k = keep(out).control, c = { enqueue: k.enqueue, terminate: k.close, error: k.error }; t.start?.(c); const safe = (f) => async (v) => { try { await f(v); } catch (e) { k.error(e); throw e; } }; this.writable = new WritableStream({ write: safe((v) => (t.transform ? t.transform(v, c) : k.enqueue(v))), close: safe(async () => { await t.flush?.(c); k.close(); }) }); } });
const squeezer = (name, what) => share(name, class extends TransformStream { constructor(how) {
	if (!["gzip", "deflate", "deflate-raw"].includes(how)) throw new TypeError(`Failed to construct '${name}': Unsupported compression format: '${how}'`);
	const all = []; super({ transform(v) { all.push(bytesOf(v)); }, flush(c) { const h = N.ask(what, null, `${how}\n${all.map(hex).join("")}`); if (h == null) throw new TypeError("The compressed data was not valid."); c.enqueue(unhex(h)); } }); } }); squeezer("CompressionStream", "pack"); squeezer("DecompressionStream", "unpack");
share("TextDecoderStream", class TextDecoderStream extends TransformStream { constructor(e) { const d = new TextDecoder(e); super({ transform(v, c) { c.enqueue(d.decode(v, { stream: true })); } }); } }); share("TextEncoderStream", class TextEncoderStream extends TransformStream { constructor() { super({ transform(v, c) { c.enqueue(toUtf8(v)); } }); } });
const streamOf = (b) => new ReadableStream({ start(c) { if (b.length) c.enqueue(b); c.close(); } });

/* ---------- asking for files ---------- */
const Headers = pairs(share("Headers", class Headers {
  #m = new Map(); constructor(h) { if (h) for (const [k, v] of isFn(h[Symbol.iterator]) ? h : Object.entries(h)) this.append(k, v); }
  append(k, v) { k = text(k).toLowerCase(); v = text(v).trim(); this.#m.set(k, this.#m.has(k) ? `${this.#m.get(k)}, ${v}` : v); } set(k, v) { this.#m.set(text(k).toLowerCase(), text(v).trim()); } get(k) { return this.#m.get(text(k).toLowerCase()) ?? null; } has(k) { return this.#m.has(text(k).toLowerCase()); } delete(k) { this.#m.delete(text(k).toLowerCase()); } getSetCookie() { return []; }
  forEach(f, t) { for (const [k, v] of this) apply(f, t, [v, k, this]); } *entries() { yield* [...this.#m].sort((a, b) => (a[0] < b[0] ? -1 : 1)); } *keys() { for (const p of this.entries()) yield p[0]; } *values() { for (const p of this.entries()) yield p[1]; }
}), "Headers");
const packed = (b) => {
  if (b === null || b === undefined) return [null, null]; if (b instanceof URLSearchParams) return [toUtf8(b), "application/x-www-form-urlencoded;charset=UTF-8"]; if (b instanceof Blob) return [keep(b).data, b.type || null]; if (b instanceof ArrayBuffer || ArrayBuffer.isView(b)) return [viewOf(b).slice(), null];
  if (!(b instanceof FormData)) return [toUtf8(b), "text/plain;charset=UTF-8"];
  const line = "----PrismForm" + Math.random().toString(36).slice(2), l = []; for (const [k, v] of b) l.push(toUtf8(`--${line}\r\nContent-Disposition: form-data; name="${k.replace(/"/g, "%22")}"${v instanceof File ? `; filename="${v.name.replace(/"/g, "%22")}"\r\nContent-Type: ${v.type || "application/octet-stream"}` : ""}\r\n\r\n`), bytesOf(v), toUtf8("\r\n")); l.push(toUtf8(`--${line}--\r\n`)); return [join(l), `multipart/form-data; boundary=${line}`];
};
const body = (o, data, stream = null) => { Object.assign(keep(o), { data, stream, used: false }); };
const withBody = (C) => def(C.prototype, {
  get bodyUsed() { return keep(this).used; }, get body() { const k = keep(this); return (k.stream ||= k.data === null ? null : streamOf(k.data)); }, async bytes() { const k = keep(this); if (k.used) fail("body stream already read"); k.used = true; if (k.data !== null) return k.data; if (!k.stream) return new Uint8Array(0); const l = []; for await (const v of k.stream) l.push(bytesOf(v)); return join(l); },
  async arrayBuffer() { return (await this.bytes()).slice().buffer; }, async text() { return fromUtf8(await this.bytes()); }, async json() { return JSON.parse(await this.text()); }, async blob() { return new Blob([await this.bytes()], { type: this.headers.get("content-type") ?? "" }); }, async formData() { const f = new FormData(); for (const [k, v] of new URLSearchParams(await this.text())) f.append(k, v); return f; },
});
const Request = share("Request", class Request {
  constructor(u, o) {
    const r = u instanceof Request ? u : null; o ||= {}; this.url = r ? r.url : whole(u, null) ?? fail("Failed to parse URL from " + u); this.method = text(o.method ?? r?.method ?? "GET").toUpperCase(); this.headers = new Headers(o.headers ?? r?.headers); this.signal = o.signal ?? r?.signal ?? new AbortSignal(OWN);
    for (const [k, or] of [["mode", "cors"], ["credentials", "same-origin"], ["cache", "default"], ["redirect", "follow"], ["referrer", "about:client"], ["referrerPolicy", ""], ["integrity", ""], ["keepalive", false], ["destination", ""]]) this[k] = o[k] ?? r?.[k] ?? or;
    const [data, type] = o.body !== undefined ? packed(o.body) : [r ? keep(r).data : null, null]; if (data && /^(GET|HEAD)$/.test(this.method)) fail("Request with GET/HEAD method cannot have body."); if (type && !this.headers.has("content-type")) this.headers.set("content-type", type); body(this, data);
  } clone() { return new Request(this); }
}); withBody(Request); tag(Request.prototype, "Request");
const Response = share("Response", class Response {
  constructor(b = null, o) { o ||= {}; const s = b instanceof ReadableStream, [data, type] = s ? [null, null] : packed(b); Object.assign(keep(this), { status: o.status ?? 200, statusText: o.statusText ?? "", url: "", type: "default", redirected: false }); this.headers = new Headers(o.headers); if (type && !this.headers.has("content-type")) this.headers.set("content-type", type); body(this, data, s ? b : null); }
  get status() { return keep(this).status; } get ok() { const s = keep(this).status; return s >= 200 && s < 300; } get statusText() { return keep(this).statusText; } get url() { return keep(this).url; } get type() { return keep(this).type; } get redirected() { return keep(this).redirected; }
  clone() { const k = keep(this); if (k.used) fail("Response body is already used"); const r = new Response(null, { headers: this.headers }), { status, statusText, url, type, redirected } = k; Object.assign(keep(r), { status, statusText, url, type, redirected }); if (k.data === null && k.stream) { const [a, b] = k.stream.tee(); k.stream = a; keep(r).stream = b; } else keep(r).data = k.data; return r; }
  static json(v, o) { const headers = new Headers(o?.headers); if (!headers.has("content-type")) headers.set("content-type", "application/json"); return new Response(JSON.stringify(v), { ...o, headers }); } static error() { const r = new Response(); Object.assign(keep(r), { status: 0, type: "error" }); return r; } static redirect(u, status = 302) { return new Response(null, { status, headers: { location: u } }); }
}); withBody(Response); tag(Response.prototype, "Response");

const asked = new Map(); let count = 0;
/* `how` says what for: "cors" and "no-cors" for data, "script" and "style"
   for parts of the page. The answer is `{ status, url, headers }` and its
   bytes, or null. */
const describeAsk = (id, r) => [id, r.url, r.method ?? "GET", r.how ?? "cors", r.credentials ?? "same-origin", ...(r.headers ? [...r.headers].map(([k, v]) => `${k}:${v.replace(/[\r\n]/g, " ")}`) : [])].join("\n");
const request = (r, done) => { const id = ++count; asked.set(id, done); N.send(describeAsk(id, r), (r.data ?? new Uint8Array(0)).slice().buffer); return id; };
N.on("arrived", (id, about_, buffer) => { const f = asked.get(id); asked.delete(id); if (f) f(about_ ? JSON.parse(about_) : null, buffer); });
/* What needs no network: undefined for addresses that do, null if gone. */
const local = (u) => {
  if (u.startsWith("blob:")) { const b = blobs.get(u); return b ? { type: b.type, data: keep(b).data } : null; } const m = /^data:([^,]*?)(;base64)?,([^]*)$/.exec(u); if (!m) return undefined;
  const s = unescapeBytes(m[3]); return { type: m[1] || "text/plain", data: m[2] ? Uint8Array.from(atob(latin(s)), (c) => c.charCodeAt(0)) : s };
};
const unescapeBytes = (s) => { try { return toUtf8(decodeURIComponent(s)); } catch { return toUtf8(s); } };
/* A file for the page itself, as text; null if it did not come. */
const file = (url, how, done) => { const here = local(url); if (here !== undefined) return soon(() => done(here && fromUtf8(here.data), url)); request({ url, how }, (a, b) => done(a && a.status < 400 ? a.text ?? fromUtf8(new Uint8Array(b)) : null, a?.url ?? url)); };
method({
  fetch(u, o) {
    return new Promise((yes, not) => {
      const r = new Request(u, o), s = r.signal; if (s.aborted) return not(s.reason); const here = local(r.url), failed = () => not(new TypeError("Failed to fetch"));
      if (here !== undefined) { if (!here) return failed(); const p = new Response(here.data, { headers: { "content-type": here.type } }); keep(p).url = r.url; return yes(p); }
      const id = request({ url: r.url, method: r.method, headers: r.headers, how: r.mode, credentials: r.credentials, data: keep(r).data }, (a, buffer) => {
        if (!a) return failed(); const p = new Response(/^(101|204|205|304)$/.test(a.status) ? null : new Uint8Array(buffer), { status: a.status, headers: a.headers }), type = a.opaque ? "opaque" : parse(a.url, "")?.[10] === location.origin ? "basic" : "cors"; Object.assign(keep(p), { url: a.url, redirected: a.url !== r.url.split("#")[0], type, statusText: a.status === 200 ? "OK" : "" }); if (a.opaque) keep(p).status = 0; yes(p);
      }); s.addEventListener("abort", () => { if (asked.delete(id)) not(s.reason); });
    });
  }
});
const XHRTarget = share("XMLHttpRequestEventTarget", class XMLHttpRequestEventTarget extends EventTarget { }); on(XHRTarget.prototype, "loadstart progress abort error load timeout loadend"); const Upload = share("XMLHttpRequestUpload", class XMLHttpRequestUpload extends XHRTarget { });
const XMLHttpRequest = share("XMLHttpRequest", class XMLHttpRequest extends XHRTarget {
  #r = null; #h = null; #b = null; #type = ""; #id = 0; #state = 0; #status = 0; #url = ""; constructor() { super(); this.timeout = 0; this.withCredentials = false; keep(this).upload = new Upload(); }
  get readyState() { return this.#state; } get status() { return this.#status; } get statusText() { return this.#status === 200 ? "OK" : ""; } get responseURL() { return this.#url; } get upload() { return keep(this).upload; } get responseType() { return this.#type; } set responseType(v) { this.#type = v; }
  #to(n) { this.#state = n; fire(this, "readystatechange"); } #end(kind, n) { this.#to(4); fire(this, kind, ProgressEvent, n); fire(this, "loadend", ProgressEvent, n); }
  open(m, u, wait = true) { this.#r = { method: text(m).toUpperCase(), url: whole(u, null) ?? no("SyntaxError", "Invalid URL"), headers: new Headers(), wait }; this.#h = this.#b = null; this.#status = 0; asked.delete(this.#id); this.#to(1); } setRequestHeader(k, v) { if (this.#state !== 1) no("InvalidStateError", "The object's state must be OPENED."); this.#r.headers.append(k, v); } overrideMimeType() { }
  send(b) {
    const r = this.#r ?? no("InvalidStateError", "The object's state must be OPENED."), [data, type] = /^(GET|HEAD)$/.test(r.method) ? [null, null] : packed(b); if (type && !r.headers.has("content-type")) r.headers.set("content-type", type); fire(this, "loadstart", ProgressEvent);
    const done = (a, buffer) => { this.#id = 0; if (!a) return this.#end("error"); this.#status = a.status; this.#url = a.url; this.#h = new Headers(a.headers); this.#to(2); this.#b = buffer; this.#to(3); const n = { loaded: buffer.byteLength, total: buffer.byteLength, lengthComputable: true }; fire(this, "progress", ProgressEvent, n); this.#end("load", n); };
    const here = local(r.url), ask = { ...r, data, credentials: this.withCredentials ? "include" : "same-origin" }; if (here !== undefined) { soon(() => done(here && { status: 200, url: r.url, headers: [["content-type", here.type]] }, here?.data.slice().buffer)); return; }
    if (!r.wait) { const [a, buffer] = N.sendNow(describeAsk(0, ask), (data ?? new Uint8Array(0)).slice().buffer); return done(a ? JSON.parse(a) : null, buffer); }
    const id = (this.#id = request(ask, done)); if (this.timeout > 0) setTimeout(() => { if (asked.delete(id)) { this.#id = 0; this.#end("timeout"); } }, this.timeout);
  }
  abort() { if (this.#id && asked.delete(this.#id)) { this.#id = 0; this.#end("abort"); } this.#state = 0; } getResponseHeader(k) { return this.#h?.get(k) ?? null; } getAllResponseHeaders() { return this.#h ? [...this.#h].map(([k, v]) => `${k}: ${v}\r\n`).join("") : ""; }
  get responseText() { return this.#b ? fromUtf8(new Uint8Array(this.#b)) : ""; } get responseXML() { return this.#b ? new DOMParser().parseFromString(this.responseText, "text/html") : null; }
  get response() { const t = this.#type; if (t === "" || t === "text") return this.responseText; if (this.#state !== 4 || !this.#b) return null; if (t === "json") { try { return JSON.parse(this.responseText); } catch { return null; } } if (t === "arraybuffer") return this.#b; if (t === "blob") return new Blob([this.#b], { type: this.getResponseHeader("content-type") ?? "" }); return t === "document" ? this.responseXML : null; }
}); on(XMLHttpRequest.prototype, "readystatechange"); for (const o of [XMLHttpRequest, XMLHttpRequest.prototype]) def(o, { UNSENT: 0, OPENED: 1, HEADERS_RECEIVED: 2, LOADING: 3, DONE: 4 });
/* Connections that stay open are not there yet: they fail, as if the server
   were gone, and pages go on without. */
for (const [name, over, states] of [["WebSocket", 3, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 }], ["EventSource", 2, { CONNECTING: 0, OPEN: 1, CLOSED: 2 }]]) {
  const C = share(name, { [name]: class extends EventTarget { constructor(u) { super(); this.url = whole(u, text(u)); this.readyState = 0; setTimeout(() => { if (this.readyState === over) return; this.readyState = over; fire(this, "error"); if (over === 3) fire(this, "close", CloseEvent, { code: 1006 }); }, 50); } send() { if (this.readyState < 1) no("InvalidStateError", "Still in CONNECTING state."); } close() { this.readyState = over; } } }[name]); on(C.prototype, "open message error close"); for (const o of [C, C.prototype]) def(o, states);
}

/* ---------- messages ---------- */
const MessagePort = share("MessagePort", class MessagePort extends EventTarget { constructor(k) { super(); if (k !== OWN) cannot(); keep(this).queue = []; } postMessage(d) { const to = keep(this).to; if (!to) return; const data = structuredClone(d), go = () => soon(() => fire(to, "message", MessageEvent, { data })); if (keep(to).on) go(); else keep(to).queue.push(go); } start() { const k = keep(this); k.on = true; for (const f of k.queue.splice(0)) f(); } close() { const k = keep(this); if (k.to) keep(k.to).to = null; k.to = null; } });
getter(MessagePort.prototype, "onmessage", function () { return handlerOf(this, "message"); }, function (f) { setHandler(this, "message", f); this.start(); }); on(MessagePort.prototype, "messageerror"); share("MessageChannel", class MessageChannel { constructor() { this.port1 = new MessagePort(OWN); this.port2 = new MessagePort(OWN); keep(this.port1).to = this.port2; keep(this.port2).to = this.port1; } });
const channels = new Map(); share("BroadcastChannel", class BroadcastChannel extends EventTarget { constructor(n) { super(); this.name = text(n); channels.set(this.name, [...(channels.get(this.name) || []), this]); } postMessage(d) { for (const c of channels.get(this.name) || []) if (c !== this) soon(() => fire(c, "message", MessageEvent, { data: structuredClone(d), origin: location.origin })); } close() { channels.set(this.name, (channels.get(this.name) || []).filter((c) => c !== this)); } }); on(BroadcastChannel.prototype, "message messageerror");
share("Worker", class Worker extends EventTarget { constructor() { super(); soon(() => fire(this, "error", ErrorEvent, { message: "Workers are not here yet" })); } postMessage() { } terminate() { } }); on(Worker.prototype, "message messageerror error");

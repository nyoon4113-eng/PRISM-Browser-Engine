
/* ---------- databases ----------
   Rust keeps tables of bytes in the order of their keys (prism-net's
   base.rs). A store is a table from its keys to its values; an index is one
   from its keys, each followed by the key of the row, to that key. */
const u32 = (n) => [n & 255, (n >> 8) & 255, (n >> 16) & 255, n >>> 24];
const framed = (l) => { let n = 0; for (const b of l) n += b.byteLength + 4; const out = new Uint8Array(n); n = 0; for (const b of l) { out.set(u32(b.byteLength), n); out.set(b instanceof ArrayBuffer ? new Uint8Array(b) : b, n + 4); n += b.byteLength + 4; } return out.buffer; };
const unframed = (b) => { const l = [], v = new DataView(b); for (let i = 0; i < b.byteLength;) { const n = v.getUint32(i, true); l.push(b.slice(i + 4, i + 4 + n)); i += 4 + n; } return l; };
const baseDo = (what, table, args, bytes = []) => N.work("db", `${what}\n${table}\n${args.join(" ")}`, framed(bytes));
const NONE = new Uint8Array(0), LAST = new Uint8Array([255]), withLast = (k) => join([new Uint8Array(k), LAST]);
const keyOf = (v) => N.toKey(v) ?? no("DataError", "The parameter is not a valid key.");
const keyBytes = (k) => (k instanceof Uint8Array ? k : new Uint8Array(k)), compareBytes = (a, b) => { a = keyBytes(a); b = keyBytes(b); const n = Math.min(a.length, b.length); for (let i = 0; i < n; i++) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1; return a.length - b.length; };
const strings = (l) => { const names = [...l].sort(); return Object.assign(Object.create(DOMStringList.prototype), names, { length: names.length }); };
const DOMStringList = share("DOMStringList", class DOMStringList { item(i) { return this[i] ?? null; } contains(s) { return [...this].includes(text(s)); } }); def(DOMStringList.prototype, { [Symbol.iterator]: Array.prototype.values });

const IDBKeyRange = share("IDBKeyRange", class IDBKeyRange {
  constructor(k, lower, upper, lowerOpen, upperOpen) { if (k !== OWN) cannot(); const o = { lower, upper, lowerOpen, upperOpen, from: lower === undefined ? NONE : lowerOpen ? withLast(keyOf(lower)) : keyOf(lower), to: upper === undefined ? LAST : upperOpen ? keyOf(upper) : withLast(keyOf(upper)) }; if (compareBytes(o.from, o.to) >= 0) no("DataError", "The lower key is greater than the upper key."); Object.assign(keep(this), o); }
  static only(v) { return new IDBKeyRange(OWN, v, v, false, false); } static lowerBound(v, open = false) { return new IDBKeyRange(OWN, v, undefined, !!open, true); } static upperBound(v, open = false) { return new IDBKeyRange(OWN, undefined, v, true, !!open); } static bound(a, b, x = false, y = false) { return new IDBKeyRange(OWN, a, b, !!x, !!y); }
  includes(v) { const k = keyOf(v), r = keep(this); return compareBytes(k, r.from) >= 0 && compareBytes(k, r.to) < 0; }
}); for (const k of ["lower", "upper", "lowerOpen", "upperOpen"]) getter(IDBKeyRange.prototype, k, function () { return keep(this)[k]; });
const rangeOf = (q, must) => { if (q === undefined || q === null) { if (must) no("DataError", "No key or key range specified."); return [NONE, LAST]; } if (q instanceof IDBKeyRange) return [keep(q).from, keep(q).to]; const k = keyOf(q); return [k, withLast(k)]; };

/* What a key path finds: a name, names with dots, or a list of those. */
const walkPath = (v, path) => { if (path === "") return v; for (const k of path.split(".")) { if (v === undefined || v === null) return undefined; if (k === "length" && typeof v === "string") v = v.length; else v = Object.hasOwn(Object(v), k) || v instanceof Blob ? v[k] : undefined; } return v; };
const byPath = (v, path) => { if (!Array.isArray(path)) return walkPath(v, path); const l = path.map((p) => walkPath(v, p)); return l.includes(undefined) ? undefined : l; };
const goodPath = (p) => { const l = Array.isArray(p) ? p : [p]; if (!l.length || l.some((s) => s !== "" && !s.split(".").every((x) => /^[$_\p{ID_Start}][$\u200c\u200d\p{ID_Continue}]*$/u.test(x)))) no("SyntaxError", "The keyPath argument contains an invalid key path."); };

const IDBRequest = share("IDBRequest", class IDBRequest extends EventTarget {
  constructor(k, source = null, tx = null) { super(); if (k !== OWN) cannot(); Object.assign(keep(this), { source, tx, done: false, result: undefined, error: null }); }
  get readyState() { return keep(this).done ? "done" : "pending"; } get source() { return keep(this).source; } get transaction() { return keep(this).tx; }
  get result() { const k = keep(this); if (!k.done) no("InvalidStateError", "The request has not finished."); return k.result; } get error() { const k = keep(this); if (!k.done) no("InvalidStateError", "The request has not finished."); return k.error; }
}); on(IDBRequest.prototype, "success error"); const IDBOpenDBRequest = share("IDBOpenDBRequest", class IDBOpenDBRequest extends IDBRequest { }); on(IDBOpenDBRequest.prototype, "upgradeneeded blocked");
const IDBVersionChangeEvent = share("IDBVersionChangeEvent", class IDBVersionChangeEvent extends Event { constructor(t, o) { super(t, o); defineProperty(this, "oldVersion", { value: o?.oldVersion ?? 0 }); defineProperty(this, "newVersion", { value: o?.newVersion ?? null }); } });
/* An answer: the event goes to the request, then its transaction, then the
   database. */
const answer = (r, result, error) => {
  const k = keep(r); k.done = true; k.result = result; k.error = error ?? null; const e = new Event(error ? "error" : "success", { bubbles: !!error, cancelable: !!error }), a = about(e); a.trusted = true; const path = k.tx && !(r instanceof IDBOpenDBRequest) ? [r, k.tx, keep(k.tx).db] : [r];
  a.target = r; a.path = path; let threw = false; path.forEach((t, i) => { if (!a.stop && (i === 0 || a.bubbles)) { const n = failures; hear(t, e, a, i ? 3 : 2); if (failures !== n) threw = true; } }); a.at = null; a.phase = 0; return { stays: !error || a.no, threw };
};

const live = new Set();                                         // transactions that are not over
const IDBTransaction = share("IDBTransaction", class IDBTransaction extends EventTarget {
  constructor(k, db, names, mode, durability = "default") { super(); if (k !== OWN) cannot(); Object.assign(keep(this), { db, names, mode, durability, work: [], state: "active", error: null, stores: new Map(), id: 0, going: false }); live.add(this); soon(() => { const t = keep(this); if (t.state === "active") t.state = "idle"; turn(this); }); }
  get db() { return keep(this).db; } get mode() { return keep(this).mode; } get durability() { return keep(this).durability; } get error() { return keep(this).error; } get objectStoreNames() { return strings(keep(this).names ?? Object.keys(keep(keep(this).db).meta.stores)); }
  objectStore(n) { const k = keep(this); n = text(n); if (k.state === "over") no("InvalidStateError", "The transaction has finished."); if ((k.names && !k.names.includes(n)) || !Object.hasOwn(keep(k.db).meta.stores, n)) no("NotFoundError", "The specified object store was not found."); let s = k.stores.get(n); if (!s) k.stores.set(n, (s = new IDBObjectStore(OWN, this, n))); return s; }
  abort() { const k = keep(this); if (k.state === "over" || k.state === "ending") no("InvalidStateError", "The transaction has finished."); stopTx(this, null); }
  commit() { const k = keep(this); if (k.state === "over") no("InvalidStateError", "The transaction has finished."); k.ending = true; }
}); on(IDBTransaction.prototype, "complete error abort");
const starts = (tx) => { const k = keep(tx); if (k.id) return true; const all = keep(k.db); for (const o of live) { if (o === tx) break; const t = keep(o); if (keep(t.db).name !== all.name || (t.mode === "readonly" && k.mode === "readonly")) continue; if (!t.names || !k.names || t.names.some((n) => k.names.includes(n))) return false; } const parts = (k.names ?? [""]).map((n) => `${encodeURIComponent(all.name)}/${n && encodeURIComponent(n) + "/"}`), got = baseDo("begin", parts.join(" "), [k.mode === "readonly" ? 0 : 1]);
  // Another window or worker is busy there.
  if (!got) { if (!k.again) k.again = setTimeout(() => { k.again = 0; turn(tx); }, 2); return false; }
  k.id = +got[0]; if (k.mode === "readwrite" && k.names.some((n) => all.meta.stores[n]?.auto)) { const m = getMeta(all.name); for (const n of k.names) if (m?.stores[n]) all.meta.stores[n].next = m.stores[n].next; } return true; };
/* Does the next thing of a transaction, or ends it when nothing is left. */
const turn = (tx) => {
  const k = keep(tx); if (k.going || k.state === "over" || k.hold) return; if (!starts(tx)) return; const next = k.work.shift();
  if (!next) { k.state = "over"; live.delete(tx); baseDo("end", "", [k.id, 1]); soon(() => { k.finish?.(true); fire(tx, "complete"); }); wakeTx(); return; }
  k.going = true; let result, error = null; if (!next.dropped) try { result = next.f(); } catch (e) { error = e instanceof DOMException ? e : new DOMException(e?.message ?? text(e), "UnknownError"); }
  soon(() => {
    k.going = false; if (k.state === "over") return; k.state = "active"; const { stays, threw } = answer(next.r, error ? undefined : result, error);
    // Promises kept by what heard it still belong to its time.
    if (threw || !stays) { if (k.state !== "over") stopTx(tx, threw ? new DOMException("An event handler failed", "AbortError") : error); return; } soon(() => { if (k.state === "active") k.state = "idle"; turn(tx); });
  });
};
const wakeTx = () => { for (const o of [...live]) if (!keep(o).id) turn(o); };
const stopTx = (tx, error) => {
  const k = keep(tx); if (k.state === "over") return; k.state = "over"; k.error = error; live.delete(tx); if (k.id) baseDo("end", "", [k.id, 0]); const rest = k.work.splice(0); if (k.before) { const d = keep(k.db); d.meta = k.before; d.version = k.was; }
  soon(() => { for (const w of rest) answer(w.r, undefined, new DOMException("The transaction was aborted.", "AbortError")); k.finish?.(false); fire(tx, "abort", Event, { bubbles: true }); wakeTx(); });
};
/* A request in a transaction. */
const requestIn = (tx, source, f, r = new IDBRequest(OWN, source, tx)) => { const k = keep(tx); if (k.state !== "active" || k.ending) no("TransactionInactiveError", "The transaction is not active."); k.work.push({ f, r }); return r; };
const writes = (tx) => { if (keep(tx).state !== "active") no("TransactionInactiveError", "The transaction is not active."); if (keep(tx).mode === "readonly") no("ReadOnlyError", "The transaction is read-only."); };

const tableOf = (db, store, index) => `${encodeURIComponent(db)}/${encodeURIComponent(store)}/${index === undefined ? "" : `i${encodeURIComponent(index)}/`}`;
const putMeta = (db, tx) => baseDo("put", "", [keep(tx).id], [toUtf8(db), N.pack({ version: keep(keep(tx).db).version, stores: keep(keep(tx).db).meta.stores })]);
const getMeta = (db) => { const r = baseDo("get", "", [], [toUtf8(db)]); return r?.[0] ? N.unpack(r[1]) : null; };
/* The keys a row has in an index. */
const indexKeys = (v, ix) => { let k; try { k = byPath(v, ix.keyPath); } catch { return []; } if (k === undefined) return []; if (ix.multiEntry && Array.isArray(k)) { const seen = new Map(); for (const x of k) { const b = N.toKey(x); if (b) seen.set(latin(new Uint8Array(b)), b); } return [...seen.values()]; } const b = N.toKey(k); return b ? [b] : []; };
const listRows = (table, [from, to], back, most) => { const l = unframed(baseDo("rows", table, [back ? 1 : 0, most ?? 0], [from, to])[1]), out = []; for (let i = 0; i < l.length; i += 2) out.push([l[i], l[i + 1]]); return out; };
const getRow = (table, key) => { const r = baseDo("get", table, [], [key]); return r[0] ? r[1] : null; };
const dropFromIndexes = (id, db, name, s, key, bytes) => { const all = Object.entries(s.indexes); if (!all.length) return; const old = N.unpack(bytes); for (const [n, ix] of all) for (const k of indexKeys(old, ix)) { const at = join([new Uint8Array(k), new Uint8Array(key)]); baseDo("remove", tableOf(db, name, n), [id], [at, withLast(at)]); } };
const howMany = (n) => (n === undefined ? 0 : n >>> 0);

const IDBObjectStore = share("IDBObjectStore", class IDBObjectStore {
  constructor(k, tx, name) { if (k !== OWN) cannot(); Object.assign(keep(this), { tx, name, indexes: new Map() }); }
  #s() { const { tx, name } = keep(this), d = keep(keep(tx).db); return { tx, name, db: d.name, meta: d.meta.stores[name] ?? no("InvalidStateError", "The object store has been deleted.") }; }
  get name() { return keep(this).name; } get keyPath() { return this.#s().meta.keyPath; } get autoIncrement() { return this.#s().meta.auto; } get transaction() { return keep(this).tx; } get indexNames() { return strings(Object.keys(this.#s().meta.indexes)); }
  #put(v, key, fresh) {
    const { tx, name, db, meta } = this.#s(), at = tableOf(db, name); writes(tx); if (meta.keyPath !== null && key !== undefined) no("DataError", "The object store uses in-line keys and the key parameter was provided."); if (meta.keyPath === null && !meta.auto && key === undefined) no("DataError", "The object store uses out-of-line keys and has no key generator and the key parameter was not provided.");
    let bytes = N.pack(v), copy = null; const { keyPath } = meta; if (keyPath !== null) { copy = N.unpack(bytes); key = byPath(copy, keyPath); if (key === undefined && !(meta.auto && isObj(copy))) no("DataError", "Evaluating the object store's key path did not yield a value."); } let k = key === undefined ? null : keyOf(key);
    return requestIn(tx, this, () => {
      const id = keep(tx).id; if (!k) { key = meta.next++; if (key > 2 ** 53) no("ConstraintError", "The key generator is used up."); if (keyPath !== null) { const parts = keyPath.split("."), last = parts.pop(); let o = copy; for (const p of parts) o = o[p] ??= {}; o[last] = key; bytes = N.pack(copy); } k = keyOf(key); putMeta(db, tx); } else if (meta.auto && typeof key === "number" && key >= meta.next) { meta.next = Math.floor(key) + 1; putMeta(db, tx); }
      const all = Object.entries(meta.indexes), old = fresh || all.length ? getRow(at, k) : null; if (old && fresh) no("ConstraintError", "Key already exists in the object store."); if (old) dropFromIndexes(id, db, name, meta, k, old);
      if (all.length) { copy ??= N.unpack(bytes); const rows = []; for (const [n, ix] of all) for (const i of indexKeys(copy, ix)) { const t = tableOf(db, name, n); if (ix.unique && listRows(t, [i, withLast(i)], false, 1).length) no("ConstraintError", `Unable to add key to index '${n}': at least one key does not satisfy the uniqueness requirements.`); rows.push([t, join([new Uint8Array(i), new Uint8Array(k)])]); } for (const [t, i] of rows) baseDo("put", t, [id], [i, k]); }
      if (!baseDo("put", at, [id], [k, bytes])) no("QuotaExceededError", "There is no room for this."); return N.fromKey(k);
    });
  }
  put(v, k) { return this.#put(v, k, false); } add(v, k) { return this.#put(v, k, true); }
  delete(q) { const { tx, name, db, meta } = this.#s(); writes(tx); const r = rangeOf(q, true); return requestIn(tx, this, () => { const id = keep(tx).id, at = tableOf(db, name); if (Object.keys(meta.indexes).length) for (const [k, v] of listRows(at, r, false)) dropFromIndexes(id, db, name, meta, k, v); baseDo("remove", at, [id], r); }); }
  clear() { const { tx, name, db } = this.#s(); writes(tx); return requestIn(tx, this, () => { baseDo("drop", tableOf(db, name), [keep(tx).id]); }); }
  get(q) { const { tx, name, db } = this.#s(), r = rangeOf(q, true); return requestIn(tx, this, () => { const [row] = listRows(tableOf(db, name), r, false, 1); return row && N.unpack(row[1]); }); } getKey(q) { const { tx, name, db } = this.#s(), r = rangeOf(q, true); return requestIn(tx, this, () => { const [row] = listRows(tableOf(db, name), r, false, 1); return row && N.fromKey(row[0]); }); }
  getAll(q, n) { const { tx, name, db } = this.#s(), r = rangeOf(q); return requestIn(tx, this, () => listRows(tableOf(db, name), r, false, howMany(n)).map((x) => N.unpack(x[1]))); } getAllKeys(q, n) { const { tx, name, db } = this.#s(), r = rangeOf(q); return requestIn(tx, this, () => listRows(tableOf(db, name), r, false, howMany(n)).map((x) => N.fromKey(x[0]))); }
  count(q) { const { tx, name, db } = this.#s(), r = rangeOf(q); return requestIn(tx, this, () => +baseDo("count", tableOf(db, name), [], r)[0]); } openCursor(q, d = "next") { return cursorOn(this, null, q, d, true); } openKeyCursor(q, d = "next") { return cursorOn(this, null, q, d, false); }
  index(n) { const k = keep(this); n = text(n); if (keep(k.tx).state === "over") no("InvalidStateError", "The transaction has finished."); if (!Object.hasOwn(this.#s().meta.indexes, n)) no("NotFoundError", "The specified index was not found."); let i = k.indexes.get(n); if (!i) k.indexes.set(n, (i = new IDBIndex(OWN, this, n))); return i; }
  createIndex(n, keyPath, o) {
    const { tx, name, db, meta } = this.#s(); n = text(n); if (keep(tx).mode !== "versionchange") no("InvalidStateError", "The database is not running a version change transaction."); if (Object.hasOwn(meta.indexes, n)) no("ConstraintError", "An index with the specified name already exists."); keyPath = Array.isArray(keyPath) ? keyPath.map(text) : text(keyPath); goodPath(keyPath);
    const ix = (meta.indexes[n] = { keyPath, unique: !!o?.unique, multiEntry: !!o?.multiEntry }), t = tableOf(db, name, n);
    keep(tx).work.push({ r: new IDBRequest(OWN, this, tx), f: () => { putMeta(db, tx); for (const [k, v] of listRows(tableOf(db, name), [NONE, LAST], false)) for (const i of indexKeys(N.unpack(v), ix)) { if (ix.unique && listRows(t, [i, withLast(i)], false, 1).length) no("ConstraintError", `The index '${n}' could not be made: its keys are not unique.`); baseDo("put", t, [keep(tx).id], [join([new Uint8Array(i), new Uint8Array(k)]), k]); } } }); return this.index(n);
  }
  deleteIndex(n) { const { tx, name, db, meta } = this.#s(); n = text(n); if (keep(tx).mode !== "versionchange") no("InvalidStateError", "The database is not running a version change transaction."); if (!Object.hasOwn(meta.indexes, n)) no("NotFoundError", "The specified index was not found."); delete meta.indexes[n]; keep(this).indexes.delete(n); keep(tx).work.push({ r: new IDBRequest(OWN, this, tx), f: () => { baseDo("drop", tableOf(db, name, n), [keep(tx).id]); putMeta(db, tx); } }); }
}); tag(IDBObjectStore.prototype, "IDBObjectStore");
const IDBIndex = share("IDBIndex", class IDBIndex {
  constructor(k, store, name) { if (k !== OWN) cannot(); Object.assign(keep(this), { store, name }); }
  #s() { const { store, name } = keep(this), s = keep(store), d = keep(keep(s.tx).db); return { tx: s.tx, db: d.name, store: s.name, t: tableOf(d.name, s.name, name), meta: d.meta.stores[s.name]?.indexes[name] ?? no("InvalidStateError", "The index has been deleted.") }; }
  get name() { return keep(this).name; } get objectStore() { return keep(this).store; } get keyPath() { return this.#s().meta.keyPath; } get unique() { return this.#s().meta.unique; } get multiEntry() { return this.#s().meta.multiEntry; }
  #all(q, n, must, f) { const s = this.#s(), r = rangeOf(q, must); return requestIn(s.tx, this, () => f(listRows(s.t, r, false, n).map((x) => x[1]), tableOf(s.db, s.store))); }
  get(q) { return this.#all(q, 1, true, ([k], t) => k && N.unpack(getRow(t, k))); } getKey(q) { return this.#all(q, 1, true, ([k]) => k && N.fromKey(k)); } getAll(q, n) { return this.#all(q, howMany(n), false, (l, t) => l.map((k) => N.unpack(getRow(t, k)))); } getAllKeys(q, n) { return this.#all(q, howMany(n), false, (l) => l.map((k) => N.fromKey(k))); }
  count(q) { const s = this.#s(), r = rangeOf(q); return requestIn(s.tx, this, () => +baseDo("count", s.t, [], r)[0]); } openCursor(q, d = "next") { return cursorOn(keep(this).store, this, q, d, true); } openKeyCursor(q, d = "next") { return cursorOn(keep(this).store, this, q, d, false); }
}); tag(IDBIndex.prototype, "IDBIndex");

const IDBCursor = share("IDBCursor", class IDBCursor {
  constructor(k, o) { if (k !== OWN) cannot(); Object.assign(keep(this), o); }
  get source() { const k = keep(this); return k.index ?? k.store; } get direction() { return keep(this).way; } get key() { return keep(this).key; } get primaryKey() { return keep(this).primary; } get request() { return keep(this).r; }
  #go(f) { const k = keep(this); if (keep(k.tx).state !== "active") no("TransactionInactiveError", "The transaction is not active."); if (!k.got) no("InvalidStateError", "The cursor is being iterated or has iterated past its end."); k.got = false; keep(k.r).done = false; requestIn(k.tx, null, f, k.r); }
  continue(q) { const k = keep(this), back = k.way.startsWith("prev"); let to = null; if (q !== undefined) { to = keyOf(q); const c = compareBytes(to, k.keyBytes); if (back ? c >= 0 : c <= 0) no("DataError", "The parameter is less than or equal to this cursor's position."); } this.#go(() => moveCursor(this, 1, to)); } advance(n) { if (!(n > 0)) fail("A count argument with value 0 (zero) was supplied, must be greater than 0."); this.#go(() => moveCursor(this, n, null)); }
  continuePrimaryKey(q, p) { const k = keep(this); if (!k.index) no("InvalidAccessError", "The cursor's source is not an index."); const at = join([new Uint8Array(keyOf(q)), new Uint8Array(keyOf(p))]); this.#go(() => moveCursor(this, 1, at)); }
  update(v) { const k = keep(this); writes(k.tx); if (!k.got || !k.values) no("InvalidStateError", "The cursor has no value."); const s = k.store; if (s.keyPath !== null) { if (compareBytes(N.toKey(byPath(v, s.keyPath)) ?? NONE, k.primaryBytes)) no("DataError", "The effective object store of this cursor uses in-line keys and evaluating the key path of the value parameter results in a different value than the cursor's effective key."); return s.put(v); } return s.put(v, k.primary); }
  delete() { const k = keep(this); writes(k.tx); if (!k.got || !k.values) no("InvalidStateError", "The cursor has no value."); return k.store.delete(k.primary); }
}); const IDBCursorWithValue = share("IDBCursorWithValue", class IDBCursorWithValue extends IDBCursor { get value() { return keep(this).value; } });
const cursorOn = (store, index, q, way, values) => { if (!["next", "prev", "nextunique", "prevunique"].includes(way)) fail(`The provided value '${way}' is not a valid enum value of type IDBCursorDirection.`); const { tx, name } = keep(store), db = keep(keep(tx).db).name, r = new IDBRequest(OWN, index ?? store, tx), C = values ? IDBCursorWithValue : IDBCursor, c = new C(OWN, { store, index, tx, way, values, r, range: rangeOf(q), rows: tableOf(db, name), table: tableOf(db, name, index ? index.name : undefined), at: null, got: false }); return requestIn(tx, index ?? store, () => moveCursor(c, 1, null), r); };
const moveCursor = (c, steps, to) => {
  const k = keep(c), back = k.way.startsWith("prev"), unique = k.way.endsWith("unique"); let row = null;
  for (let i = 0; i < steps; i++) {
    let [from, end] = k.range; if (k.at) { if (back) end = unique && k.index ? k.keyBytes : k.at; else from = unique && k.index ? withLast(k.keyBytes) : withLast(k.at); } if (to) { if (back) end = compareBytes(withLast(to), end) < 0 ? withLast(to) : end; else from = compareBytes(to, from) > 0 ? to : from; }
    [row] = compareBytes(from, end) < 0 ? listRows(k.table, [from, end], back, 1) : []; if (!row) break; k.at = new Uint8Array(row[0]);
    if (k.index) { k.keyBytes = k.at.slice(0, k.at.length - row[1].byteLength); if (back && unique) { [row] = listRows(k.table, [k.keyBytes, withLast(k.keyBytes)], false, 1); k.at = new Uint8Array(row[0]); } } else k.keyBytes = k.at;
  }
  if (!row) { k.got = false; k.key = k.primary = k.value = undefined; return null; }
  k.got = true; k.primaryBytes = k.index ? row[1] : row[0]; k.key = N.fromKey(k.keyBytes.slice().buffer); k.primary = N.fromKey(k.primaryBytes); if (k.values) k.value = N.unpack(k.index ? getRow(k.rows, row[1]) : row[1]); return c;
};

const opened = new Map();                                        // name -> connections
const IDBDatabase = share("IDBDatabase", class IDBDatabase extends EventTarget {
  constructor(k, name, meta) { super(); if (k !== OWN) cannot(); Object.assign(keep(this), { name, version: meta.version, meta: { stores: meta.stores }, closed: false, upgrade: null }); if (!opened.has(name)) opened.set(name, new Set()); opened.get(name).add(this); }
  get name() { return keep(this).name; } get version() { return keep(this).version; } get objectStoreNames() { return strings(Object.keys(keep(this).meta.stores)); }
  #change() { const t = keep(this).upgrade; if (!t) no("InvalidStateError", "The database is not running a version change transaction."); if (keep(t).state === "over") no("TransactionInactiveError", "The transaction is not active."); return t; }
  createObjectStore(n, o) { const t = this.#change(), k = keep(this); n = text(n); const p = o?.keyPath ?? null, keyPath = p === null ? null : Array.isArray(p) ? p.map(text) : text(p), auto = !!o?.autoIncrement; if (keyPath !== null) goodPath(keyPath); if (Object.hasOwn(k.meta.stores, n)) no("ConstraintError", "An object store with the specified name already exists."); if (auto && (keyPath === "" || Array.isArray(keyPath))) no("InvalidAccessError", "The autoIncrement option was set but the keyPath option was empty or an array."); k.meta.stores[n] = { keyPath, auto, next: 1, indexes: {} }; keep(t).work.push({ r: new IDBRequest(OWN), f: () => putMeta(k.name, t) }); return t.objectStore(n); }
  deleteObjectStore(n) { const t = this.#change(), k = keep(this); n = text(n); if (!Object.hasOwn(k.meta.stores, n)) no("NotFoundError", "The specified object store was not found."); delete k.meta.stores[n]; keep(t).stores.delete(n); keep(t).work.push({ r: new IDBRequest(OWN), f: () => { baseDo("drop", tableOf(k.name, n), [keep(t).id]); putMeta(k.name, t); } }); }
  transaction(names, mode = "readonly", o) { const k = keep(this); if (k.upgrade && keep(k.upgrade).state !== "over") no("InvalidStateError", "A version change transaction is running."); if (k.closed) no("InvalidStateError", "The database connection is closing."); names = [...new Set((typeof names === "string" || !names?.[Symbol.iterator] ? [names] : [...names]).map(text))]; if (names.some((n) => !Object.hasOwn(k.meta.stores, n))) no("NotFoundError", "One of the specified object stores was not found."); if (!names.length) no("InvalidAccessError", "The storeNames parameter was empty."); if (mode !== "readonly" && mode !== "readwrite") fail(`The provided value '${mode}' is not a valid enum value of type IDBTransactionMode.`); return new IDBTransaction(OWN, this, names, mode, o?.durability); }
  close() { const k = keep(this); k.closed = true; opened.get(k.name)?.delete(this); }
}); on(IDBDatabase.prototype, "abort close error versionchange"); tag(IDBDatabase.prototype, "IDBDatabase");
/* Opening and deleting wait for each other, by name. */
const doors = new Map(), atDoor = (name, f) => { const go = (doors.get(name) ?? Promise.resolve()).then(f); doors.set(name, go.catch(() => { })); };
/* Asks the other connections of this window to close. */
const cleared = async (name, r, from, to) => { const all = () => [...(opened.get(name) ?? [])]; for (const d of all()) fire(d, "versionchange", IDBVersionChangeEvent, { oldVersion: from, newVersion: to }); if (all().length) { fire(r, "blocked", IDBVersionChangeEvent, { oldVersion: from, newVersion: to }); while (all().length) await new Promise((y) => setTimeout(y, 20)); } };
const IDBFactory = share("IDBFactory", class IDBFactory {
  constructor(k) { if (k !== OWN) cannot(); }
  open(name, version) {
    if (!arguments.length) fail("1 argument required, but only 0 present."); name = text(name); if (version !== undefined) { version = Math.floor(+version); if (!(version >= 1 && version <= 2 ** 53)) fail("The version provided must not be 0."); } const r = new IDBOpenDBRequest(OWN);
    atDoor(name, () => new Promise((done) => soon(async () => {
      if (!baseDo("there", "", [])) { answer(r, undefined, new DOMException("This page may keep nothing.", "SecurityError")); return done(); }
      const was = getMeta(name), old = was?.version ?? 0, to = version ?? (old || 1); if (old > to) { answer(r, undefined, new DOMException(`The requested version (${to}) is less than the existing version (${old}).`, "VersionError")); return done(); }
      if (old === to) { answer(r, new IDBDatabase(OWN, name, was)); return done(); } await cleared(name, r, old, to);
      const db = new IDBDatabase(OWN, name, { version: to, stores: was?.stores ?? {} }), k = keep(db), tx = new IDBTransaction(OWN, db, null, "versionchange"), t = keep(tx); t.before = was ? { stores: getMeta(name).stores } : { stores: {} }; t.was = old; k.upgrade = tx; t.hold = true; Object.assign(keep(r), { done: true, result: db, tx });
      t.finish = (ok) => { k.upgrade = null; keep(r).tx = null; if (ok && !k.closed) answer(r, db); else { db.close(); answer(r, undefined, new DOMException("The version change transaction was aborted.", "AbortError")); } done(); };
      t.work.push({ r: new IDBRequest(OWN), f: () => putMeta(name, tx) }); soon(() => { t.state = "active"; const n = failures; fire(r, "upgradeneeded", IDBVersionChangeEvent, { oldVersion: old, newVersion: to }); t.hold = false; if (failures !== n) return stopTx(tx, new DOMException("An event handler failed", "AbortError")); soon(() => { if (t.state === "active") t.state = "idle"; turn(tx); }); });
    }))); return r;
  }
  deleteDatabase(name) { name = text(name); const r = new IDBOpenDBRequest(OWN); atDoor(name, () => new Promise((done) => soon(async () => { const old = getMeta(name)?.version ?? 0; if (old) await cleared(name, r, old, null); baseDo("drop", encodeURIComponent(name) + "/", [0]); const k = toUtf8(name); baseDo("remove", "", [0], [k, withLast(k)]); Object.assign(keep(r), { done: true }); fire(r, "success", IDBVersionChangeEvent, { oldVersion: old, newVersion: null }); done(); }))); return r; }
  async databases() { return listRows("", [NONE, LAST], false).map(([k, v]) => ({ name: fromUtf8(new Uint8Array(k)), version: N.unpack(v).version })); } cmp(a, b) { return Math.sign(compareBytes(keyOf(a), keyOf(b))); }
}); { const indexedDB = new IDBFactory(OWN); getter(window, "indexedDB", () => indexedDB); }

// The window as scripts see it: events first. The files in this folder are
// read one after the other as the body of one function; `L` is its only
// argument: what core.js shares, with `L.N`, the parts written in Rust.
"use strict";
const { def, tag, share, make, N } = L;
const { apply, defineProperty, setPrototypeOf, getPrototypeOf, ownKeys, getOwnPropertyDescriptor } = Reflect;
let failures = 0;                                             // errors nobody caught
const isFn = (f) => typeof f === "function", isObj = (v) => (v !== null && typeof v === "object") || isFn(v);
const fail = (what) => { throw new TypeError(what); };
const text = (v) => `${v}`;
/* Asks the browser for something that is text. */
const host = (what, arg = "") => N.ask(what, null, arg) ?? "";
const getter = (o, k, get, set) => defineProperty(o, k, { get, set, enumerable: true, configurable: true });
const cannot = () => fail("Illegal constructor");
const OWN = Symbol("own");                                    // given to constructors that pages may not call
/* What the library keeps on an object, out of sight. */
const KEEP = Symbol("keep");
const keep = (o) => { let k = o[KEEP]; if (!k || k.of !== o) defineProperty(o, KEEP, { value: k = { of: o } }); return k; };
const say = (e) => { failures++; try { window.reportError(e); } catch { N.report(e); } };
const run = (f, on, ...a) => { try { return apply(f, on, a); } catch (e) { say(e); } };
const soon = (f) => { N.soon(f); };

const CODES = { IndexSizeError: 1, HierarchyRequestError: 3, WrongDocumentError: 4, InvalidCharacterError: 5, NoModificationAllowedError: 7, NotFoundError: 8, NotSupportedError: 9, InvalidStateError: 11, SyntaxError: 12, InvalidModificationError: 13, NamespaceError: 14, InvalidAccessError: 15, SecurityError: 18, NetworkError: 19, AbortError: 20, URLMismatchError: 21, QuotaExceededError: 22, TimeoutError: 23, InvalidNodeTypeError: 24, DataCloneError: 25 };
const DOMException = share("DOMException", class DOMException extends Error {
  #name; constructor(message = "", name = "Error") { super(message); this.#name = isObj(name) ? name.name || "Error" : text(name); }
  get name() { return this.#name; } get code() { return CODES[this.#name] || 0; }
});
for (const [n, value] of Object.entries(CODES)) defineProperty(DOMException, n.replace(/Error$/, "").replace(/([a-z])([A-Z])/g, "$1_$2").toUpperCase() + "_ERR", { value });
const no = (name, what) => { throw new DOMException(what, name); };

const START = N.now(), now = () => N.now() - START;
const about = (e) => { const k = e?.[KEEP]; return k && k.event ? k : fail("this is not an Event"); };
const Event = share("Event", class Event {
  constructor(type, o) {
    if (!arguments.length) fail("Failed to construct 'Event': 1 argument required, but only 0 present."); o ||= {};
    Object.assign(keep(this), { event: true, type: text(type), bubbles: !!o.bubbles, cancelable: !!o.cancelable, composed: !!o.composed, target: null, at: null, phase: 0, path: [], time: now(), trusted: false, no: false, stop: false, end: false });
  }
  get type() { return about(this).type; } get bubbles() { return about(this).bubbles; } get cancelable() { return about(this).cancelable; } get composed() { return about(this).composed; }
  get target() { return about(this).target; } get srcElement() { return about(this).target; } get currentTarget() { return about(this).at; } get eventPhase() { return about(this).phase; }
  get timeStamp() { return about(this).time; } get isTrusted() { return about(this).trusted; } get defaultPrevented() { return about(this).no; }
  get cancelBubble() { return about(this).stop; } set cancelBubble(v) { if (v) about(this).stop = true; } get returnValue() { return !about(this).no; } set returnValue(v) { if (!v) this.preventDefault(); }
  preventDefault() { const k = about(this); if (k.cancelable && !k.passive) k.no = true; }
  stopPropagation() { about(this).stop = true; } stopImmediatePropagation() { const k = about(this); k.stop = k.end = true; }
  composedPath() { const k = about(this); return k.at ? [...k.path] : []; }
  initEvent(type, bubbles, cancelable) { Object.assign(about(this), { type: text(type), bubbles: !!bubbles, cancelable: !!cancelable }); }
});
for (const o of [Event, Event.prototype]) def(o, { NONE: 0, CAPTURING_PHASE: 1, AT_TARGET: 2, BUBBLING_PHASE: 3 });
tag(Event.prototype, "Event");

/* Kinds of event that only carry more. */
const EV = { Event };
const event = (name, parent, fields = {}, more) => {
  const P = EV[parent], C = { [name]: class extends P { constructor(type, o) { super(type, o); if (o) { const k = about(this); for (const f in fields) if (o[f] !== undefined) k["$" + f] = o[f]; } } } }[name];
  for (const f in fields) getter(C.prototype, f, function () { const v = this[KEEP]?.["$" + f]; return v === undefined ? fields[f] : v; });
  if (more) def(C.prototype, more); tag(C.prototype, name); EV[name] = share(name, C);
};
const mods = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
const modKey = { getModifierState(k) { return !!this[{ Control: "ctrlKey", Shift: "shiftKey", Alt: "altKey", Meta: "metaKey" }[k]]; } };
event("CustomEvent", "Event", { detail: null }, { initCustomEvent(t, b, c, d) { this.initEvent(t, b, c); about(this).$detail = d; } });
event("UIEvent", "Event", { view: null, detail: 0, sourceCapabilities: null }, { get which() { return this.keyCode || 0; } });
event("MouseEvent", "UIEvent", { ...mods, screenX: 0, screenY: 0, clientX: 0, clientY: 0, button: 0, buttons: 0, relatedTarget: null, movementX: 0, movementY: 0 }, {
  ...modKey, initMouseEvent(t, b, c) { this.initEvent(t, b, c); }, get which() { return this.button + 1; }, get x() { return this.clientX; }, get y() { return this.clientY; }, get layerX() { return this.clientX; }, get layerY() { return this.clientY; },
  get pageX() { return this.clientX + window.scrollX; }, get pageY() { return this.clientY + window.scrollY; }, get offsetX() { return this.clientX - (this.target?.getBoundingClientRect?.().x || 0); }, get offsetY() { return this.clientY - (this.target?.getBoundingClientRect?.().y || 0); },
});
event("PointerEvent", "MouseEvent", { pointerId: 0, width: 1, height: 1, pressure: 0, tangentialPressure: 0, tiltX: 0, tiltY: 0, twist: 0, pointerType: "", isPrimary: false }, { getCoalescedEvents() { return [this]; }, getPredictedEvents() { return []; } });
event("WheelEvent", "MouseEvent", { deltaX: 0, deltaY: 0, deltaZ: 0, deltaMode: 0 }); event("DragEvent", "MouseEvent", { dataTransfer: null });
event("KeyboardEvent", "UIEvent", { ...mods, key: "", code: "", location: 0, repeat: false, isComposing: false, keyCode: 0, charCode: 0 }, modKey);
event("InputEvent", "UIEvent", { data: null, isComposing: false, inputType: "", dataTransfer: null }); event("CompositionEvent", "UIEvent", { data: "" });
event("FocusEvent", "UIEvent", { relatedTarget: null }); event("TouchEvent", "UIEvent", { ...mods, touches: [], targetTouches: [], changedTouches: [] });
event("MessageEvent", "Event", { data: null, origin: "", lastEventId: "", source: null, ports: [] }); event("ErrorEvent", "Event", { message: "", filename: "", lineno: 0, colno: 0, error: null });
event("PromiseRejectionEvent", "Event", { promise: null, reason: undefined }); event("ProgressEvent", "Event", { lengthComputable: false, loaded: 0, total: 0 });
event("PopStateEvent", "Event", { state: null, hasUAVisualTransition: false }); event("HashChangeEvent", "Event", { oldURL: "", newURL: "" }); event("PageTransitionEvent", "Event", { persisted: false });
event("StorageEvent", "Event", { key: null, oldValue: null, newValue: null, url: "", storageArea: null }); event("AnimationEvent", "Event", { animationName: "", elapsedTime: 0, pseudoElement: "" }); event("TransitionEvent", "Event", { propertyName: "", elapsedTime: 0, pseudoElement: "" });
event("SubmitEvent", "Event", { submitter: null }); event("CloseEvent", "Event", { wasClean: false, code: 0, reason: "" }); event("MediaQueryListEvent", "Event", { media: "", matches: false }); event("ClipboardEvent", "Event", { clipboardData: null });
event("ToggleEvent", "Event", { oldState: "", newState: "" }); event("FormDataEvent", "Event", { formData: null }); event("BeforeUnloadEvent", "Event"); event("SecurityPolicyViolationEvent", "Event");

/* ---------- who hears ---------- */
const EventTarget = share("EventTarget", class EventTarget {
  addEventListener(type, f, o) {
    if (f === null || f === undefined) return;
    const t = this ?? window, all = (keep(t).heard ||= new Map()), capture = typeof o === "boolean" ? o : !!o?.capture, signal = isObj(o) ? o.signal : null; type = text(type);
    if (signal?.aborted) return; const list = all.get(type) || []; if (list.some((x) => x.f === f && x.capture === capture)) return;
    // The list is new each time, so a walk over the old one is not disturbed.
    all.set(type, [...list, { f, capture, once: !!o?.once, passive: !!o?.passive, gone: false }]);
    if (signal) signal.addEventListener("abort", () => t.removeEventListener(type, f, capture), { once: true });
  }
  removeEventListener(type, f, o) {
    const all = (this ?? window)[KEEP]?.heard, list = all?.get((type = text(type))), capture = typeof o === "boolean" ? o : !!o?.capture; if (!list) return;
    for (const x of list) if (x.f === f && x.capture === capture) x.gone = true; all.set(type, list.filter((x) => !x.gone));
  }
  dispatchEvent(e) { if (about(e).phase) no("InvalidStateError", "The event is already being dispatched."); about(e).trusted = false; return send(this ?? window, e); }
});
tag(EventTarget.prototype, "EventTarget");
/* `onclick` and the like: a function set on it, or its attribute's text. */
const handlerOf = (t, type) => {
  const k = t[KEEP], set = k?.handlers?.[type]; if (set !== undefined) return set;
  if (!N.isNode(t) || t.nodeType !== 1) return null; const code = t.getAttribute("on" + type); if (code === null) return null;
  const known = (keep(t).coded ||= {}); if (known[type]?.code !== code) { let f = null; try { f = N.compile("event", code); } catch (e) { say(e); } known[type] = { code, f }; } return known[type].f;
};
const setHandler = (t, type, f) => { (keep(t).handlers ||= {})[type] = isObj(f) ? f : null; };
/* A target's `on...` properties. */
const on = (p, names) => { for (const n of names.split(" ")) getter(p, "on" + n, function () { return handlerOf(this ?? window, n) ?? null; }, function (f) { setHandler(this ?? window, n, f); }); };
const hear = (t, e, k, phase) => {
  k.at = t; k.phase = phase; const type = k.type;
  if (phase !== 1) {
    const h = handlerOf(t, type), whole = type === "error" && t === window;
    if (isFn(h)) { try { const r = whole ? apply(h, t, [e.message, e.filename, e.lineno, e.colno, e.error]) : apply(h, t, [e]); if (whole ? r === true : r === false) k.no = k.cancelable || k.no; } catch (x) { say(x); } }
    else if (h && isFn(h.handleEvent)) run(h.handleEvent, h, e);
    if (k.end) return;
  }
  const list = t[KEEP]?.heard?.get(type); if (!list) return;
  for (const x of list) {
    if (x.gone || (phase === 1 && !x.capture) || (phase === 3 && x.capture)) continue; if (x.once) t.removeEventListener(type, x.f, x.capture);
    k.passive = x.passive; const was = window.event; window.event = e;
    try { if (isFn(x.f)) apply(x.f, t, [e]); else x.f.handleEvent(e); } catch (err) { say(err); }
    window.event = was; k.passive = false; if (k.end) return;
  }
};
const send = (t, e) => {
  const k = about(e), path = [t]; k.target = t; let hosts = null;
  if (N.isNode(t)) for (let n = t; ;) {
    let up = n.parentNode; if (!up) { up = n[KEEP]?.host; if (up && !k.composed) up = null; if (up) (hosts ||= new Map()).set(path.length, up); }
    if (!up) { if (n === document && k.type !== "load") path.push(window); break; } path.push((n = up));
  }
  k.path = path; const last = path.length - 1;
  // Outside a shadow tree an event seems to come from the tree's host.
  const aim = (i) => { if (hosts) { k.target = t; for (const [at, h] of hosts) if (at <= i) k.target = h; } };
  for (let i = last; i > 0 && !k.stop; i--) { aim(i); hear(path[i], e, k, 1); }
  if (!k.stop) { aim(0); hear(t, e, k, 2); } if (k.bubbles) for (let i = 1; i <= last && !k.stop; i++) { aim(i); hear(path[i], e, k, 3); }
  aim(last); k.at = null; k.phase = 0; k.stop = k.end = false; return !k.no;
};
const fire = (t, type, C = Event, o) => { const e = new C(type, o); about(e).trusted = true; return send(t, e); };
const COMMON = "abort animationcancel animationend animationiteration animationstart auxclick beforeinput beforetoggle blur cancel canplay canplaythrough change click close contextmenu copy cuechange cut dblclick drag dragend dragenter dragleave dragover dragstart drop durationchange emptied ended error focus formdata gotpointercapture input invalid keydown keypress keyup load loadeddata loadedmetadata loadstart lostpointercapture mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup mousewheel paste pause play playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress ratechange reset resize scroll scrollend securitypolicyviolation seeked seeking select selectionchange selectstart slotchange stalled submit suspend timeupdate toggle touchcancel touchend touchmove touchstart transitioncancel transitionend transitionrun transitionstart volumechange waiting wheel";

/* ---------- calling things off ---------- */
const AbortSignal = share("AbortSignal", class AbortSignal extends EventTarget {
  constructor(k) { super(); if (k !== OWN) cannot(); keep(this).aborted = false; }
  get aborted() { return keep(this).aborted; } get reason() { return keep(this).reason; } throwIfAborted() { if (this.aborted) throw this.reason; }
  static abort(why) { const s = new AbortSignal(OWN); abort(s, why); return s; }
  static timeout(ms) { const s = new AbortSignal(OWN); setTimeout(() => abort(s, new DOMException("signal timed out", "TimeoutError")), ms); return s; }
  static any(list) { const s = new AbortSignal(OWN); for (const x of list) { if (x.aborted) { abort(s, x.reason); break; } x.addEventListener("abort", () => abort(s, x.reason)); } return s; }
});
const abort = (s, why) => { const k = keep(s); if (k.aborted) return; k.aborted = true; k.reason = why === undefined ? new DOMException("signal is aborted without reason", "AbortError") : why; fire(s, "abort"); };
on(AbortSignal.prototype, "abort");
share("AbortController", class AbortController { constructor() { keep(this).signal = new AbortSignal(OWN); } get signal() { return keep(this).signal; } abort(why) { abort(this.signal, why); } });

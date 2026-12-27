/* The element that hears of the pointer wherever it is, while it is down. */
const holds = { node: null }, HELD = { bubbles: true, pointerId: 1, pointerType: "mouse", isPrimary: true }, letGo = () => { const n = holds.node; holds.node = null; if (n) fire(n, "lostpointercapture", PointerEvent, HELD); };

/* ---------- the classes of nodes ---------- */
const Node = share("Node", class Node extends EventTarget { constructor() { super(); cannot(); } });
{
  const kinds = { ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16, DOCUMENT_POSITION_IMPLEMENTATION_SPECIFIC: 32 };
  for (const o of [Node, Node.prototype]) def(o, kinds);
}
/* A class of nodes; `made` is what `new` gives, for the few that allow it.
   What it is called on tells which class was asked for. */
const nodeClass = (name, P, made) => { const C = { [name]: class extends P { constructor(...a) { if (!made) cannot(); return made(new.target, ...a); } } }[name]; tag(C.prototype, name); return share(name, C); };
const as = (C, n) => { if (getPrototypeOf(n) !== C.prototype) { setPrototypeOf(n, C.prototype); keep(n); } return n; };
/* `extends Node` calls `super()`: give it something to be. */
const Element = nodeClass("Element", Node), CharacterData = nodeClass("CharacterData", Node);
const Text = nodeClass("Text", CharacterData), Comment = nodeClass("Comment", CharacterData), ProcessingInstruction = nodeClass("ProcessingInstruction", CharacterData);
const CDATASection = nodeClass("CDATASection", Text);
const Document = nodeClass("Document", Node), HTMLDocument = nodeClass("HTMLDocument", Document), DocumentType = nodeClass("DocumentType", Node);
const DocumentFragment = nodeClass("DocumentFragment", Node), ShadowRoot = nodeClass("ShadowRoot", DocumentFragment);
const HTMLElement = nodeClass("HTMLElement", Element), SVGElement = nodeClass("SVGElement", Element), MathMLElement = nodeClass("MathMLElement", Element);
/* The language makes `this` in a derived class with `super()`, which for a
   node cannot be an empty object: the constructors are plain functions that
   give the node. They keep the classes' names and prototypes. */
const constructs = (C, f) => { const name = C.name, F = { [name]: function (...a) { if (!new.target) fail(`Class constructor ${name} cannot be invoked without 'new'`); return f(new.target, ...a); } }[name]; setPrototypeOf(F, getPrototypeOf(C)); defineProperty(F, "prototype", { value: C.prototype, writable: false }); defineProperty(C.prototype, "constructor", { value: F, writable: true, configurable: true }); make(name, F); return F; };
const upgrading = [], names = new Map(), classes = new Map();                      // of custom elements: name -> definition, class -> definition
const HTMLElementF = constructs(HTMLElement, (C) => {
  const d = classes.get(C); if (!d) cannot(); const top = upgrading.length - 1, now_ = upgrading[top];
  if (now_ && now_.d === d) { upgrading[top] = null; return as(C, now_.el); }
  const el = as(C, N.ask("make", null, "html " + (d.extend || d.name))); keep(el).custom = "yes"; if (d.extend) el.setAttribute("is", d.name); return el;
});
constructs(Text, (C, s = "") => as(C, document.createTextNode(s))); constructs(Comment, (C, s = "") => as(C, document.createComment(s))); constructs(DocumentFragment, (C) => as(C, document.createDocumentFragment()));
constructs(Document, (C) => implementation.createHTMLDocument());

const TAGS = { a: "Anchor", area: "Area", audio: "Audio", base: "Base", blockquote: "Quote", body: "Body", br: "BR", button: "Button", canvas: "Canvas", caption: "TableCaption", col: "TableCol", colgroup: "TableCol", data: "Data", datalist: "DataList", del: "Mod", details: "Details", dialog: "Dialog", div: "Div", dl: "DList", embed: "Embed", fieldset: "FieldSet", font: "Font", form: "Form", frame: "Frame", h1: "Heading", h2: "Heading", h3: "Heading", h4: "Heading", h5: "Heading", h6: "Heading", head: "Head", hr: "HR", html: "Html", iframe: "IFrame", img: "Image", input: "Input", ins: "Mod", label: "Label", legend: "Legend", li: "LI", link: "Link", map: "Map", menu: "Menu", meta: "Meta", meter: "Meter", object: "Object", ol: "OList", optgroup: "OptGroup", option: "Option", output: "Output", p: "Paragraph", param: "Param", picture: "Picture", pre: "Pre", progress: "Progress", q: "Quote", script: "Script", select: "Select", slot: "Slot", source: "Source", span: "Span", style: "Style", table: "Table", tbody: "TableSection", td: "TableCell", template: "Template", textarea: "TextArea", tfoot: "TableSection", th: "TableCell", thead: "TableSection", time: "Time", title: "Title", tr: "TableRow", track: "Track", ul: "UList", video: "Video" };
const HTML = { Media: nodeClass("HTMLMediaElement", HTMLElementF), Unknown: nodeClass("HTMLUnknownElement", HTMLElementF) };
for (const [t, n] of Object.entries(TAGS)) {
  if (!HTML[n]) { const C = nodeClass(`HTML${n}Element`, n === "Audio" || n === "Video" ? HTML.Media : HTMLElementF); HTML[n] = C; constructs(C, (T) => Reflect.construct(HTMLElementF, [], T)); }
  N.nodeProto(t, HTML[n].prototype);
}
const SVG = { Graphics: nodeClass("SVGGraphicsElement", SVGElement) }; SVG.Geometry = nodeClass("SVGGeometryElement", SVG.Graphics); SVG.SVG = nodeClass("SVGSVGElement", SVG.Graphics);
for (const [t, P] of [["path", "Geometry"], ["circle", "Geometry"], ["rect", "Geometry"], ["line", "Geometry"], ["ellipse", "Geometry"], ["polygon", "Geometry"], ["polyline", "Geometry"], ["g", "Graphics"], ["a", "Graphics"], ["foreignObject", "Graphics"], ["use", "Graphics"], ["text", "Graphics"], ["image", "Graphics"]]) N.nodeProto("svg:" + t, nodeClass(`SVG${t[0].toUpperCase()}${t.slice(1)}Element`, SVG[P]).prototype);
for (const [k, C] of [["#text", Text], ["#comment", Comment], ["#document", HTMLDocument], ["#document-fragment", DocumentFragment], ["#doctype", DocumentType], ["#pi", ProcessingInstruction], ["#svg", SVGElement], ["#math", MathMLElement], ["#html", HTMLElement], ["#unknown", HTML.Unknown], ["svg:svg", SVG.SVG]]) N.nodeProto(k, C.prototype);
for (const t of "abbr address article aside b bdi bdo center cite code dd dfn dt em figcaption figure footer header hgroup i kbd main mark nav noscript rp rt ruby s samp search section small strong sub summary sup u var wbr".split(" ")) N.nodeProto(t, HTMLElement.prototype);

/* What the engine works out itself. First the properties of nodes. */
{
  const only = { value: "Button Param", type: "Anchor", rel: "Anchor Link Form", target: "Anchor Base Form Area", alt: "Image Area Input", name: "Anchor Button Form IFrame Image Input Meta Object Output Select TextArea FieldSet Map Param Slot", placeholder: "Input TextArea", htmlFor: "Label Output", disabled: "Button Input Select TextArea FieldSet Option OptGroup Link Style", open: "Details Dialog", href: "", src: "", checked: "", scrollTop: "", scrollLeft: "" };
  const html = new Set("lang dir hidden title innerText offsetWidth offsetHeight offsetTop offsetLeft".split(" ")), P = { any: Node.prototype, element: Element.prototype, document: Document.prototype, text: CharacterData.prototype };
  const parents = new Set("firstElementChild lastElementChild childElementCount".split(" "));
  for (const [name, at, get, set] of N.rows()) {
    if (name in only) { for (const c of only[name].split(" ")) if (c) getter(HTML[c].prototype, name, get, set); if (name === "scrollTop") getter(Element.prototype, name, get, set); continue; }
    if (name === "childNodes" || name === "children" || name === "body") continue;
    if (parents.has(name)) { for (const C of [Element, Document, DocumentFragment]) getter(C.prototype, name, get, set); continue; }
    if (name.endsWith("ElementSibling")) { for (const C of [Element, CharacterData]) getter(C.prototype, name, get, set); continue; }
    if (name === "title") { getter(HTMLElement.prototype, name, get, set); getter(Document.prototype, name, get, set); continue; }
    if (name === "style" || name === "dataset") { getter(HTMLElement.prototype, name, get, set); getter(SVGElement.prototype, name, get, set); continue; }
    if (name === "nodeValue") getter(Node.prototype, name, () => null, () => {});
    getter(html.has(name) ? HTMLElement.prototype : P[at], name, get, set);
  }
  // Then their methods.
  const old = getPrototypeOf(document), take = (o, C, list) => { for (const n of list.split(" ")) { const f = o[n]; for (const c of C) def(c.prototype, { [n]: f }); } };
  take(old, [Node], "contains hasChildNodes appendChild insertBefore removeChild replaceChild cloneNode");
  take(old, [Element, Document, DocumentFragment], "querySelector querySelectorAll append prepend replaceChildren"); take(old, [Element, CharacterData, DocumentType], "remove before after replaceWith");
  take(old, [Element], "getBoundingClientRect getAttribute setAttribute removeAttribute hasAttribute toggleAttribute matches closest insertAdjacentHTML insertAdjacentElement");
  take(document, [Document], "getElementById createElement createTextNode createComment createDocumentFragment"); for (const k of ownKeys(document)) delete document[k];
  setPrototypeOf(document, HTMLDocument.prototype);
}
def(Node.prototype, {
  getRootNode(o) { let n = this; for (; ;) { const up = n.parentNode ?? (o?.composed ? n[KEEP]?.host : null); if (!up) return n; n = up; } }, isSameNode(n) { return n === this; },
  normalize() { for (let n = this.firstChild; n;) { const next = n.nextSibling; if (n.nodeType === 3) { if (!n.data) n.remove(); else if (next?.nodeType === 3) { n.data += next.data; next.remove(); continue; } } else n.normalize(); n = next; } },
  isEqualNode(n) { return !!n && (n === this || (n.nodeType === this.nodeType && n.nodeName === this.nodeName && (this.nodeType === 1 ? this.outerHTML === n.outerHTML : this.textContent === n.textContent))); },
  compareDocumentPosition(o) {
    if (o === this) return 0; const up = (n) => { const l = []; for (; n; n = n.parentNode) l.unshift(n); return l; }, a = up(this), b = up(o); if (a[0] !== b[0]) return 37;
    let i = 0; while (i < a.length && a[i] === b[i]) i++; if (i === a.length) return 20; if (i === b.length) return 10; for (let n = a[i]; n; n = n.nextSibling) if (n === b[i]) return 4; return 2;
  },
  lookupNamespaceURI() { return this.namespaceURI ?? null; }, lookupPrefix() { return null; }, isDefaultNamespace(u) { return u === NS.html; }, get baseURI() { return document.baseURI; },
});
def(CharacterData.prototype, { get length() { return this.data.length; }, appendData(s) { this.data += s; }, insertData(i, s) { this.data = this.data.slice(0, i) + s + this.data.slice(i); }, deleteData(i, n) { this.data = this.data.slice(0, i) + this.data.slice(i + n); }, replaceData(i, n, s) { this.data = this.data.slice(0, i) + s + this.data.slice(i + n); }, substringData(i, n) { return this.data.slice(i, i + n); } });
def(Text.prototype, { splitText(i) { const t = document.createTextNode(this.data.slice(i)); this.data = this.data.slice(0, i); if (this.parentNode) this.after(t); return t; }, get wholeText() { return this.data; }, get assignedSlot() { return null; } });
def(DocumentType.prototype, { get name() { return "html"; }, get publicId() { return ""; }, get systemId() { return ""; } });
def(DocumentFragment.prototype, { getElementById(id) { return this.querySelector("#" + CSS.escape(id)); } });

/* ---------- lists of nodes ---------- */
const A = Array.prototype;
const listClass = (name, more) => { const C = share(name, { [name]: class { constructor() { cannot(); } } }[name]); def(C.prototype, { item(i) { return this[i >>> 0] ?? null; }, [Symbol.iterator]: A.values, ...more }); tag(C.prototype, name); return C; };
const NodeList = listClass("NodeList", { forEach: A.forEach, keys: A.keys, values: A.values, entries: A.entries });
const HTMLCollection = listClass("HTMLCollection", { namedItem(n) { for (const e of this) if (e.id === n || e.getAttribute("name") === n) return e; return null; } });
N.listProtos(NodeList.prototype, HTMLCollection.prototype);
const all = (n, selectors) => N.live(n, 1, selectors), plain = /^[\w-]+$/;
const lookups = {
  getElementsByTagName(t) { t = text(t); return all(this, t === "*" || plain.test(t) ? t : ":not(*)"); }, getElementsByTagNameNS(u, t) { return this.getElementsByTagName(t); },
  getElementsByClassName(c) { return all(this, text(c).trim().split(/\s+/).filter(Boolean).map((x) => "." + CSS.escape(x)).join("") || ":not(*)"); },
};
def(Element.prototype, lookups); def(Document.prototype, { ...lookups, getElementsByName(n) { return N.live(this, 0, `[name="${CSS.escape(n)}"]`); } });
getter(Node.prototype, "childNodes", function () { return (keep(this).childNodes ||= N.live(this, 2)); }); for (const C of [Element, Document, DocumentFragment]) getter(C.prototype, "children", function () { return (keep(this).children ||= N.live(this, 3)); });
/* A collection that also has its elements by name, like `form.elements`. */
const byName = (l) => new Proxy(l, { get(t, k) { const v = t[k]; return isFn(v) ? v.bind(t) : v !== undefined || typeof k === "symbol" ? v : t.namedItem(k) ?? undefined; } });

/* ---------- elements ---------- */
const NS = { html: "http://www.w3.org/1999/xhtml", svg: "http://www.w3.org/2000/svg", math: "http://www.w3.org/1998/Math/MathML" };
const Attr = nodeClass("Attr", Node), NamedNodeMap = listClass("NamedNodeMap", {});
const attrOf = (el, name) => {
  const a = Object.create(Attr.prototype); let loose = ""; const get = () => (el ? el.getAttribute(name) ?? "" : loose), set = (v) => { if (el) el.setAttribute(name, v); else loose = text(v); };
  for (const [k, v] of Object.entries({ name, localName: name.replace(/^.*:/, ""), nodeName: name, prefix: name.includes(":") ? name.split(":")[0] : null, namespaceURI: null, ownerElement: el, specified: true, nodeType: 2, ownerDocument: document })) defineProperty(a, k, { value: v, enumerable: true });
  for (const k of ["value", "nodeValue", "textContent"]) getter(a, k, get, set); return a;
};
const attributesOf = (el) => new Proxy(Object.create(NamedNodeMap.prototype), {
  get(t, k) { if (typeof k === "string") { if (k === "length") return el.getAttributeNames().length; if (/^\d+$/.test(k)) { const n = el.getAttributeNames()[k]; return n === undefined ? undefined : attrOf(el, n); } } const f = attributeMap[k]; if (f) return (...a) => f(el, ...a); if (typeof k === "string" && !(k in t) && el.hasAttribute(k)) return attrOf(el, k); return t[k]; },
  has(t, k) { return k in t || (typeof k === "string" && (/^\d+$/.test(k) ? +k < el.getAttributeNames().length : el.hasAttribute(k))); }, ownKeys() { return el.getAttributeNames().map((_, i) => `${i}`); },
  getOwnPropertyDescriptor(t, k) { const n = typeof k === "string" && /^\d+$/.test(k) ? el.getAttributeNames()[k] : undefined; return n === undefined ? undefined : { value: attrOf(el, n), enumerable: true, configurable: true }; },
});
const attributeMap = { __proto__: null, item: (el, i) => { const n = el.getAttributeNames()[i]; return n === undefined ? null : attrOf(el, n); }, getNamedItem: (el, n) => el.getAttributeNode(n), setNamedItem: (el, a) => el.setAttributeNode(a), removeNamedItem: (el, n) => { const a = el.getAttributeNode(n); el.removeAttribute(n); return a; } };
const DOMRectReadOnly = share("DOMRectReadOnly", class DOMRectReadOnly {
  constructor(x = 0, y = 0, width = 0, height = 0) { this.x = x; this.y = y; this.width = width; this.height = height; }
  get top() { return Math.min(this.y, this.y + this.height); } get left() { return Math.min(this.x, this.x + this.width); } get right() { return Math.max(this.x, this.x + this.width); } get bottom() { return Math.max(this.y, this.y + this.height); }
  toJSON() { const { x, y, width, height, top, left, right, bottom } = this; return { x, y, width, height, top, left, right, bottom }; } static fromRect(r = {}) { return new this(r.x, r.y, r.width, r.height); }
}), DOMRect = share("DOMRect", class DOMRect extends DOMRectReadOnly { });
const scrolled = () => +host("scrolled");
{ const f = Element.prototype.getBoundingClientRect; def(Element.prototype, { getBoundingClientRect() { const r = apply(f, this, []); return new DOMRect(r.x, r.y - scrolled(), r.width, r.height); } }); }
const box = (el) => el.getBoundingClientRect(), styleOf = (el) => getComputedStyle(el);
const tokens = (el, attr) => {
  const list = () => [...new Set((el.getAttribute(attr) || "").split(/\s+/).filter(Boolean))], set = (l) => el.setAttribute(attr, l.join(" "));
  return def(Object.create(DOMTokenList.prototype), { add(...a) { set([...new Set([...list(), ...a])]); }, remove(...a) { set(list().filter((x) => !a.includes(x))); }, contains: (x) => list().includes(x), toggle(x, f) { const has = list().includes(x), want = f === undefined ? !has : !!f; if (want !== has) want ? this.add(x) : this.remove(x); return want; }, replace(a, b) { const l = list(), i = l.indexOf(a); if (i < 0) return false; l[i] = b; set(l); return true; }, item: (i) => list()[i] ?? null, supports: () => true, toString: () => el.getAttribute(attr) ?? "", get length() { return list().length; }, get value() { return el.getAttribute(attr) ?? ""; }, set value(v) { el.setAttribute(attr, v); } });
};
const DOMTokenList = share("DOMTokenList", class DOMTokenList { constructor() { cannot(); } });
def(DOMTokenList.prototype, { [Symbol.iterator]() { return this.value.split(/\s+/).filter(Boolean)[Symbol.iterator](); }, forEach(f, t) { [...this].forEach((v, i) => apply(f, t, [v, i, this])); }, keys() { return [...this].keys(); }, values() { return [...this].values(); }, entries() { return [...this].entries(); }, supports() { return true; } }); tag(DOMTokenList.prototype, "DOMTokenList");
setPrototypeOf(getPrototypeOf(document.documentElement.classList), DOMTokenList.prototype);
const CSSStyleDeclaration = share("CSSStyleDeclaration", class CSSStyleDeclaration { constructor() { cannot(); } }), styleNames = (s) => (s.cssText.match(/(?:^|;)\s*([\w-]+)\s*:/g) || []).map((x) => x.replace(/[;:\s]/g, ""));
{ const p = getPrototypeOf(document.documentElement.style); setPrototypeOf(p, CSSStyleDeclaration.prototype); tag(p, "CSSStyleDeclaration"); def(p, { getPropertyPriority(k) { return new RegExp(`(?:^|;)\\s*${CSS.escape(k)}\\s*:[^;]*!important`, "i").test(this.cssText) ? "important" : ""; }, item(i) { return styleNames(this)[i] ?? ""; }, get length() { return styleNames(this).length; }, get parentRule() { return null; }, [Symbol.iterator]() { return styleNames(this)[Symbol.iterator](); } }); }

def(Element.prototype, {
  get attributes() { return (keep(this).attributes ||= attributesOf(this)); }, getAttributeNames() { const s = N.ask("attrnames", this); return s ? s.split("\n") : []; }, hasAttributes() { return this.getAttributeNames().length > 0; },
  getAttributeNS(u, n) { return this.getAttribute(n); }, setAttributeNS(u, n, v) { this.setAttribute(n, v); }, removeAttributeNS(u, n) { this.removeAttribute(n); }, hasAttributeNS(u, n) { return this.hasAttribute(n); },
  getAttributeNode(n) { return this.hasAttribute(n) ? attrOf(this, text(n)) : null; }, setAttributeNode(a) { this.setAttribute(a.name, a.value); return null; }, removeAttributeNode(a) { this.removeAttribute(a.name); return a; },
  get namespaceURI() { return NS[N.ask("space", this)] ?? NS.html; }, get prefix() { return null; }, webkitMatchesSelector(s) { return this.matches(s); }, insertAdjacentText(w, s) { this.insertAdjacentElement(w, document.createTextNode(s)); },
  getClientRects() { const r = box(this); return r.width || r.height ? [r] : []; }, scrollIntoView() { if (this.isConnected) host("scroll", box(this).top + scrolled()); }, scrollIntoViewIfNeeded() { }, scrollTo(x, y) { if (isObj(x)) y = x.top; if (y !== undefined) this.scrollTop = y; }, scroll(x, y) { this.scrollTo(x, y); }, scrollBy() { },
  get shadowRoot() { const s = this[KEEP]?.shadow; return s && s.mode === "open" ? s : null; },
  attachShadow(o) { const k = keep(this); if (k.shadow) no("NotSupportedError", "Shadow root cannot be created on a host which already hosts a shadow tree."); const s = (k.shadow = as(ShadowRoot, N.ask("shadow", this))); keep(s).host = this; keep(s).mode = o?.mode ?? "open"; roots.add(s); return s; },
  animate(frames, o) { const a = new Animation(); const ms = typeof o === "number" ? o : +o?.duration || 0; a.effect = { target: this, getTiming: () => ({ duration: ms }), getComputedTiming: () => ({ duration: ms }), getKeyframes: () => [] }; setTimeout(() => a.finish(), Math.min(ms, 10000)); return a; }, getAnimations() { return []; },
  checkVisibility() { return this.isConnected && styleOf(this).display !== "none"; }, requestFullscreen() { return Promise.reject(new TypeError("Fullscreen is not available")); }, setPointerCapture(id) { if (id !== 1) no("NotFoundError", "No active pointer with the given id is found."); if (holds.node !== this) { letGo(); holds.node = this; fire(this, "gotpointercapture", PointerEvent, HELD); } }, releasePointerCapture() { if (holds.node === this) letGo(); }, hasPointerCapture() { return holds.node === this; },
  setHTMLUnsafe(h) { this.innerHTML = h; }, getHTML() { return this.innerHTML; }, get part() { return tokens(this, "part"); }, get clientTop() { return parseInt(styleOf(this).borderTopWidth) || 0; }, get clientLeft() { return parseInt(styleOf(this).borderLeftWidth) || 0; }, get assignedSlot() { return null; },
}); tag(Element.prototype, "Element");
for (const n of "role ariaLabel ariaHidden ariaExpanded ariaChecked ariaSelected ariaDisabled ariaCurrent ariaHasPopup ariaPressed ariaLive ariaModal ariaValueNow ariaValueMin ariaValueMax ariaValueText ariaDescription ariaAtomic ariaBusy ariaLevel ariaOrientation ariaPlaceholder ariaReadOnly ariaRequired ariaRoleDescription ariaSort".split(" ")) { const a = n === "role" ? n : "aria-" + n.slice(4).toLowerCase(); getter(Element.prototype, n, function () { return this.getAttribute(a); }, function (v) { v === null || v === undefined ? this.removeAttribute(a) : this.setAttribute(a, v); }); }
const roots = new Set();
def(ShadowRoot.prototype, { get host() { return keep(this).host; }, get mode() { return keep(this).mode; }, get innerHTML() { return N.ask("html", this); }, set innerHTML(h) { this.replaceChildren(N.ask("read", keep(this).host, h)); }, get activeElement() { return null; }, get styleSheets() { return []; }, elementFromPoint(x, y) { return document.elementFromPoint(x, y); }, elementsFromPoint(x, y) { return document.elementsFromPoint(x, y); }, getSelection() { return selection; }, get delegatesFocus() { return false; }, get slotAssignment() { return "named"; }, getAnimations() { return []; } });
getter(ShadowRoot.prototype, "adoptedStyleSheets", function () { return keep(this).adopted ?? []; }, function (l) { adopt(this, l); });
share("Animation", class Animation extends EventTarget { constructor() { super(); this.playState = "running"; this.currentTime = 0; this.playbackRate = 1; const k = keep(this); this.finished = new Promise((y, n) => { k.y = y; k.n = n; }); this.finished.catch(() => { }); this.ready = Promise.resolve(this); } play() { } pause() { this.playState = "paused"; } reverse() { } commitStyles() { } persist() { } updatePlaybackRate() { } finish() { if (this.playState === "finished" || this.playState === "idle") return; this.playState = "finished"; keep(this).y(this); fire(this, "finish"); } cancel() { if (this.playState === "idle") return; this.playState = "idle"; keep(this).n(new DOMException("The user aborted a request.", "AbortError")); fire(this, "cancel"); } }); on(Animation.prototype, "finish cancel remove");

let focused = null;
def(HTMLElement.prototype, {
  focus() { if (focused === this || !this.isConnected || this.disabled) return; const was = focused; if (was) { focused = null; fire(was, "blur", FocusEvent, { relatedTarget: this }); fire(was, "focusout", FocusEvent, { bubbles: true, relatedTarget: this }); } focused = this; N.ask("focus", this); fire(this, "focus", FocusEvent, { relatedTarget: was }); fire(this, "focusin", FocusEvent, { bubbles: true, relatedTarget: was }); },
  blur() { if (focused !== this) return; focused = null; N.ask("blur", this); fire(this, "blur", FocusEvent); fire(this, "focusout", FocusEvent, { bubbles: true }); },
  click() { if (!this.disabled && fire(this, "click", PointerEvent, { bubbles: true, cancelable: true, composed: true, view: window, detail: 1 })) usual(this); },
  get tabIndex() { const v = this.getAttribute("tabindex"); return v === null ? (/^(A|BUTTON|INPUT|SELECT|TEXTAREA|IFRAME)$/.test(this.tagName) ? 0 : -1) : parseInt(v, 10) || 0; }, set tabIndex(v) { this.setAttribute("tabindex", v); },
  get contentEditable() { return this.getAttribute("contenteditable") ?? "inherit"; }, set contentEditable(v) { this.setAttribute("contenteditable", v); }, get isContentEditable() { return this.closest("[contenteditable]:not([contenteditable=false])") !== null; }, get draggable() { return this.getAttribute("draggable") === "true"; }, set draggable(v) { this.setAttribute("draggable", !!v); },
  get spellcheck() { return this.getAttribute("spellcheck") !== "false"; }, set spellcheck(v) { this.setAttribute("spellcheck", !!v); }, get translate() { return this.getAttribute("translate") !== "no"; }, set translate(v) { this.setAttribute("translate", v ? "yes" : "no"); },
  get offsetParent() { if (!this.isConnected || this === document.body || styleOf(this).display === "none") return null; for (let n = this.parentElement; n; n = n.parentElement) if (n === document.body || styleOf(n).position !== "static" || /^(TD|TH|TABLE)$/.test(n.tagName)) return n; return null; },
  get outerText() { return this.innerText; }, set outerText(v) { this.replaceWith(v); }, showPopover() { this.setAttribute("popover-open", ""); }, hidePopover() { this.removeAttribute("popover-open"); }, togglePopover() { this.toggleAttribute("popover-open"); },
  attachInternals() { return { setFormValue() { }, setValidity() { }, checkValidity: () => true, reportValidity: () => true, states: new Set(), form: this.closest("form"), shadowRoot: this[KEEP]?.shadow ?? null, labels: [], validity: VALID, validationMessage: "", willValidate: false }; },
});
on(HTMLElement.prototype, COMMON); on(SVGElement.prototype, COMMON);
def(SVGElement.prototype, { focus() { }, blur() { }, get ownerSVGElement() { return this.parentNode?.closest?.("svg") ?? null; }, get tabIndex() { return -1; } });
const SVGAnimatedString = share("SVGAnimatedString", class SVGAnimatedString { }); for (const n of ["SVGLength", "SVGAnimatedLength", "SVGNumber", "SVGRect", "SVGPoint", "SVGMatrix", "SVGTransform"]) share(n, { [n]: class { } }[n]);
getter(SVGElement.prototype, "className", function () { const el = this; return { __proto__: SVGAnimatedString.prototype, get baseVal() { return el.getAttribute("class") ?? ""; }, set baseVal(v) { el.setAttribute("class", v); }, get animVal() { return this.baseVal; }, toString() { return this.baseVal; } }; });
def(SVG.Graphics.prototype, { getBBox() { const r = box(this); return new DOMRect(0, 0, r.width, r.height); }, getCTM() { return new DOMMatrix(); }, getScreenCTM() { return new DOMMatrix(); } }); def(SVG.Geometry.prototype, { getTotalLength() { return 0; }, getPointAtLength() { return new DOMPoint(); } }); def(SVG.SVG.prototype, { createSVGPoint() { return new DOMPoint(); }, createSVGRect() { return new DOMRect(); }, createSVGMatrix() { return new DOMMatrix(); }, get viewBox() { const [x, y, width, height] = (this.getAttribute("viewBox") || "0 0 0 0").split(/[\s,]+/).map(Number), v = { x, y, width, height }; return { baseVal: v, animVal: v }; } });

/* Attributes that are properties too. */
const reflect = (C, list, kind) => {
  for (const n of list.split(" ")) {
    const [prop, attr = prop.toLowerCase()] = n.split("=");
    getter(C.prototype, prop, kind === "flag" ? function () { return this.hasAttribute(attr); } : kind === "int" ? function () { return parseInt(this.getAttribute(attr), 10) || 0; } : kind === "url" ? function () { const v = this.getAttribute(attr); return v === null ? "" : whole(v, v); } : function () { return this.getAttribute(attr) ?? ""; },
      kind === "flag" ? function (v) { this.toggleAttribute(attr, !!v); } : function (v) { this.setAttribute(attr, v); });
  }
};
reflect(Element, "slot"); reflect(HTMLElement, "accessKey autocapitalize nonce popover enterKeyHint inputMode"); reflect(HTMLElement, "autofocus inert", "flag");
for (const C of [HTML.Anchor, HTML.Area, HTML.Link, HTML.Base]) reflect(C, "href", "url"); reflect(HTML.Anchor, "download hreflang ping referrerPolicy"); reflect(HTML.Image, "srcset sizes crossOrigin useMap decoding loading fetchPriority referrerPolicy");
for (const C of [HTML.Image, HTML.Script, HTML.IFrame, HTML.Media, HTML.Source, HTML.Track, HTML.Embed, HTML.Input]) reflect(C, "src", "url");
reflect(HTML.Script, "type charset crossOrigin integrity referrerPolicy fetchPriority"); reflect(HTML.Script, "defer noModule", "flag"); reflect(HTML.Link, "as type crossOrigin hreflang media integrity referrerPolicy fetchPriority"); reflect(HTML.Style, "media type"); reflect(HTML.Meta, "content httpEquiv=http-equiv media");
reflect(HTML.Input, "accept autocomplete formAction formMethod max min pattern step dirName defaultValue=value"); reflect(HTML.Input, "multiple readOnly required formNoValidate defaultChecked=checked", "flag"); reflect(HTML.Input, "size", "int"); reflect(HTML.TextArea, "autocomplete wrap"); reflect(HTML.TextArea, "readOnly required", "flag"); reflect(HTML.TextArea, "rows cols", "int");
reflect(HTML.Select, "autocomplete"); reflect(HTML.Select, "multiple required", "flag"); reflect(HTML.Option, "defaultSelected=selected", "flag"); reflect(HTML.Form, "acceptCharset=accept-charset autocomplete enctype encoding=enctype"); reflect(HTML.Form, "noValidate", "flag"); reflect(HTML.IFrame, "srcdoc allow width height loading referrerPolicy"); reflect(HTML.IFrame, "allowFullscreen", "flag");
reflect(HTML.TableCell, "headers scope"); reflect(HTML.OList, "start", "int"); reflect(HTML.LI, "value", "int"); reflect(HTML.Time, "dateTime"); reflect(HTML.Media, "autoplay controls loop defaultMuted=muted playsInline", "flag"); reflect(HTML.Media, "preload crossOrigin"); reflect(HTML.Video, "poster", "url"); reflect(HTML.Video, "width height", "int"); reflect(HTML.OptGroup, "label"); reflect(HTML.Track, "kind label srclang"); reflect(HTML.Source, "media sizes srcset type"); reflect(HTML.Data, "value"); reflect(HTML.Object, "data type");
for (const k of ["colSpan", "rowSpan"]) getter(HTML.TableCell.prototype, k, function () { return parseInt(this.getAttribute(k), 10) || 1; }, function (v) { this.setAttribute(k, v); });
getter(HTML.Form.prototype, "action", function () { const v = this.getAttribute("action"); return v ? whole(v, v) : location.href; }, function (v) { this.setAttribute("action", v); }); getter(HTML.Form.prototype, "method", function () { const v = (this.getAttribute("method") || "").toLowerCase(); return v === "post" || v === "dialog" ? v : "get"; }, function (v) { this.setAttribute("method", v); });
for (const C of [HTML.Anchor, HTML.Area]) { def(C.prototype, { toString() { return this.href; } }); for (const p of "protocol username password host hostname port pathname search hash".split(" ")) getter(C.prototype, p, function () { const u = URL.parse(this.href); return u ? u[p] : p === "protocol" ? ":" : ""; }, function (v) { const u = URL.parse(this.href); if (u) { u[p] = v; this.setAttribute("href", u.href); } }); getter(C.prototype, "origin", function () { return URL.parse(this.href)?.origin ?? ""; }); }
getter(HTML.Anchor.prototype, "text", function () { return this.textContent; }, function (v) { this.textContent = v; });
for (const [C, p, a] of [[HTML.Link, "relList", "rel"], [HTML.Anchor, "relList", "rel"], [HTML.Link, "sizes", "sizes"], [HTML.IFrame, "sandbox", "sandbox"]]) getter(C.prototype, p, function () { return tokens(this, a); }, function (v) { this.setAttribute(a, v); });
for (const k of ["contentWindow", "contentDocument"]) getter(HTML.IFrame.prototype, k, () => null);
getter(HTML.Template.prototype, "content", function () { return (keep(this).content ||= N.ask("content", this)); });
getter(HTML.Template.prototype, "innerHTML", function () { return N.ask("html", this.content); }, function (h) { this.content.replaceChildren(N.ask("read", this, h === null ? "" : h)); });

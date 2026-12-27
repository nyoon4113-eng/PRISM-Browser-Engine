
/* ---------- canvases ----------
   A context notes what it is told to draw, as numbers, and hands them over
   many at a time: at the end of the turn, or when something reads them. The
   numbers of the calls are those of prism-canvas. */
const CTX = Symbol("context"), num = Number;
const matrixOf = (v) => { if (!v) return [1, 0, 0, 1, 0, 0]; const { a, b, c, d, e, f } = v; return [a ?? v.m11 ?? 1, b ?? v.m12 ?? 0, c ?? v.m21 ?? 0, d ?? v.m22 ?? 1, e ?? v.m41 ?? 0, f ?? v.m42 ?? 0].map(num); };
const times = (m, n) => [m[0] * n[0] + m[2] * n[1], m[1] * n[0] + m[3] * n[1], m[0] * n[2] + m[2] * n[3], m[1] * n[2] + m[3] * n[3], m[0] * n[4] + m[2] * n[5] + m[4], m[1] * n[4] + m[3] * n[5] + m[5]];
const back = (m) => { const d = m[0] * m[3] - m[1] * m[2]; return [m[3] / d, -m[1] / d, -m[2] / d, m[0] / d, (m[2] * m[5] - m[3] * m[4]) / d, (m[1] * m[4] - m[0] * m[5]) / d]; };
const DOMMatrixReadOnly = share("DOMMatrixReadOnly", class DOMMatrixReadOnly {
  constructor(v) { let m = [1, 0, 0, 1, 0, 0]; if (typeof v === "string") { const n = (/^\s*matrix\(([^)]*)\)/.exec(v)?.[1] ?? "").split(",").map(num); if (n.length === 6) m = n; } else if (isObj(v)) { const l = isFn(v[Symbol.iterator]) ? [...v].map(num) : null; m = !l ? matrixOf(v) : l.length === 16 ? [l[0], l[1], l[4], l[5], l[12], l[13]] : l; } keep(this).m = m; }
  get is2D() { return true; } get isIdentity() { return keep(this).m.join() === "1,0,0,1,0,0"; } #new(m) { const r = new DOMMatrix(); keep(r).m = m; return r; }
  multiply(o) { return this.#new(times(keep(this).m, matrixOf(o))); } translate(x = 0, y = 0) { return this.#new(times(keep(this).m, [1, 0, 0, 1, x, y])); } scale(x = 1, y = x, _, ox = 0, oy = 0) { return this.#new(times(times(times(keep(this).m, [1, 0, 0, 1, ox, oy]), [x, 0, 0, y, 0, 0]), [1, 0, 0, 1, -ox, -oy])); }
  rotate(x = 0, y, z) { const a = ((z ?? x) * Math.PI) / 180, c = Math.cos(a), s = Math.sin(a); return this.#new(times(keep(this).m, [c, s, -s, c, 0, 0])); } skewX(a) { return this.#new(times(keep(this).m, [1, 0, Math.tan((a * Math.PI) / 180), 1, 0, 0])); } skewY(a) { return this.#new(times(keep(this).m, [1, Math.tan((a * Math.PI) / 180), 0, 1, 0, 0])); }
  flipX() { return this.scale(-1, 1); } flipY() { return this.scale(1, -1); } inverse() { return this.#new(back(keep(this).m)); } transformPoint(p = {}) { const { x = 0, y = 0, z = 0, w = 1 } = p, m = keep(this).m; return new DOMPoint(m[0] * x + m[2] * y + m[4] * w, m[1] * x + m[3] * y + m[5] * w, z, w); }
  toFloat32Array() { return new Float32Array(this.#all()); } toFloat64Array() { return new Float64Array(this.#all()); } #all() { const [a, b, c, d, e, f] = keep(this).m; return [a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1]; }
  toString() { return `matrix(${keep(this).m.join(", ")})`; } toJSON() { const [a, b, c, d, e, f] = keep(this).m; return { a, b, c, d, e, f, is2D: true }; } static fromMatrix(o) { return new this(matrixOf(o)); }
});
const DOMMatrix = share("DOMMatrix", class DOMMatrix extends DOMMatrixReadOnly {
  multiplySelf(o) { keep(this).m = keep(this.multiply(o)).m; return this; } preMultiplySelf(o) { keep(this).m = times(matrixOf(o), keep(this).m); return this; } translateSelf(...a) { keep(this).m = keep(this.translate(...a)).m; return this; } scaleSelf(...a) { keep(this).m = keep(this.scale(...a)).m; return this; }
  rotateSelf(...a) { keep(this).m = keep(this.rotate(...a)).m; return this; } invertSelf() { keep(this).m = back(keep(this).m); return this; } setMatrixValue(s) { keep(this).m = keep(new DOMMatrix(s)).m; return this; }
}); make("WebKitCSSMatrix", DOMMatrix);
["a", "b", "c", "d", "e", "f"].forEach((k, i) => { for (const n of [k, ["m11", "m12", "m21", "m22", "m41", "m42"][i]]) getter(DOMMatrixReadOnly.prototype, n, function () { return keep(this).m[i]; }, function (v) { keep(this).m[i] = +v; }); });
const DOMPoint = share("DOMPoint", class DOMPoint { constructor(x = 0, y = 0, z = 0, w = 1) { this.x = x; this.y = y; this.z = z; this.w = w; } static fromPoint(p = {}) { return new this(p.x, p.y, p.z, p.w); } matrixTransform(m) { return new DOMMatrix(m).transformPoint(this); } toJSON() { const { x, y, z, w } = this; return { x, y, z, w }; } }); share("DOMPointReadOnly", DOMPoint);

const ImageData = share("ImageData", class ImageData {
  constructor(a, b, c, d) {
    const own = isObj(a), w = own ? b >>> 0 : a >>> 0, h = own ? (c === undefined || isObj(c) ? a.length / 4 / w : c >>> 0) : b >>> 0; if (!w || !h) no("IndexSizeError", "The source width or height is zero."); if (own && a.length !== w * h * 4) no("InvalidStateError", "The input data length is not equal to (4 * width * height).");
    for (const [k, v] of [["width", w], ["height", h], ["data", own ? a : new Uint8ClampedArray(w * h * 4)], ["colorSpace", "srgb"]]) defineProperty(this, k, { value: v, enumerable: true });
  }
}); tag(ImageData.prototype, "ImageData");

/* What is still to be drawn, by context. */
const waiting = new Set(); let planned2D = false;
const flushAll = () => { planned2D = false; for (const k of [...waiting]) flush(k); };
const flush = (k) => { if (!waiting.delete(k)) return; const { ops, texts } = k; k.ops = []; k.texts = []; N.draw(k.id, ops, texts); };
const dirty = (k) => { if (waiting.has(k)) { if (k.ops.length > 100_000) flush(k); return; } waiting.add(k); if (!planned2D) { planned2D = true; queueMicrotask(flushAll); } };
let free2D = 0x80000000; const nextCanvas = () => free2D++;
const paper = (o) => o[KEEP]?.paper;
/* `[kind, number, name]` of a picture to draw, and its size. */
const source = (v) => {
  const c = isObj(v) ? paper(v) : null; if (c) { if (c.ctx) flush(c.ctx); if (c.gl) N.work("glsettle", text(c.id)); if (!c.w || !c.h) { if (v instanceof ImageBitmap) no("InvalidStateError", "The image source is detached."); no("InvalidStateError", "The image argument is a canvas element with a width or height of 0."); } return { id: [1, c.id, ""], w: c.w, h: c.h }; }
  if (N.isNode(v) && v.localName === "canvas") { const p = paperOf(v); return source(p.el); }
  if (N.isNode(v) && /^(img|image)$/.test(v.localName)) { const name = N.ask("source", v); if (!v.complete || !name) return null; const w = v.naturalWidth, h = v.naturalHeight; if (!w) no("InvalidStateError", "The HTMLImageElement provided is in the 'broken' state."); return { id: [0, 0, name], w, h }; }
  if (N.isNode(v) && v.localName === "video") return null; fail("The provided value is not of type '(CSSImageValue or HTMLCanvasElement or HTMLImageElement or HTMLVideoElement or ImageBitmap or OffscreenCanvas or SVGImageElement or VideoFrame)'");
};
const CanvasGradient = share("CanvasGradient", class CanvasGradient {
  constructor(k, ops) { if (k !== OWN) cannot(); Object.assign(keep(this), { ops, stops: [] }); }
  addColorStop(at, c) { at = +at; if (!(at >= 0 && at <= 1)) no("IndexSizeError", `The provided value (${at}) is outside the range (0.0, 1.0).`); const p = colorOf(text(c)); if (!p) no("SyntaxError", `The value provided ('${c}') could not be parsed as a color.`); const l = keep(this).stops; let i = l.length; while (i && l[i - 1][0] > at) i--; l.splice(i, 0, [at, p.n]); }
});
tag(CanvasGradient.prototype, "CanvasGradient");
const CanvasPattern = share("CanvasPattern", class CanvasPattern { constructor(k, s, repeat) { if (k !== OWN) cannot(); Object.assign(keep(this), { s, repeat, m: [1, 0, 0, 1, 0, 0] }); } setTransform(m) { keep(this).m = matrixOf(m); } });
const colors2D = new Map(), colorOf = (s) => { let c = colors2D.get(s); if (c === undefined) { const l = host("color", s).split("|"); c = l.length === 2 ? { css: l[0], n: +l[1] } : null; if (colors2D.size > 4000) colors2D.clear(); colors2D.set(s, c); } return c; };

/* The path calls, which a context and a Path2D share. `add` notes one. */
const four = (x, y, w, h) => [+x, +y, +w, +h];
const pathCalls = (add) => ({
  closePath() { add(this, [9]); }, moveTo(x, y) { add(this, [5, +x, +y]); }, lineTo(x, y) { add(this, [6, +x, +y]); }, quadraticCurveTo(a, b, x, y) { add(this, [7, +a, +b, +x, +y]); }, bezierCurveTo(a, b, c, d, x, y) { add(this, [8, +a, +b, +c, +d, +x, +y]); },
  arc(x, y, r, a, b, ccw = false) { if (r < 0) no("IndexSizeError", `The radius provided (${r}) is negative.`); add(this, [10, +x, +y, +r, +r, 0, +a, +b, ccw ? 1 : 0]); }, ellipse(x, y, rx, ry, t, a, b, ccw = false) { if (rx < 0 || ry < 0) no("IndexSizeError", "The radius provided is negative."); add(this, [10, +x, +y, +rx, +ry, +t, +a, +b, ccw ? 1 : 0]); },
  arcTo(a, b, c, d, r) { if (r < 0) no("IndexSizeError", `The radius provided (${r}) is negative.`); add(this, [11, +a, +b, +c, +d, +r]); }, rect(x, y, w, h) { add(this, [12, +x, +y, +w, +h]); },
  roundRect(x, y, w, h, r = 0) { const l = (isObj(r) && isFn(r[Symbol.iterator]) ? [...r] : [r]).map((v) => (isObj(v) ? [+(v.x ?? 0), +(v.y ?? 0)] : [+v, +v])); if (!l.length || l.length > 4) throw new RangeError(`${l.length} radii provided. Between one and four radii are necessary.`); const [a, b = a, c = a, d = b] = l; for (const [p, q] of l) if (p < 0 || q < 0) throw new RangeError("Radius value is negative."); add(this, [13, ...four(x, y, w, h), ...a, ...b, ...c, ...d]); },
});
const Path2D = share("Path2D", class Path2D { constructor(p) { const l = (keep(this).parts = []); if (p instanceof Path2D) l.push(...keep(p).parts.map((x) => (isFn(x.push) ? [...x] : x))); else if (p !== undefined) l.push({ svg: text(p) }); } addPath(p, m) { keep(this).parts.push({ path: [...keep(p).parts], m: matrixOf(m) }); } });
def(Path2D.prototype, pathCalls((o, l) => { keep(o).parts.push(l); }));
const putPath = (k, parts, m) => { for (const p of parts) { if (p.svg !== undefined) k.ops.push(14, k.texts.push(p.svg) - 1, 1, 0, 0, 1, 0, 0); else if (p.path) { const n = times(m, p.m); k.ops.push(3, ...n); putPath(k, p.path, n); k.ops.push(3, ...m); } else k.ops.push(...p); } };
/* Calls `f` with a path in place of the context's own, if one is given. */
const withPath = (k, p, f) => { if (!(p instanceof Path2D)) return f(); k.ops.push(15); putPath(k, keep(p).parts, k.m); const r = f(); k.ops.push(16); return r; };

const BLENDS = "source-over source-in source-out source-atop destination-over destination-in destination-out destination-atop lighter copy xor multiply screen overlay darken lighten color-dodge color-burn hard-light soft-light difference exclusion hue saturation color luminosity".split(" ");
const CAPS = ["butt", "round", "square"], JOINS = ["miter", "round", "bevel"], BASES = ["alphabetic", "top", "hanging", "middle", "ideographic", "bottom"], ALIGNS = { left: 0, start: 0, center: 0.5, right: 1, end: 1 };
const FRESH = { fillStyle: "#000000", strokeStyle: "#000000", lineWidth: 1, lineCap: "butt", lineJoin: "miter", miterLimit: 10, lineDashOffset: 0, dash: [], globalAlpha: 1, globalCompositeOperation: "source-over", shadowColor: "rgba(0, 0, 0, 0)", shadowBlur: 0, shadowOffsetX: 0, shadowOffsetY: 0, imageSmoothingEnabled: true, imageSmoothingQuality: "low", filter: "none", font: "10px sans-serif", textAlign: "start", textBaseline: "alphabetic", direction: "ltr", letterSpacing: "0px", wordSpacing: "0px", fontKerning: "auto", fontStretch: "normal", fontVariantCaps: "normal", textRendering: "auto" };
/* The ink of a gradient or pattern goes along each time: it may have changed. */
const ink = (k, line) => { const v = line ? k.s.strokeStyle : k.s.fillStyle; if (typeof v === "string") return; const o = keep(v); if (o.stops) { k.ops.push(31, line, ...o.ops, o.stops.length); for (const s of o.stops) k.ops.push(s[0], s[1]); } else k.ops.push(32, line, o.s.id[0], o.s.id[1], k.texts.push(o.s.id[2]) - 1, o.repeat, ...o.m); };
const pen = (k) => { const s = k.s; k.ops.push(35, s.lineWidth, CAPS.indexOf(s.lineCap), JOINS.indexOf(s.lineJoin), s.miterLimit); }, dash = (k) => { const s = k.s; k.ops.push(36, s.lineDashOffset, s.dash.length, ...s.dash); }, shade = (k) => { const s = k.s; k.ops.push(42, colorOf(s.shadowColor)?.n ?? 0, s.shadowBlur, s.shadowOffsetX, s.shadowOffsetY); };
let measuredWith = 0; const measures = new Map();
const measure = (k, s) => { if (measuredWith !== fontsCame) { measures.clear(); measuredWith = fontsCame; } const key = `${k.s.font}\n${k.s.direction === "rtl" ? 1 : 0}\n${s}`; let m = measures.get(key); if (!m) { m = host("measure", key).split(" ").map(num); if (measures.size > 5000) measures.clear(); measures.set(key, m); } return m; };
const TextMetrics = share("TextMetrics", class TextMetrics { });
const oneLine = (s) => text(s).replace(/[\t\n\f\r\v]/g, " ");

const CanvasContext = share("CanvasRenderingContext2D", class CanvasRenderingContext2D {
  constructor(o, el, p) { if (o !== OWN) cannot(); defineProperty(this, CTX, { value: { id: p.id, ops: [], texts: [], el, p, s: { ...FRESH, dash: [] }, m: [1, 0, 0, 1, 0, 0], stack: [] } }); }
  get canvas() { return this[CTX].el; } getContextAttributes() { return { alpha: true, colorSpace: "srgb", desynchronized: false, willReadFrequently: false }; } isContextLost() { return false; }
  save() { const k = this[CTX]; k.stack.push([{ ...k.s }, k.m]); k.ops.push(0); dirty(k); } restore() { const k = this[CTX], t = k.stack.pop(); if (!t) return; k.s = t[0]; k.m = t[1]; k.ops.push(1); dirty(k); }
  reset() { restart(this[CTX]); }
  #to(k, m) { if (!m.every(Number.isFinite)) return; k.m = m; k.ops.push(3, m[0], m[1], m[2], m[3], m[4], m[5]); dirty(k); }
  translate(x, y) { const k = this[CTX], m = k.m; x = +x; y = +y; this.#to(k, [m[0], m[1], m[2], m[3], m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]); } scale(x, y) { const k = this[CTX], m = k.m; x = +x; y = +y; this.#to(k, [m[0] * x, m[1] * x, m[2] * y, m[3] * y, m[4], m[5]]); }
  rotate(a) { const k = this[CTX], c = Math.cos(a), s = Math.sin(a); this.#to(k, times(k.m, [c, s, -s, c, 0, 0])); } transform(a, b, c, d, e, f) { const k = this[CTX]; this.#to(k, times(k.m, [+a, +b, +c, +d, +e, +f])); }
  setTransform(a, b, c, d, e, f) { const k = this[CTX]; this.#to(k, a === undefined || isObj(a) ? matrixOf(a) : [+a, +b, +c, +d, +e, +f]); } resetTransform() { this.#to(this[CTX], [1, 0, 0, 1, 0, 0]); } getTransform() { return new DOMMatrix(this[CTX].m); }
  beginPath() { const k = this[CTX]; k.ops.push(4); dirty(k); }
  fill(p, r) { const k = this[CTX]; ink(k, 0); if (!isObj(p)) r = p; withPath(k, p, () => k.ops.push(20, r === "evenodd" ? 1 : 0)); dirty(k); } stroke(p) { const k = this[CTX]; ink(k, 1); withPath(k, p, () => k.ops.push(21)); dirty(k); } clip(p, r) { const k = this[CTX]; if (!isObj(p)) r = p; withPath(k, p, () => k.ops.push(22, r === "evenodd" ? 1 : 0)); dirty(k); }
  fillRect(x, y, w, h) { const k = this[CTX]; ink(k, 0); k.ops.push(23, +x, +y, +w, +h); dirty(k); } strokeRect(x, y, w, h) { const k = this[CTX]; ink(k, 1); k.ops.push(24, +x, +y, +w, +h); dirty(k); } clearRect(x, y, w, h) { const k = this[CTX]; k.ops.push(25, +x, +y, +w, +h); dirty(k); }
  #hit(p, x, y, r, line) { const k = this[CTX]; if (!isObj(p)) { r = y; y = x; x = p; } return withPath(k, p, () => { waiting.add(k); flush(k); const a = N.work("hit", `${k.id} ${+x} ${+y} ${r === "evenodd" ? 1 : 0} ${line}`); waiting.add(k); return a?.[0] === "1"; }); } isPointInPath(p, x, y, r) { return this.#hit(p, x, y, r, 0); } isPointInStroke(p, x, y) { return this.#hit(p, x, y, "", 1); }
  setLineDash(l) { l = [...l].map(num); if (l.some((n) => !(n >= 0 && n < Infinity))) return; const k = this[CTX]; k.s.dash = l.length % 2 ? [...l, ...l] : l; dash(k); dirty(k); } getLineDash() { return [...this[CTX].s.dash]; }
  createLinearGradient(a, b, c, d) { return new CanvasGradient(OWN, [0, +a, +b, 0, +c, +d, 0]); } createRadialGradient(a, b, r, c, d, s) { if (r < 0 || s < 0) no("IndexSizeError", "The radius provided is less than 0."); return new CanvasGradient(OWN, [1, +a, +b, +r, +c, +d, +s]); } createConicGradient(a, x, y) { return new CanvasGradient(OWN, [2, +x, +y, +a, 0, 0, 0]); }
  createPattern(v, r) { const i = ["no-repeat", "repeat-x", "repeat-y", "repeat"].indexOf(r === null || r === "" ? "repeat" : text(r)); if (i < 0) no("SyntaxError", `The provided type ('${r}') is not one of 'repeat', 'no-repeat', 'repeat-x', or 'repeat-y'.`); const s = source(v); return s && new CanvasPattern(OWN, s, i); }
  drawImage(v, ...a) {
    const n = a.length, k = this[CTX]; if (n !== 2 && n !== 4 && n !== 8) fail(`Failed to execute 'drawImage' on 'CanvasRenderingContext2D': Valid arities are: [3, 5, 9], but ${n + 1} arguments provided.`); const s = source(v); if (!s) return;
    k.ops.push(50, s.id[0], s.id[1], k.texts.push(s.id[2]) - 1); if (n === 8) for (const x of a) k.ops.push(+x); else k.ops.push(0, 0, s.w, s.h, +a[0], +a[1], n === 4 ? +a[2] : s.w, n === 4 ? +a[3] : s.h);
    dirty(k); if (s.id[0]) flush(k);                          // the other canvas may change before the turn ends
  }
  #text(s, x, y, most, line) { const k = this[CTX], t = k.s, rtl = t.direction === "rtl", a = t.textAlign; ink(k, line); k.ops.push(51, k.texts.push(oneLine(s)) - 1, k.texts.push(t.font) - 1, +x, +y, most === undefined ? 0 : +most, line, rtl && (a === "start" || a === "end") ? 1 - ALIGNS[a] : ALIGNS[a], BASES.indexOf(t.textBaseline), rtl ? 1 : 0); dirty(k); }
  fillText(s, x, y, most) { if (most !== undefined && !(most > 0)) return; this.#text(s, x, y, most, 0); } strokeText(s, x, y, most) { if (most !== undefined && !(most > 0)) return; this.#text(s, x, y, most, 1); }
  measureText(s) {
    const k = this[CTX], [width, up, down, l, t, r, b] = measure(k, oneLine(s)), a = ALIGNS[k.s.textAlign] * width, m = new TextMetrics(), by = [0, up, up * 0.8, up - (up + down) / 2, -down * 0.3, -down][BASES.indexOf(k.s.textBaseline)];
    return Object.assign(m, { width, actualBoundingBoxLeft: a - l, actualBoundingBoxRight: r - a, actualBoundingBoxAscent: -t - by, actualBoundingBoxDescent: b + by, fontBoundingBoxAscent: up - by, fontBoundingBoxDescent: down + by, emHeightAscent: up - by, emHeightDescent: down + by, hangingBaseline: up * 0.8 - by, alphabeticBaseline: -by, ideographicBaseline: -down - by });
  }
  createImageData(a, b) { return isObj(a) ? new ImageData(a.width, a.height) : new ImageData(Math.abs(a), Math.abs(b)); }
  getImageData(x, y, w, h) { const k = this[CTX]; [x, y, w, h] = [x, y, w, h].map((n) => Math.trunc(n)); if (!w || !h) no("IndexSizeError", "The source width or height is 0."); if (w < 0) { x += w; w = -w; } if (h < 0) { y += h; h = -h; } flush(k); const r = N.work("pixels", `${k.id} ${x} ${y} ${w} ${h}`); if (!r) no("SecurityError", "The canvas has been tainted by cross-origin data."); return new ImageData(new Uint8ClampedArray(r[1]), w, h); }
  putImageData(d, x, y, px = 0, py = 0, pw = d.width, ph = d.height) { const k = this[CTX]; if (pw < 0) { px += pw; pw = -pw; } if (ph < 0) { py += ph; ph = -ph; } flush(k); const v = d.data; N.work("putpixels", [k.id, d.width, d.height, x, y, px, py, pw, ph].map(Math.trunc).join(" "), v.byteLength === v.buffer.byteLength ? v.buffer : v.slice().buffer); }
  drawFocusIfNeeded() { } scrollPathIntoView() { }
}); tag(CanvasContext.prototype, "CanvasRenderingContext2D");
def(CanvasContext.prototype, pathCalls((o, l) => { const k = o[CTX], p = k.ops; for (let i = 0; i < l.length; i++) p.push(l[i]); dirty(k); }));
/* The properties. `set` gives the value to keep, or undefined for one that
   is not valid, and `tell` notes what changed. */
{
  const prop = (name, set, tell) => getter(CanvasContext.prototype, name, function () { return this[CTX].s[name]; }, function (v) { const k = this[CTX]; v = set(v); if (v === undefined || v === k.s[name]) return; k.s[name] = v; if (tell) { tell(k, v); dirty(k); } });
  const above = (or) => (v) => { v = +v; return v > or && v < Infinity ? v : undefined; }, any = (v) => { v = +v; return Number.isFinite(v) ? v : undefined; }, one = (l) => (v) => (l.includes((v = text(v))) ? v : undefined);
  for (const [name, line] of [["fillStyle", 0], ["strokeStyle", 1]]) prop(name, (v) => (v instanceof CanvasGradient || v instanceof CanvasPattern ? v : colorOf(text(v))?.css), (k, v) => { if (typeof v === "string") k.ops.push(30, line, colorOf(v).n); });
  prop("lineWidth", above(0), pen); prop("lineCap", one(CAPS), pen); prop("lineJoin", one(JOINS), pen); prop("miterLimit", above(0), pen); prop("lineDashOffset", any, dash);
  prop("globalAlpha", (v) => { v = +v; return v >= 0 && v <= 1 ? v : undefined; }, (k, v) => k.ops.push(40, v)); prop("globalCompositeOperation", one(BLENDS), (k, v) => k.ops.push(41, BLENDS.indexOf(v)));
  prop("shadowColor", (v) => colorOf(text(v))?.css, shade); prop("shadowBlur", (v) => { v = +v; return v >= 0 && v < Infinity ? v : undefined; }, shade); prop("shadowOffsetX", any, shade); prop("shadowOffsetY", any, shade);
  prop("imageSmoothingEnabled", (v) => !!v, (k, v) => k.ops.push(43, v ? 1 : 0)); prop("imageSmoothingQuality", one(["low", "medium", "high"]));
  prop("filter", text, (k, v) => k.ops.push(44, +(/^\s*blur\(\s*([\d.]+)px\s*\)\s*$/.exec(v)?.[1] ?? 0)));
  prop("font", (v) => host("font", text(v)) || undefined); prop("textAlign", one(Object.keys(ALIGNS))); prop("textBaseline", one(BASES)); prop("direction", (v) => ((v = text(v)) === "inherit" ? "ltr" : v === "ltr" || v === "rtl" ? v : undefined));
  for (const n of ["letterSpacing", "wordSpacing", "fontKerning", "fontStretch", "fontVariantCaps", "textRendering"]) prop(n, text);
}
const restart = (k) => { k.ops = [2, k.p.w, k.p.h]; k.texts = []; k.stack = []; k.s = { ...FRESH, dash: [] }; k.m = [1, 0, 0, 1, 0, 0]; waiting.delete(k); dirty(k); };
const context2D = (el, p, kind, o) => {
  kind = text(kind).toLowerCase(); if (/^(experimental-)?webgl2?$/.test(kind)) return contextGL(el, p, kind, o); if (kind === "bitmaprenderer") return (p.bits ??= { canvas: el, transferFromImageBitmap(b) { const s = b && paper(b); resize(p, s?.w ?? p.w, s?.h ?? p.h); if (s) { context2D(el, p, "2d").drawImage(b, 0, 0); b.close(); } } });
  if (kind !== "2d" || p.glass) return null; if (!p.ctx) { const c = new CanvasContext(OWN, el, p); p.context = c; p.ctx = c[CTX]; restart(p.ctx); } return p.context;
};
const resize = (p, w, h) => { p.w = w; p.h = h; if (p.ctx) restart(p.ctx); else if (p.gl) N.work("glsize", `${p.id} ${w} ${h}`); else N.draw(p.id, [2, w, h], []); };
const picked = async (p, type, quality) => { if (p.ctx) flush(p.ctx); const r = N.work("encode", `${p.id} ${text(type ?? "image/png")} ${quality ?? ""}`); if (!r) no("SecurityError", "Tainted canvases may not be exported."); return new Blob([r[1]], { type: r[0] }); };

const OffscreenCanvas = share("OffscreenCanvas", class OffscreenCanvas extends EventTarget {
  constructor(w, h) { super(); keep(this).paper = { id: nextCanvas(), w: w >>> 0, h: h >>> 0, el: this }; resize(paper(this), w >>> 0, h >>> 0); }
  get width() { return paper(this).w; } set width(v) { resize(paper(this), v >>> 0, paper(this).h); } get height() { return paper(this).h; } set height(v) { resize(paper(this), paper(this).w, v >>> 0); }
  getContext(kind, o) { return context2D(this, paper(this), kind, o); } convertToBlob(o) { return picked(paper(this), o?.type, o?.quality); }
  transferToImageBitmap() { const p = paper(this); if (p.ctx) flush(p.ctx); if (p.gl) N.work("glsettle", text(p.id)); const b = bitmap(p.w, p.h); N.draw(b[KEEP].paper.id, [50, 1, p.id, 0, 0, 0, p.w, p.h, 0, 0, p.w, p.h], [""]); if (p.ctx) p.context.clearRect(0, 0, p.w, p.h); return b; }
}); tag(OffscreenCanvas.prototype, "OffscreenCanvas"); share("OffscreenCanvasRenderingContext2D", CanvasContext);
const ImageBitmap = share("ImageBitmap", class ImageBitmap { constructor(k) { if (k !== OWN) cannot(); } get width() { return paper(this).w; } get height() { return paper(this).h; } close() { const p = paper(this); if (p.w) N.work("free", text(p.id)); p.w = p.h = 0; } });
const bitmap = (w, h) => { const b = new ImageBitmap(OWN); keep(b).paper = { id: nextCanvas(), w, h, el: b }; N.draw(paper(b).id, [2, w, h], []); return b; };
const toBitmap = async (v, ...a) => {
  let o = isObj(a[a.length - 1]) ? a.pop() : {}, s;
  if (v instanceof Blob) { const id = nextCanvas(), r = N.work("decode", text(id), keep(v).data.slice().buffer); if (!r) no("InvalidStateError", "The source image could not be decoded."); const [w, h] = r[0].split(" ").map(num); s = { id: [1, id, ""], w, h, own: true }; }
  else if (v instanceof ImageData) { const b = bitmap(v.width, v.height); N.work("putpixels", `${paper(b).id} ${v.width} ${v.height} 0 0 0 0 ${v.width} ${v.height}`, v.data.slice().buffer); s = { id: [1, paper(b).id, ""], w: v.width, h: v.height, own: true }; }
  else s = source(v) ?? no("InvalidStateError", "The provided element is not ready.");
  const [x = 0, y = 0, sw = s.w, sh = s.h] = a, w = o.resizeWidth ?? (o.resizeHeight ? Math.round((sw * o.resizeHeight) / sh) : Math.abs(sw)), h = o.resizeHeight ?? (o.resizeWidth ? Math.round((sh * o.resizeWidth) / sw) : Math.abs(sh)), b = bitmap(w, h), turn = o.imageOrientation === "flipY"; if (o.premultiplyAlpha === "none") paper(b).plain = true;
  N.draw(paper(b).id, [...(turn ? [3, 1, 0, 0, -1, 0, h] : []), 50, s.id[0], s.id[1], 0, x, y, sw, sh, 0, 0, w, h], [s.id[2]]); if (s.own) N.work("free", text(s.id[1])); return b;
};
method({ createImageBitmap(v, ...a) { return toBitmap(v, ...a); } });

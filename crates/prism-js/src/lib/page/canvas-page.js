
/* `<canvas>` itself. Its number is its node's. */
const sideOf = (el, k, or) => { const n = parseInt(el.getAttribute(k) ?? "", 10); return n >= 0 ? n : or; };
const paperOf = (el) => (keep(el).paper ??= { id: N.id(el), w: sideOf(el, "width", 300), h: sideOf(el, "height", 150), el });
const Canvas = HTML.Canvas.prototype;
for (const [k, or] of [["width", 300], ["height", 150]]) getter(Canvas, k, function () { return sideOf(this, k, or); }, function (v) { this.setAttribute(k, v >>> 0); });
{
  /* Setting its size, even to what it is, clears it. */
  const set = Element.prototype.setAttribute, take = Element.prototype.removeAttribute, again = (el, k) => { if (/^(width|height)$/i.test(k)) { const p = keep(el).paper; if (p) resize(p, sideOf(el, "width", 300), sideOf(el, "height", 150)); } };
  def(Canvas, {
    setAttribute(k, v) { apply(set, this, [k, v]); again(this, k); }, removeAttribute(k) { apply(take, this, [k]); again(this, k); },
    getContext(kind, o) { const p = paperOf(this); if (p.away) no("InvalidStateError", "Cannot get context from a canvas that has transferred its control to offscreen."); return context2D(this, p, kind, o); },
    toDataURL(type, q) { const p = paperOf(this); if (!p.w || !p.h) return "data:,"; if (p.ctx) flush(p.ctx); else if (!p.gl) N.draw(p.id, [2, p.w, p.h], []); const r = N.work("dataurl", `${p.id} ${text(type ?? "image/png")} ${q ?? ""}`); if (!r) no("SecurityError", "Tainted canvases may not be exported."); return r[0]; },
    toBlob(f, type, q) { const p = paperOf(this); if (!p.ctx && !p.gl) N.draw(p.id, [2, p.w, p.h], []); picked(p, type, q).then((b) => soon(() => f(b)), () => soon(() => f(null))); },
    transferControlToOffscreen() { const p = paperOf(this); if (p.ctx || p.gl || p.away) no("InvalidStateError", "Cannot transfer control from a canvas that has a rendering context."); p.away = true; const o = new OffscreenCanvas(p.w, p.h); paper(o).shows = p.id; N.work("shows", `${paper(o).id} ${p.id}`); return o; },
    captureStream() { no("NotSupportedError", "Recording is not here yet"); },
  });
}

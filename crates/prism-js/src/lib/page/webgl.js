/* ---------- WebGL ----------
   The browser has the calls and the names of their numbers (`glnames`); this
   makes the classes out of them, once a page first wants one. `N.gl` makes a
   call: on which canvas, which call, and what goes with it. */
const GL = Symbol("gl"), ID = Symbol("id");
let glasses;
const webgl = () => (glasses ??= makeWebGL());
const makeWebGL = () => {
  const { defineProperties } = Object;
  const [calls, one, two, ...more] = N.work("glnames", "0")[0].trim().split("\n"), op = {}; calls.split(" ").forEach((n, i) => { op[n] = i; }); const PICTURE = 65536;
  const numbers = (l, o = {}) => { for (let i = 0; i + 1 < l.length; i += 2) o[l[i]] = parseInt(l[i + 1], 16); return o; }, C1 = numbers(one.slice(2).split(" ")), C2 = numbers(two.slice(2).split(" "));
  const known = more.map((l) => { const [name, when, needs, ...c] = l.split(" "); return { name, when: +when, needs: needs === "-" ? [] : needs.split("|").map((a) => a.split("+")), c: numbers(c) }; });

  /* What is made in a context: each has a number, and is found by it. */
  class WebGLObject { constructor(k) { if (k !== OWN) cannot(); } get label() { return this[GL]?.label ?? ""; } set label(v) { if (this[GL]) this[GL].label = text(v); } }
  const KINDS = ["Buffer", "Framebuffer", "Renderbuffer", "Texture", "Query", "Sampler", "TransformFeedback", "VertexArrayObject", "Shader", "Program", "Sync", "UniformLocation"].map((n) => { const name = `WebGL${n}`, c = { [name]: class extends WebGLObject { } }[name]; tag(c.prototype, name); return c; });
  const [BUFFER, FRAME, RENDER, TEXTURE, QUERY, SAMPLER, FEEDBACK, ARRAYS, SHADER, PROGRAM, SYNC, PLACE] = KINDS.keys();
  const wrap = (k, kind, id, about = {}) => { const o = new KINDS[kind](OWN); defineProperty(o, GL, { value: about }); defineProperty(o, ID, { value: id, writable: true, enumerable: false }); if (kind < PLACE) k.made[kind].set(id, o); return o; };
  const found = (k, kind, id) => (id ? k.made[kind].get(id) ?? null : null);
  const GONE = 0x7ffffff0, idOf = (o) => (o === null || o === undefined ? 0 : o[ID] ?? fail("parameter is not of the right type."));
  const drop = (k, kind, o) => { if (!o || o[ID] === GONE) return false; k.made[kind].delete(o[ID]); return true; };
  class WebGLActiveInfo { constructor(o, name, size, type) { if (o !== OWN) cannot(); defineProperties(this, { name: { value: name, enumerable: true }, size: { value: size, enumerable: true }, type: { value: type, enumerable: true } }); } }
  class WebGLShaderPrecisionFormat { constructor(o, l) { if (o !== OWN) cannot(); defineProperties(this, { rangeMin: { value: l[0], enumerable: true }, rangeMax: { value: l[1], enumerable: true }, precision: { value: l[2], enumerable: true } }); } }
  const info = (s) => { if (typeof s !== "string") return null; const [size, type, ...name] = s.split(" "); return new WebGLActiveInfo(OWN, name.join(" "), +size, +type); };

  const both = {}, only2 = {};
  /* Calls that only pass numbers on, by how many they take; `o` marks those
     that take things made in the context. */
  const pass = (to, l) => { for (const w of l.trim().split(/\s+/)) {
    const [name, shape, yes] = w.split(":"), n = op[name], o = shape.includes("o");
    if (yes) to[name] = function (a) { return a ? !!N.gl(this[GL].id, n, o ? idOf(a) : a) : false; };
    else if (o) { const [p, q, r, s] = [...shape].map((c) => c === "o"); to[name] = function (a, b, c, d, e) { return N.gl(this[GL].id, n, p ? idOf(a) : a, q ? idOf(b) : b, r ? idOf(c) : c, s ? idOf(d) : d, e); }; }
    else to[name] = shape.length < 4 ? function (a, b, c) { return N.gl(this[GL].id, n, a, b, c); } : shape.length < 7 ? function (a, b, c, d, e, f) { return N.gl(this[GL].id, n, a, b, c, d, e, f); } : function (a, b, c, d, e, f, g, h, i, j) { return N.gl(this[GL].id, n, a, b, c, d, e, f, g, h, i, j); };
  } };
  pass(both, "activeTexture:n attachShader:oo bindBuffer:no bindRenderbuffer:no bindTexture:no blendColor:nnnn blendEquation:n blendEquationSeparate:nn blendFunc:nn blendFuncSeparate:nnnn checkFramebufferStatus:n clear:n clearColor:nnnn clearDepth:n clearStencil:n colorMask:nnnn compileShader:o copyTexImage2D:nnnnnnnn copyTexSubImage2D:nnnnnnnn cullFace:n depthFunc:n depthMask:n depthRange:nn detachShader:oo disable:n disableVertexAttribArray:n drawArrays:nnn drawElements:nnnn enable:n enableVertexAttribArray:n finish:n flush:n framebufferTexture2D:nnnon frontFace:n generateMipmap:n hint:nn isBuffer:o:1 isEnabled:n:1 isFramebuffer:o:1 isProgram:o:1 isRenderbuffer:o:1 isShader:o:1 isTexture:o:1 lineWidth:n polygonOffset:nn sampleCoverage:nn scissor:nnnn stencilFunc:nnn stencilFuncSeparate:nnnn stencilMask:n stencilMaskSeparate:nn stencilOp:nnn stencilOpSeparate:nnnn texParameterf:nnn texParameteri:nnn useProgram:o validateProgram:o vertexAttrib1f:nn vertexAttrib2f:nnn vertexAttrib3f:nnnn vertexAttrib4f:nnnnn vertexAttribPointer:nnnnnn viewport:nnnn");
  pass(only2, "beginQuery:no beginTransformFeedback:n bindBufferBase:nno bindBufferRange:nnonn bindSampler:no bindTransformFeedback:no bindVertexArray:o blitFramebuffer:nnnnnnnnnn clearBufferfi:nnnn copyBufferSubData:nnnnn copyTexSubImage3D:nnnnnnnnn drawArraysInstanced:nnnn drawElementsInstanced:nnnnn drawRangeElements:nnnnnn endQuery:n endTransformFeedback:n framebufferTextureLayer:nnonn isQuery:o:1 isSampler:o:1 isTransformFeedback:o:1 isVertexArray:o:1 pauseTransformFeedback:n renderbufferStorageMultisample:nnnnn resumeTransformFeedback:n samplerParameterf:onn samplerParameteri:onn texStorage2D:nnnnn texStorage3D:nnnnnn uniformBlockBinding:onn vertexAttribDivisor:nn vertexAttribI4i:nnnnn vertexAttribI4ui:nnnnn vertexAttribIPointer:nnnnn");
  both.disable = ((n) => function (a) { N.gl(this[GL].id, n, a); })(op.disable);

  /* Numbers for a uniform go to its place; without one, nowhere. */
  const floats = (v) => (v instanceof Float32Array || Array.isArray(v) ? v : Float32Array.from(v)), part = (v, from = 0, n = 0) => (from || n ? v.slice(from, n ? from + n : undefined) : v);
  for (let i = 1; i < 5; i++) {
    for (const [t, to] of [["f", both], ["i", both], ["ui", only2]]) { const n = op[`uniform${i}${t}`]; to[`uniform${i}${t}`] = function (l, a, b, c, d) { if (l) N.gl(this[GL].id, n, l[ID], a, b, c, d); }; }
    both[`uniform${i}fv`] = function (l, v, from, n) { if (l) N.gl(this[GL].id, op.uniformf, i, l[ID], part(floats(v), from, n)); };
    both[`uniform${i}iv`] = function (l, v, from, n) { if (l) N.gl(this[GL].id, op.uniformi, i, l[ID], part(v instanceof Int32Array ? v : Int32Array.from(v), from, n)); };
    only2[`uniform${i}uiv`] = function (l, v, from, n) { if (l) N.gl(this[GL].id, op.uniformu, i, l[ID], part(v instanceof Uint32Array ? v : Uint32Array.from(v), from, n)); };
    both[`vertexAttrib${i}fv`] = function (at, v) { N.gl(this[GL].id, op[`vertexAttrib${i}f`], at, +v[0], +v[1], +v[2], +v[3]); };
    for (let j = 2; j < 5; j++) if (i > 1) (i === j ? both : only2)[`uniformMatrix${i === j ? i : `${i}x${j}`}fv`] = function (l, turn, v, from, n) { if (l) N.gl(this[GL].id, op.matrix, i, j, l[ID], turn, part(floats(v), from, n)); };
  }
  for (const t of ["i", "ui"]) only2[`vertexAttribI4${t}v`] = function (at, v) { N.gl(this[GL].id, op[`vertexAttribI4${t}`], at, v[0], v[1], v[2], v[3]); };

  /* What is made and dropped. */
  [["Buffer", both], ["Framebuffer", both], ["Renderbuffer", both], ["Texture", both], ["Query", only2], ["Sampler", only2], ["TransformFeedback", only2], ["VertexArray", only2]].forEach(([name, to], kind) => {
    to[`create${name}`] = function () { const k = this[GL], id = N.gl(k.id, op.make, kind); return id ? wrap(k, kind, id) : null; };
    to[`delete${name}`] = function (o) { const k = this[GL]; idOf(o); if (!drop(k, kind, o)) return; N.gl(k.id, op.remove, kind, o[ID]); if (kind === FRAME) k.frames = k.frames.map((f) => (f === o ? null : f)); o[ID] = GONE; };
  });
  const list = (l) => Object.freeze([...l]), bytes = (v) => (v instanceof ArrayBuffer || ArrayBuffer.isView(v) ? v : fail("The provided value is not of type '(ArrayBuffer or ArrayBufferView)'."));
  const some = (v, from = 0, n = 0) => { bytes(v); if (!from && !n) return v; const s = v.BYTES_PER_ELEMENT ?? 1; return new Uint8Array(v.buffer ?? v, (v.byteOffset ?? 0) + from * s, n ? n * s : v.byteLength - from * s); };
  const YES = new Set([0x0be2, 0x0b44, 0x0b71, 0x0bd0, 0x8037, 0x809e, 0x80a0, 0x80ab, 0x0c11, 0x0b90, 0x0b72, 0x8c89, 0x8e24, 0x8e23]), PART = new Set([0x0b73, 0x0b21, 0x8038, 0x2a00, 0x80aa, 0x84fd, 0x84ff]), PAIRS = { 0x846e: 2, 0x846d: 2, 0x8005: 4, 0x0c22: 4, 0x0b70: 2 }, FULL = { 0x0d3a: 2, 0x0c10: 4, 0x0ba2: 4 };
  const BOUND = { 0x8894: BUFFER, 0x8895: BUFFER, 0x8f36: BUFFER, 0x8f37: BUFFER, 0x88ed: BUFFER, 0x88ef: BUFFER, 0x8c8f: BUFFER, 0x8a28: BUFFER, 0x8ca7: RENDER, 0x8b8d: PROGRAM, 0x8069: TEXTURE, 0x8514: TEXTURE, 0x806a: TEXTURE, 0x8c1d: TEXTURE, 0x8919: SAMPLER, 0x8e25: FEEDBACK, 0x85b5: ARRAYS };
  const whole = (k, n) => N.gl(k.id, op.integers, n, 1)?.[0] ?? null;
  /* Where a uniform's numbers are, and of what kind they are. */
  const typeOf = (k, p, at) => {
    const about = p[GL]; if (!about.places) { const m = about.places = new Map(), n = N.gl(k.id, op.programNumber, p[ID], C1.ACTIVE_UNIFORMS); for (let i = 0; i < n; i++) { const u = info(N.gl(k.id, op.activeUniform, p[ID], i)); if (!u) continue; const base = u.name.replace(/\[0\]$/, ""); for (let j = 0; j < u.size; j++) { const id = N.gl(k.id, op.uniformLocation, p[ID], u.size > 1 || base !== u.name ? `${base}[${j}]` : base); if (id >= 0) m.set(id, u.type); } } }
    return about.places.get(at);
  };
  const shapeOf = (t) => {                                    // [0: fractions, 1: whole, 2: without a sign, 3: yes or no; how many]
    if (t === 0x1406) return [0, 1]; if (t >= 0x8b50 && t <= 0x8b52) return [0, t - 0x8b4e]; if (t === 0x1404) return [1, 1]; if (t >= 0x8b53 && t <= 0x8b55) return [1, t - 0x8b51]; if (t === 0x8b56) return [3, 1]; if (t >= 0x8b57 && t <= 0x8b59) return [3, t - 0x8b55];
    if (t >= 0x8b5a && t <= 0x8b5c) return [0, (t - 0x8b58) ** 2]; if (t === 0x1405) return [2, 1]; if (t >= 0x8dc6 && t <= 0x8dc8) return [2, t - 0x8dc4]; return { 0x8b65: [0, 6], 0x8b66: [0, 8], 0x8b67: [0, 6], 0x8b68: [0, 12], 0x8b69: [0, 8], 0x8b6a: [0, 12] }[t] ?? [1, 1];
  };
  /* A picture of the page in a texture. */
  const picture = (k, whole, v, n, w = 0, h = 0) => {
    const ready = v instanceof ImageBitmap ? (paper(v).plain ? 1 : 2) : 0, l = [...n.slice(0, 6), w, h, ...n.slice(6)]; let r;
    if (v instanceof ImageData) r = N.gl(k.id, PICTURE, whole, 0, 0, 0, v.width, v.height, ...l, v.data); else { const s = source(v); if (!s) return; r = N.gl(k.id, PICTURE, whole, ready, s.id[0], s.id[1], 0, 0, ...l, s.id[2]); }
    if (r === "secret") no("SecurityError", "The image element contains cross-origin data, and may not be loaded.");
  };
  const upload = (k, whole, n, v, from) => {                  // `n`: target, level, inside, x, y, z, w, h, d, format, type
    if (typeof v === "number") N.gl(k.id, whole ? op.texImage : op.texSubImage, ...n, 2, v);
    else if (v === null || v === undefined) N.gl(k.id, whole ? op.texImage : op.texSubImage, ...n, 0);
    else if (v instanceof ArrayBuffer || ArrayBuffer.isView(v)) N.gl(k.id, whole ? op.texImage : op.texSubImage, ...n, 1, 0, some(v, from));
    else picture(k, whole, v, [...n.slice(0, 6), ...n.slice(8)], n[6], n[7]);
  };
  const packed = (k, name, n, v, from, many) => { if (typeof v === "number") return; N.gl(k.id, op[name], ...n, some(v, from, many)); };
  const available = (k) => { const l = k.has; return known.filter((e) => e.when & (k.two ? 2 : 1) && (!e.needs.length || e.needs.some((a) => a.every((n) => l.has(n))))); };

  def(both, {
    getContextAttributes() { const k = this[GL]; return k.lost ? null : { ...k.attrs }; }, isContextLost() { return !!this[GL].lost; }, getSupportedExtensions() { const k = this[GL]; return k.lost ? null : available(k).map((e) => e.name); },
    getExtension(name) {
      const k = this[GL]; name = text(name).toLowerCase(); if (k.extra[name]) return k.extra[name]; const e = k.lost ? null : available(k).find((e) => e.name.toLowerCase() === name); if (!e) return null;
      const on = (n) => { if (k.has.has(n)) N.gl(k.id, op.extension, n); }; (e.needs.find((a) => a.every((n) => k.has.has(n))) ?? []).forEach(on); if (name === "oes_texture_float") on("GL_CHROMIUM_color_buffer_float_rgba"); if (name === "oes_texture_half_float") on("GL_EXT_color_buffer_half_float");
      return (k.extra[name] = Object.assign(tagged(e.name), e.c, methods(this, k)[e.name]));
    },
    getError() { const k = this[GL]; if (k.lost === 1) { k.lost = 2; return 0x9242; } return N.gl(k.id, op.getError) ?? 0; },
    bindFramebuffer(t, o) { const k = this[GL]; if (t !== 0x8ca8) k.frames[0] = o ?? null; if (t !== 0x8ca9) k.frames[1] = o ?? null; N.gl(k.id, op.bindFramebuffer, t, idOf(o)); },
    framebufferRenderbuffer(t, at, r, o) { const k = this[GL]; if (at === 0x821a && !k.checks && !k.two) { for (const a of [0x8d00, 0x8d20]) N.gl(k.id, op.framebufferRenderbuffer, t, a, r, idOf(o)); return; } N.gl(k.id, op.framebufferRenderbuffer, t, at, r, idOf(o)); },
    renderbufferStorage(t, f, w, h) { N.gl(this[GL].id, op.renderbufferStorage, t, f === 0x84f9 ? 0x88f0 : f, w, h); },
    pixelStorei(n, v) { const k = this[GL]; v = n === 0x9240 || n === 0x9241 ? +!!v : +v; k.store[n] = v; N.gl(k.id, op.pixelStorei, n, v); },
    createShader(t) { const k = this[GL], id = N.gl(k.id, op.createShader, t); return id ? wrap(k, SHADER, id, { source: "" }) : null; }, createProgram() { const k = this[GL], id = N.gl(k.id, op.createProgram); return id ? wrap(k, PROGRAM, id, { shaders: [] }) : null; },
    deleteShader(o) { if (idOf(o)) N.gl(this[GL].id, op.deleteShader, o[ID]); }, deleteProgram(o) { if (idOf(o)) N.gl(this[GL].id, op.deleteProgram, o[ID]); },
    attachShader(p, s) { const k = this[GL]; N.gl(k.id, op.attachShader, idOf(p), idOf(s)); if (!p[GL].shaders.includes(s)) p[GL].shaders.push(s); }, detachShader(p, s) { const k = this[GL]; N.gl(k.id, op.detachShader, idOf(p), idOf(s)); p[GL].shaders = p[GL].shaders.filter((x) => x !== s); }, getAttachedShaders(p) { return [...p[GL].shaders]; },
    linkProgram(p) { N.gl(this[GL].id, op.linkProgram, idOf(p)); p[GL].places = null; }, shaderSource(s, t) { s[GL].source = t = text(t); N.gl(this[GL].id, op.shaderSource, idOf(s), t); }, getShaderSource(s) { return s[GL].source; },
    getShaderInfoLog(s) { return N.gl(this[GL].id, op.shaderLog, idOf(s)) ?? ""; }, getProgramInfoLog(p) { return N.gl(this[GL].id, op.programLog, idOf(p)) ?? ""; },
    getShaderParameter(s, n) { const v = N.gl(this[GL].id, op.shaderNumber, idOf(s), n); return n === 0x8b4f ? v : !!(v ?? this[GL].lost); }, getProgramParameter(p, n) { const v = N.gl(this[GL].id, op.programNumber, idOf(p), n); return n === 0x8b80 || n === 0x8b82 || n === 0x8b83 || n === 0x91b1 ? !!(v ?? this[GL].lost) : v ?? null; },
    getActiveUniform(p, i) { return info(N.gl(this[GL].id, op.activeUniform, idOf(p), i)); }, getActiveAttrib(p, i) { return info(N.gl(this[GL].id, op.activeAttrib, idOf(p), i)); },
    getAttribLocation(p, n) { return N.gl(this[GL].id, op.attribLocation, idOf(p), text(n)) ?? -1; }, bindAttribLocation(p, i, n) { N.gl(this[GL].id, op.bindAttrib, idOf(p), i, text(n)); },
    getUniformLocation(p, n) { const k = this[GL], id = N.gl(k.id, op.uniformLocation, idOf(p), text(n)); return id === undefined || id < 0 ? null : wrap(k, PLACE, id); },
    getUniform(p, l) { const k = this[GL], [t, n] = shapeOf(typeOf(k, p, idOf(l))), v = N.gl(k.id, op.uniformValue, idOf(p), l[ID], t === 3 ? 1 : t, n); if (!v) return null; if (t === 3) return n === 1 ? !!v[0] : v.map(Boolean); return n === 1 ? v[0] : new [Float32Array, Int32Array, Uint32Array][t](v); },
    getVertexAttrib(i, n) { const k = this[GL], v = N.gl(k.id, op.attribValue, i, n); if (n === 0x8626) return new Float32Array(v ?? 4); if (n === 0x889f) return found(k, BUFFER, v); return n === 0x8622 || n === 0x886a || n === 0x88fd ? !!v : v ?? null; }, getVertexAttribOffset(i, n) { return N.gl(this[GL].id, op.attribOffset, i, n) ?? 0; },
    getParameter(n) {
      const k = this[GL]; if (k.lost) return null; if (YES.has(n)) return !!whole(k, n); if (n in BOUND) return found(k, BOUND[n], whole(k, n)); if (n in PAIRS) return new Float32Array(N.gl(k.id, op.floats, n, PAIRS[n])); if (n in FULL) return new Int32Array(N.gl(k.id, op.integers, n, FULL[n])); if (PART.has(n)) return N.gl(k.id, op.floats, n, 1)[0];
      switch (n) {
        case 0x1f00: case 0x1f01: return "PRISM"; case 0x9245: return N.gl(k.id, op.text, 0x1f00); case 0x9246: return N.gl(k.id, op.text, 0x1f01); case 0x1f02: return k.two ? "WebGL 2.0 (OpenGL ES 3.0 PRISM)" : "WebGL 1.0 (OpenGL ES 2.0 PRISM)"; case 0x8b8c: return k.two ? "WebGL GLSL ES 3.00 (OpenGL ES GLSL ES 3.0 PRISM)" : "WebGL GLSL ES 1.0 (OpenGL ES GLSL ES 1.0 PRISM)";
        case 0x0c23: return N.gl(k.id, op.integers, n, 4).map(Boolean); case 0x86a3: return new Uint32Array(N.gl(k.id, op.integers, n, whole(k, 0x86a2))); case 0x8ca6: return k.frames[0]; case 0x8caa: return k.frames[1]; case 0x9240: case 0x9241: return !!k.store[n]; case 0x9243: return k.store[n] ?? 0x9244; case 0x9247: return whole(k, 0x8b8b) ?? 64;
        case 0x0c02: case 0x8825: { const v = whole(k, n); return !k.frames[n === 0x0c02 ? 1 : 0] && v === 0x8ce0 ? 0x0405 : v; } case 0x91b0: return 0; case 0x9111: return 1e9;
      } return whole(k, n);
    },
    getShaderPrecisionFormat(s, p) { const v = N.gl(this[GL].id, op.precision, s, p); return v ? new WebGLShaderPrecisionFormat(OWN, v) : null; }, getBufferParameter(t, n) { return N.gl(this[GL].id, op.bufferNumber, t, n) ?? null; }, getRenderbufferParameter(t, n) { return N.gl(this[GL].id, op.renderbufferNumber, t, n) ?? null; }, getTexParameter(t, n) { const v = N.gl(this[GL].id, op.texNumber, t, n); return n === 0x912f ? !!v : v ?? null; },
    getFramebufferAttachmentParameter(t, at, n) { const k = this[GL], get = (n) => N.gl(k.id, op.attachmentNumber, t, at, n), own = !k.frames[t === 0x8ca8 ? 1 : 0]; if (own && n === 0x8cd0) return 0x8218; const v = get(n) ?? null; return n === 0x8cd1 ? found(k, get(0x8cd0) === 0x1702 ? TEXTURE : RENDER, v) : v; },
    bufferData(t, v, use, from, n) { const k = this[GL]; if (typeof v === "number") N.gl(k.id, op.bufferData, t, v, use); else if (v !== null && v !== undefined) N.gl(k.id, op.bufferData, t, -1, use, some(v, from, n)); }, bufferSubData(t, at, v, from, n) { if (v !== null && v !== undefined) N.gl(this[GL].id, op.bufferSubData, t, at, some(v, from, n)); },
    texImage2D(t, level, inside, a, b, c, d, e, v, from) { const k = this[GL]; if (arguments.length < 7) picture(k, 1, c ?? fail("parameter 6 is not of type 'ImageData'."), [t, level, inside, 0, 0, 0, 0, a, b]); else upload(k, 1, [t, level, inside, 0, 0, 0, a, b, 0, d, e], v, from); },
    texSubImage2D(t, level, x, y, a, b, c, d, v, from) { const k = this[GL]; if (arguments.length < 8) picture(k, 0, c ?? fail("parameter 7 is not of type 'ImageData'."), [t, level, 0, x, y, 0, 0, a, b]); else upload(k, 0, [t, level, 0, x, y, 0, a, b, 0, c, d], v, from); },
    compressedTexImage2D(t, level, f, w, h, border, v, from, n) { packed(this[GL], "packedImage", [t, level, f, w, h, 0], v, from, n); }, compressedTexSubImage2D(t, level, x, y, w, h, f, v, from, n) { packed(this[GL], "packedSubImage", [t, level, x, y, 0, w, h, 0, f], v, from, n); },
    readPixels(x, y, w, h, f, t, v, from = 0) { const k = this[GL]; if (typeof v === "number") { N.gl(k.id, op.readPixelsTo, x, y, w, h, f, t, v); return; } if (v === null || v === undefined) return; const r = N.gl(k.id, op.readPixels, x, y, w, h, f, t); if (!r) return; const to = some(v, from), n = to.byteLength; new Uint8Array(to.buffer, to.byteOffset, n).set(new Uint8Array(r, 0, Math.min(r.byteLength, n))); },
  });
  def(only2, {
    texImage3D(t, level, inside, w, h, d, border, f, k, v, from) { upload(this[GL], 1, [t, level, inside, 0, 0, 0, w, h, d, f, k], v, from); }, texSubImage3D(t, level, x, y, z, w, h, d, f, k, v, from) { upload(this[GL], 0, [t, level, 0, x, y, z, w, h, d, f, k], v, from); },
    compressedTexImage3D(t, level, f, w, h, d, border, v, from, n) { packed(this[GL], "packedImage", [t, level, f, w, h, d], v, from, n); }, compressedTexSubImage3D(t, level, x, y, z, w, h, d, f, v, from, n) { packed(this[GL], "packedSubImage", [t, level, x, y, z, w, h, d, f], v, from, n); },
    getBufferSubData(t, at, v, from, n) { const to = some(v, from, n), r = N.gl(this[GL].id, op.bufferRead, t, at, to.byteLength); if (r) new Uint8Array(to.buffer ?? to, to.byteOffset ?? 0, to.byteLength).set(new Uint8Array(r)); },
    drawBuffers(l) { N.gl(this[GL].id, op.drawBuffers, ...l); }, readBuffer(b) { N.gl(this[GL].id, op.readBuffer, b); }, invalidateFramebuffer(t, l) { N.gl(this[GL].id, op.invalidate, t, ...l); }, invalidateSubFramebuffer() { },
    clearBufferfv(b, i, v, from) { N.gl(this[GL].id, op.clearBufferf, b, i, part(floats(v), from)); }, clearBufferiv(b, i, v, from) { N.gl(this[GL].id, op.clearBufferi, b, i, part(Int32Array.from(v), from)); }, clearBufferuiv(b, i, v, from) { N.gl(this[GL].id, op.clearBufferu, b, i, part(Uint32Array.from(v), from)); },
    getFragDataLocation(p, n) { return N.gl(this[GL].id, op.fragLocation, idOf(p), text(n)) ?? -1; }, transformFeedbackVaryings(p, l, m) { N.gl(this[GL].id, op.varyings, idOf(p), m, [...l].join("\n")); }, getTransformFeedbackVarying(p, i) { return info(N.gl(this[GL].id, op.varying, idOf(p), i)); },
    getUniformIndices(p, l) { return N.gl(this[GL].id, op.uniformIndices, idOf(p), [...l].join("\n")) ?? null; }, getActiveUniforms(p, l, n) { const v = N.gl(this[GL].id, op.activeUniforms, idOf(p), n, Uint32Array.from(l)); return n === 0x8a3e ? v?.map(Boolean) : v ?? null; },
    getUniformBlockIndex(p, n) { return N.gl(this[GL].id, op.blockIndex, idOf(p), text(n)) ?? 0xffffffff; }, getActiveUniformBlockName(p, i) { return N.gl(this[GL].id, op.blockName, idOf(p), i) || null; }, getActiveUniformBlockParameter(p, i, n) { const v = N.gl(this[GL].id, op.blockNumbers, idOf(p), i, n); return !v ? null : n === 0x8a43 ? new Uint32Array(v) : n === 0x8a44 || n === 0x8a46 ? !!v[0] : v[0]; },
    getQuery(t, n) { const k = this[GL]; return found(k, QUERY, N.gl(k.id, op.queryNumber, t, n)); }, getQueryParameter(o, n) { const v = N.gl(this[GL].id, op.queryResult, idOf(o), n); return n === 0x8867 ? !!v : v ?? null; }, getSamplerParameter(o, n) { return N.gl(this[GL].id, op.samplerNumber, idOf(o), n) ?? null; },
    fenceSync() { const k = this[GL], id = N.gl(k.id, op.fenceSync); return id ? wrap(k, SYNC, id) : null; }, isSync(o) { return !!o && o[ID] !== GONE; }, deleteSync(o) { const k = this[GL]; if (drop(k, SYNC, o)) { N.gl(k.id, op.deleteSync, o[ID]); o[ID] = GONE; } }, clientWaitSync(o, f, t) { return N.gl(this[GL].id, op.clientWait, idOf(o), f, t) ?? 0x911d; }, waitSync() { }, getSyncParameter(o, n) { return N.gl(this[GL].id, op.syncNumber, idOf(o), n) ?? null; },
    getIndexedParameter(n, i) { const k = this[GL], v = N.gl(k.id, op.indexed, n, i); return n === 0x8a28 || n === 0x8c8f ? found(k, BUFFER, v) : v ?? null; }, getInternalformatParameter(t, f, n) { const v = N.gl(this[GL].id, op.internalNumbers, t, f, n); return v && new Int32Array(v); },
  });

  const tagged = (name) => { const o = {}; tag(o, name); return o; };
  const methods = (gl, k) => { const as = (names) => Object.fromEntries(names.map(([to, from]) => [to, (...a) => apply(only2[from], gl, a)])), each = (n, f) => { for (let i = 0; i < n; i++) f(i); }; return {
    ANGLE_instanced_arrays: as([["drawArraysInstancedANGLE", "drawArraysInstanced"], ["drawElementsInstancedANGLE", "drawElementsInstanced"], ["vertexAttribDivisorANGLE", "vertexAttribDivisor"]]), OES_vertex_array_object: as([["createVertexArrayOES", "createVertexArray"], ["deleteVertexArrayOES", "deleteVertexArray"], ["isVertexArrayOES", "isVertexArray"], ["bindVertexArrayOES", "bindVertexArray"]]), WEBGL_draw_buffers: as([["drawBuffersWEBGL", "drawBuffers"]]),
    WEBGL_lose_context: { loseContext() { lose(k); }, restoreContext() { } }, WEBGL_compressed_texture_astc: { getSupportedProfiles: () => ["ldr"] },
    WEBGL_multi_draw: {
      multiDrawArraysWEBGL(m, a, i, b, j, n) { each(n, (x) => gl.drawArrays(m, a[i + x], b[j + x])); }, multiDrawElementsWEBGL(m, a, i, t, b, j, n) { each(n, (x) => gl.drawElements(m, a[i + x], t, b[j + x])); },
      multiDrawArraysInstancedWEBGL(m, a, i, b, j, c, l, n) { each(n, (x) => apply(only2.drawArraysInstanced, gl, [m, a[i + x], b[j + x], c[l + x]])); }, multiDrawElementsInstancedWEBGL(m, a, i, t, b, j, c, l, n) { each(n, (x) => apply(only2.drawElementsInstanced, gl, [m, a[i + x], t, b[j + x], c[l + x]])); },
    },
  }; };
  const WebGLContextEvent = class WebGLContextEvent extends Event { constructor(t, o) { super(t, o); getter(this, "statusMessage", () => text(o?.statusMessage ?? "")); } };
  const alive = [], lose = (k) => { if (k.lost) return; k.lost = 1; alive.splice(alive.indexOf(k), 1); N.work("glfree", text(k.id)); soon(() => k.el.dispatchEvent(new WebGLContextEvent("webglcontextlost", { cancelable: true, statusMessage: "" }))); };

  const kind = (name, own, c) => { const X = { [name]: class { constructor(o, k) { if (o !== OWN) cannot(); defineProperty(this, GL, { value: k }); } get canvas() { return this[GL].el; } get drawingBufferWidth() { return this[GL].p.w; } get drawingBufferHeight() { return this[GL].p.h; } get drawingBufferColorSpace() { return "srgb"; } set drawingBufferColorSpace(v) { } get unpackColorSpace() { return "srgb"; } set unpackColorSpace(v) { } } }[name]; for (const o of own) def(X.prototype, o); for (const o of c) for (const n in o) for (const to of [X, X.prototype]) defineProperty(to, n, { value: o[n], enumerable: true }); tag(X.prototype, name); return X; };
  const One = kind("WebGLRenderingContext", [both], [C1]), Two = kind("WebGL2RenderingContext", [both, only2], [C1, C2]);
  const classes = { WebGLRenderingContext: One, WebGL2RenderingContext: Two, WebGLObject, WebGLActiveInfo, WebGLShaderPrecisionFormat, WebGLContextEvent }; for (const c of KINDS) classes[c.name] = c;
  const context = (el, p, two, o) => {
    const { alpha = true, depth = true, stencil = false, antialias = true, premultipliedAlpha = true, preserveDrawingBuffer = false, powerPreference = "default" } = isObj(o) ? o : {}, attrs = { alpha: !!alpha, antialias: !!antialias, depth: !!depth, desynchronized: false, failIfMajorPerformanceCaveat: false, powerPreference, premultipliedAlpha: !!premultipliedAlpha, preserveDrawingBuffer: !!preserveDrawingBuffer, stencil: !!stencil, xrCompatible: false };
    const make = () => N.work("gl", `${p.id} ${p.w} ${p.h} ${[two, alpha, depth, stencil, antialias, premultipliedAlpha, preserveDrawingBuffer].reduce((n, b, i) => n | (b ? 1 << i : 0), 0)}`); let r = make(); if (r?.[0] === "full" && alive.length) { lose(alive[0]); r = make(); } if (!r || r[0]) return null;
    const k = { id: p.id, p, el, two, attrs, made: KINDS.map(() => new Map()), frames: [null, null], store: {}, extra: {}, lost: 0 }, l = N.gl(p.id, op.facts).split("\n"); k.checks = l[0].endsWith("1"); k.has = new Set(l[1].split(" ")); alive.push(k); p.gl = k; return new (two ? Two : One)(OWN, k);
  };
  return { classes, context };
};
const contextGL = (el, p, kind, o) => { if (!N.work("glnames", "0")) return null; const two = kind === "webgl2"; if (p.glass) return p.gl.two === two ? p.glass : null; return p.context ? null : (p.glass = webgl().context(el, p, two, o)); };
for (const n of "WebGLRenderingContext WebGL2RenderingContext WebGLObject WebGLActiveInfo WebGLShaderPrecisionFormat WebGLContextEvent WebGLBuffer WebGLFramebuffer WebGLRenderbuffer WebGLTexture WebGLQuery WebGLSampler WebGLTransformFeedback WebGLVertexArrayObject WebGLShader WebGLProgram WebGLSync WebGLUniformLocation".split(" "))
  defineProperty(window, n, { configurable: true, get() { const v = webgl().classes[n]; make(n, v); return v; }, set(v) { make(n, v); } });

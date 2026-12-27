// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! One WebGL context: the calls that are more than their numbers, and the
//! framebuffer that is the canvas.

use crate::Reply;
use crate::calls::{Functions, SIMPLE, Simple};
use crate::egl::{Context, turn};
use crate::pixels::{self, Layout};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};

const FRAMEBUFFER: u32 = 0x8D40;
const READ: u32 = 0x8CA8;
const DRAW: u32 = 0x8CA9;
const RENDERBUFFER: u32 = 0x8D41;
const COLOR: u32 = 0x8CE0;
const BACK: u32 = 0x0405;
const UNPACK: u32 = 0x88EC;
const PACK: u32 = 0x88EB;
const RGBA: u32 = 0x1908;
const BYTE: u32 = 0x1401;

const BAD_ENUM: u32 = 0x0500;
const BAD_VALUE: u32 = 0x0501;
const BAD_OPERATION: u32 = 0x0502;

/// What a page asked for when it made the context.
#[derive(Clone, Copy, Debug)]
pub struct Wishes {
    /// WebGL 2.
    pub two: bool,
    pub alpha: bool,
    pub depth: bool,
    pub stencil: bool,
    pub smooth: bool,
    /// The colors are multiplied by the alpha.
    pub multiplied: bool,
    /// What was drawn stays when the next picture is begun.
    pub stays: bool,
}

/// The framebuffer that is the canvas.
#[derive(Default)]
struct Canvas {
    size: [i32; 2],
    frame: u32,
    color: u32,
    depth: u32,
    /// Where a smooth one is put together, to be read.
    flat: u32,
    flat_color: u32,
}

/// A WebGL context.
pub struct Gl {
    context: Context,
    f: Functions,
    wishes: Wishes,
    canvas: Canvas,
    /// The framebuffers bound to draw on and to read from; 0 is the canvas.
    bound: [u32; 2],
    unpack: Layout,
    flip: bool,
    multiply: bool,
    /// Errors found here, for `getError`.
    wrong: Option<u32>,
    /// Something was drawn on the canvas since it was shown.
    fresh: bool,
    /// It was shown, and is to be empty before it is drawn on again.
    shown: bool,
    syncs: HashMap<u32, *mut c_void>,
    last_sync: u32,
}

macro_rules! special {
    ($($name:ident)*) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy)]
        #[repr(u32)]
        enum Special { $($name,)* }
        const SPECIAL: &[&str] = &[$(stringify!($name)),*];
    };
}

special! {
    getError bindFramebuffer drawBuffers readBuffer pixelStorei shaderSource shaderLog programLog
    shaderNumber programNumber activeUniform activeAttrib varying varyings attribLocation
    uniformLocation fragLocation bindAttrib uniformValue attribValue attribOffset integers floats
    text extension make remove bufferData bufferSubData bufferRead texImage texSubImage packedImage
    packedSubImage readPixels readPixelsTo uniformf uniformi uniformu matrix precision
    renderbufferNumber texNumber attachmentNumber bufferNumber clearBufferf clearBufferi
    clearBufferu uniformIndices activeUniforms blockIndex blockNumbers blockName queryNumber
    queryResult samplerNumber fenceSync deleteSync clientWait syncNumber invalidate indexed
    internalNumbers facts
}

/// The names of all calls. The number of each is its place.
pub fn names() -> impl Iterator<Item = &'static str> {
    SIMPLE.iter().chain(SPECIAL).copied()
}

/// Calls a function if the system has it.
macro_rules! gl {
    ($self:ident.$f:ident($($a:expr),*)) => {{
        let f = $self.f.$f?;
        // SAFETY: the lists and places given are as large as the function's
        // description says.
        unsafe { f($($a),*) }
    }};
}

fn words(at: &[c_char]) -> String {
    let bytes: Vec<u8> = at
        .iter()
        .map(|&c| c as u8)
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn numbers<T: Copy + Into<f64>>(all: &[T]) -> Reply {
    Reply::Numbers(all.iter().map(|&n| n.into()).collect())
}

/// Bytes as numbers of four. What a page gives need not start at a place
/// where such numbers may be.
fn four<T>(data: &[u8], read: fn([u8; 4]) -> T) -> Vec<T> {
    data.as_chunks::<4>().0.iter().map(|&b| read(b)).collect()
}

impl Gl {
    /// Makes one for a canvas of this size. `None` if the system has none.
    pub fn new(size: [u32; 2], wishes: Wishes) -> Option<Gl> {
        let _turn = turn();
        let context = Context::new(wishes.two)?;
        let find = |name: &str| {
            let suffixes = ["ANGLE", "OES", "EXT"].map(|s| context.find(&format!("{name}{s}")));
            let own = context.find(name);
            let mut other = suffixes.into_iter().filter(|p| !p.is_null());
            // With version 2 of OpenGL ES, what it lacks is there under
            // another name, if at all.
            let new = NEW.contains(&name);
            match other.next() {
                Some(other) if own.is_null() || new && !wishes.two => other,
                _ => own,
            }
        };
        let f = Functions::load(&find);
        let mut gl = Gl {
            context,
            f,
            wishes,
            canvas: Canvas::default(),
            bound: [0; 2],
            unpack: Layout::default(),
            flip: false,
            multiply: false,
            wrong: None,
            fresh: true,
            shown: false,
            syncs: HashMap::new(),
            last_sync: 0,
        };
        if gl.context.checks() {
            // What the canvas itself is made with.
            for name in [
                "GL_OES_rgb8_rgba8",
                "GL_OES_packed_depth_stencil",
                "GL_ANGLE_framebuffer_multisample",
                "GL_ANGLE_framebuffer_blit",
            ] {
                gl.request(name);
            }
        }
        gl.resize(size)?;
        // The context believes its canvas to be the tiny surface it has.
        let [w, h] = gl.canvas.size.map(f64::from);
        for set in [Simple::viewport, Simple::scissor] {
            gl.f.simple(set as u32, &[0.0, 0.0, w, h]);
        }
        while gl.error_now() != 0 {}
        Some(gl)
    }

    fn request(&self, name: &str) -> Option<()> {
        let name = CString::new(name).ok()?;
        gl!(self.request(name.as_ptr()));
        Some(())
    }

    fn integer<const N: usize>(&self, name: u32) -> Option<[i32; N]> {
        // Room for more than any of them gives.
        let mut out = [0; 512];
        gl!(self.integers(name, out.as_mut_ptr()));
        let mut some = [0; N];
        some.copy_from_slice(&out[..N]);
        Some(some)
    }

    pub fn size(&self) -> [u32; 2] {
        self.canvas.size.map(|n| n as u32)
    }

    pub fn wishes(&self) -> Wishes {
        self.wishes
    }

    /// Gives the canvas another size, and empties it.
    pub fn resize(&mut self, size: [u32; 2]) -> Option<()> {
        let _turn = turn();
        self.context.make_current().then_some(())?;
        let [most] = self.integer(0x84E8)?;
        let [w, h] = size.map(|n| (n as i32).clamp(1, most.max(1)));
        let [buffer] = self.integer(0x8CA7)?;
        self.drop_canvas();
        let mut names = [0; 3];
        gl!(self.gen_renderbuffers(3, names.as_mut_ptr()));
        let mut frames = [0; 2];
        gl!(self.gen_framebuffers(2, frames.as_mut_ptr()));
        let [color, depth, flat_color] = names;
        self.canvas = Canvas {
            size: [w, h],
            frame: frames[0],
            color,
            depth,
            flat: 0,
            flat_color,
        };
        let samples = match self.wishes.smooth
            && self.f.renderbufferStorageMultisample.is_some()
            && self.f.blitFramebuffer.is_some()
        {
            true => self.integer::<1>(0x8D57)?[0].min(4),
            false => 0,
        };
        let kinds: &[u32] = if self.wishes.alpha {
            &[0x8058, 0x8056]
        } else {
            &[0x8051, 0x8D62]
        };
        let made = [samples, 0]
            .into_iter()
            .any(|samples| kinds.iter().any(|&kind| self.hang(samples, kind).is_some()));
        if !made {
            self.drop_canvas();
            return None;
        }
        if self.canvas.flat != 0 {
            self.canvas.flat = frames[1];
        } else {
            gl!(self.delete_framebuffers(1, &frames[1]));
        }
        self.empty();
        self.bind_again();
        if let Some(f) = self.f.bindRenderbuffer {
            // SAFETY: it takes two numbers.
            unsafe { f(RENDERBUFFER, buffer as u32) }
        }
        self.fresh = true;
        self.shown = false;
        Some(())
    }

    fn error_now(&self) -> u32 {
        // SAFETY: it takes nothing.
        self.f.error.map_or(0, |f| unsafe { f() })
    }

    /// Hangs the canvas's buffers on its framebuffer. `None` if it cannot be
    /// drawn on then.
    fn hang(&mut self, samples: i32, kind: u32) -> Option<()> {
        let Canvas {
            size: [w, h],
            frame,
            color,
            depth,
            flat_color,
            ..
        } = self.canvas;
        while self.error_now() != 0 {}
        // SAFETY: these take numbers only.
        unsafe {
            let (bind, keep) = (self.f.bindRenderbuffer?, self.f.renderbufferStorage?);
            let attach = self.f.framebufferRenderbuffer?;
            let store = |name: u32, kind: u32, samples: i32| {
                bind(RENDERBUFFER, name);
                match self.f.renderbufferStorageMultisample {
                    Some(f) if samples > 0 => f(RENDERBUFFER, samples, kind, w, h),
                    _ => keep(RENDERBUFFER, kind, w, h),
                }
            };
            let target = |name: u32| gl_bind(&self.f, FRAMEBUFFER, name);
            if samples > 0 {
                // Its number is put in place once it is known to work.
                store(flat_color, kind, 0);
            }
            target(frame);
            store(color, kind, samples);
            attach(FRAMEBUFFER, COLOR, RENDERBUFFER, color);
            for at in [0x8D00, 0x8D20] {
                attach(FRAMEBUFFER, at, RENDERBUFFER, 0);
            }
            if self.wishes.depth || self.wishes.stencil {
                store(depth, 0x88F0, samples);
                if self.wishes.depth {
                    attach(FRAMEBUFFER, 0x8D00, RENDERBUFFER, depth);
                }
                if self.wishes.stencil {
                    attach(FRAMEBUFFER, 0x8D20, RENDERBUFFER, depth);
                }
            }
            let whole = self.f.checkFramebufferStatus?;
            if self.error_now() != 0 || whole(FRAMEBUFFER) != 0x8CD5 {
                return None;
            }
        }
        self.canvas.flat = u32::from(samples > 0);
        Some(())
    }

    fn drop_canvas(&mut self) {
        let c = std::mem::take(&mut self.canvas);
        // SAFETY: the lists are as long as said, and 0 is passed over.
        unsafe {
            if let Some(f) = self.f.delete_framebuffers {
                f(2, [c.frame, c.flat].as_ptr());
            }
            if let Some(f) = self.f.delete_renderbuffers {
                f(3, [c.color, c.depth, c.flat_color].as_ptr());
            }
        }
    }

    /// Binds what the page has bound.
    fn bind_again(&self) {
        let own = |n: u32| if n == 0 { self.canvas.frame } else { n };
        let [draw, read] = self.bound.map(own);
        if draw == read {
            gl_bind(&self.f, FRAMEBUFFER, draw);
        } else {
            gl_bind(&self.f, DRAW, draw);
            gl_bind(&self.f, READ, read);
        }
    }

    /// Empties the canvas, whatever the page has set. Its framebuffer is
    /// bound then.
    fn empty(&self) -> Option<()> {
        gl_bind(&self.f, FRAMEBUFFER, self.canvas.frame);
        let mut color = [0.0f32; 4];
        gl!(self.floats(0x0C22, color.as_mut_ptr()));
        let mut depth = [0.0f32; 2];
        gl!(self.floats(0x0B73, depth.as_mut_ptr()));
        let [stencil] = self.integer(0x0B91)?;
        let mask = self.integer::<4>(0x0C23)?.map(|n| u8::from(n != 0));
        let [depths] = self.integer(0x0B72)?;
        let [front] = self.integer::<1>(0x0B98)?;
        let [behind] = self.integer::<1>(0x8CA5)?;
        // SAFETY: these take numbers only.
        unsafe {
            let (on, off, is) = (self.f.enable?, self.f.disable?, self.f.isEnabled?);
            let cut = is(0x0C11) != 0;
            let nothing = self.wishes.two && is(0x8C89) != 0;
            off(0x0C11);
            if nothing {
                off(0x8C89);
            }
            let (to, masked) = (self.f.clearColor?, self.f.colorMask?);
            to(0.0, 0.0, 0.0, 0.0);
            masked(1, 1, 1, 1);
            self.f.clearDepth?(1.0);
            self.f.depthMask?(1);
            self.f.clearStencil?(0);
            self.f.stencilMask?(!0);
            self.f.clear?(0x4000 | 0x100 | 0x400);
            to(color[0], color[1], color[2], color[3]);
            masked(mask[0], mask[1], mask[2], mask[3]);
            self.f.clearDepth?(depth[0]);
            self.f.depthMask?(u8::from(depths != 0));
            self.f.clearStencil?(stencil);
            self.f.stencilMaskSeparate?(0x0404, front as u32);
            self.f.stencilMaskSeparate?(0x0405, behind as u32);
            if cut {
                on(0x0C11);
            }
            if nothing {
                on(0x8C89);
            }
        }
        Some(())
    }

    /// Before something is drawn on the canvas or read from it.
    fn begin(&mut self) {
        if self.shown {
            self.shown = false;
            if !self.wishes.stays {
                self.empty();
                self.bind_again();
            }
        }
    }

    /// Puts a smooth canvas together where it can be read, and binds that
    /// to read from.
    fn flatten(&self) -> Option<()> {
        let c = &self.canvas;
        if c.flat == 0 {
            gl_bind(&self.f, FRAMEBUFFER, c.frame);
            return Some(());
        }
        // SAFETY: these take numbers only.
        unsafe {
            gl_bind(&self.f, DRAW, c.flat);
            self.f.framebufferRenderbuffer?(DRAW, COLOR, RENDERBUFFER, c.flat_color);
            gl_bind(&self.f, READ, c.frame);
            let (is, on, off) = (self.f.isEnabled?, self.f.enable?, self.f.disable?);
            let cut = is(0x0C11) != 0;
            off(0x0C11);
            let ([w, h], blit) = (c.size, self.f.blitFramebuffer?);
            blit(0, 0, w, h, 0, 0, w, h, 0x4000, 0x2600);
            if cut {
                on(0x0C11);
            }
            gl_bind(&self.f, READ, c.flat);
        }
        Some(())
    }

    /// Does `f` with what is bound to read from ready for it.
    fn reading<T>(&mut self, f: impl FnOnce(&mut Gl) -> T) -> T {
        self.begin();
        let own = self.bound[1] == 0 && self.canvas.flat != 0;
        if own {
            self.flatten();
        }
        let done = f(self);
        if own {
            self.bind_again();
        }
        done
    }

    /// Something was drawn since [`Gl::shown`] was called.
    pub fn is_fresh(&self) -> bool {
        self.fresh
    }

    /// The canvas goes on the screen: what is drawn next begins anew.
    pub fn presented(&mut self) {
        self.shown = true;
    }

    /// Whether the colors are taken as multiplied by the alpha.
    pub fn is_multiplied(&self) -> bool {
        self.wishes.alpha && self.wishes.multiplied
    }

    /// What is on the canvas, if that changed: red, green, blue and alpha,
    /// from the top.
    pub fn shown(&mut self) -> Option<Vec<u8>> {
        let _turn = turn();
        if !std::mem::take(&mut self.fresh) || !self.context.make_current() {
            return None;
        }
        self.flatten()?;
        let [w, h] = self.canvas.size;
        let row = w as usize * 4;
        let mut pixels = vec![0u8; row * h as usize];
        let mut kept = Vec::new();
        if self.wishes.two {
            let [buffer] = self.integer::<1>(0x88ED)?;
            // SAFETY: it takes numbers only.
            unsafe { self.f.bindBuffer?(PACK, 0) };
            for name in [0x0D02, 0x0D03, 0x0D04] {
                kept.push((name, self.integer::<1>(name)?[0]));
                gl!(self.pixel_store(name, 0));
            }
            let at = pixels.as_mut_ptr().cast();
            gl!(self.read_pixels(0, 0, w, h, RGBA, BYTE, at));
            // SAFETY: as above.
            unsafe { self.f.bindBuffer?(PACK, buffer as u32) };
        } else {
            gl!(self.read_pixels(0, 0, w, h, RGBA, BYTE, pixels.as_mut_ptr().cast()));
        }
        for (name, n) in kept {
            gl!(self.pixel_store(name, n));
        }
        self.bind_again();
        // OpenGL's first row is the last.
        let (mut top, mut end) = (0, h as usize);
        while top + 1 < end {
            end -= 1;
            let (a, b) = pixels.split_at_mut(end * row);
            a[top * row..][..row].swap_with_slice(&mut b[..row]);
            top += 1;
        }
        Some(pixels)
    }

    fn fail(&mut self, error: u32) -> Option<Reply> {
        self.wrong.get_or_insert(error);
        Some(Reply::Nothing)
    }

    /// Calls the one with this number. What it lacks is as if it did nothing.
    pub fn call(&mut self, op: u32, n: &[f64], text: &str, data: &[u8]) -> Reply {
        let _turn = turn();
        if !self.context.make_current() {
            return Reply::Nothing;
        }
        let first = Simple::clear as u32;
        let done = match op {
            _ if op < first => self.f.simple(op, n),
            _ if op < Simple::Count as u32 => self.draw(op, n),
            _ => self.special(op, n, text, data),
        };
        done.unwrap_or(Reply::Nothing)
    }

    /// Those that draw on what is bound, or read from it.
    fn draw(&mut self, op: u32, n: &[f64]) -> Option<Reply> {
        let copies = |x: u32| {
            x == Simple::copyTexImage2D as u32
                || x == Simple::copyTexSubImage2D as u32
                || x == Simple::copyTexSubImage3D as u32
        };
        if copies(op) {
            return self.reading(|gl| gl.f.simple(op, n));
        }
        if op == Simple::vertexAttribPointer as u32 || op == Simple::vertexAttribIPointer as u32 {
            // Without a buffer the place would be one in our own memory.
            if !self.context.checks() && self.integer::<1>(0x8894)? == [0] {
                return self.fail(BAD_OPERATION);
            }
            return self.f.simple(op, n);
        }
        let hangs = [
            Simple::framebufferRenderbuffer,
            Simple::framebufferTexture2D,
            Simple::framebufferTextureLayer,
        ];
        if hangs.iter().any(|&h| h as u32 == op) {
            // Not on the canvas itself.
            let reads = n.first() == Some(&f64::from(READ));
            return match self.bound[usize::from(reads)] {
                0 => self.fail(BAD_OPERATION),
                _ => self.f.simple(op, n),
            };
        }
        if !self.context.checks() && !self.may_draw(op) {
            return self.fail(BAD_OPERATION);
        }
        if op == Simple::blitFramebuffer as u32 && self.bound[1] == 0 {
            self.begin();
        }
        if self.bound[0] == 0 {
            self.begin();
            self.fresh = true;
        }
        self.f.simple(op, n)
    }

    /// Whether all that a drawing reads is in buffers.
    fn may_draw(&self, op: u32) -> bool {
        let is = |s: Simple| op == s as u32;
        if is(Simple::clear) || is(Simple::clearBufferfi) || is(Simple::blitFramebuffer) {
            return true;
        }
        let lists = is(Simple::drawElements)
            || is(Simple::drawElementsInstanced)
            || is(Simple::drawRangeElements);
        let number = |name| self.integer::<1>(name).map_or(0, |n| n[0]);
        if lists && number(0x8895) == 0 {
            return false;
        }
        let Some(f) = self.f.attrib_iv else {
            return false;
        };
        (0..number(0x8869).min(64) as u32).all(|i| {
            let (mut on, mut buffer) = ([0; 4], [0; 4]);
            // SAFETY: each gives one number.
            unsafe {
                f(i, 0x8622, on.as_mut_ptr());
                f(i, 0x889F, buffer.as_mut_ptr());
            }
            on[0] == 0 || buffer[0] != 0
        })
    }

    fn special(&mut self, op: u32, n: &[f64], text: &str, data: &[u8]) -> Option<Reply> {
        let int = |i: usize| n.get(i).copied().unwrap_or(0.0) as i64 as i32;
        let name = |i: usize| int(i) as u32;
        let op = op - Simple::Count as u32;
        let is = |s: Special| op == s as u32;
        let own = || CString::new(text).ok();
        if is(Special::getError) {
            let real = self.error_now();
            return Some(Reply::Number(self.wrong.take().unwrap_or(real).into()));
        }
        if is(Special::bindFramebuffer) {
            let frame = name(1);
            match name(0) {
                FRAMEBUFFER => self.bound = [frame; 2],
                DRAW => self.bound[0] = frame,
                READ => self.bound[1] = frame,
                _ => return self.fail(BAD_ENUM),
            }
            self.bind_again();
            return Some(Reply::Nothing);
        }
        if is(Special::drawBuffers) {
            let mut all: Vec<u32> = n.iter().map(|&n| n as u32).collect();
            if self.bound[0] == 0 {
                if all != [BACK] && all != [0] {
                    return self.fail(BAD_OPERATION);
                }
                all.iter_mut()
                    .filter(|b| **b == BACK)
                    .for_each(|b| *b = COLOR);
            }
            gl!(self.draw_buffers(all.len() as i32, all.as_ptr()));
        } else if is(Special::readBuffer) {
            let which = if self.bound[1] == 0 && name(0) == BACK {
                COLOR
            } else {
                name(0)
            };
            gl!(self.read_buffer(which));
        } else if is(Special::pixelStorei) {
            let to = int(1).max(0) as usize;
            match name(0) {
                0x9240 => self.flip = to != 0,
                0x9241 => self.multiply = to != 0,
                0x9243 => {}
                what => {
                    match what {
                        0x0CF5 if matches!(to, 1 | 2 | 4 | 8) => self.unpack.align = to,
                        0x0CF2 => self.unpack.row = to,
                        0x806E => self.unpack.rows = to,
                        0x0CF4 => self.unpack.skip_pixels = to,
                        0x0CF3 => self.unpack.skip_rows = to,
                        0x806D => self.unpack.skip_images = to,
                        _ => {}
                    }
                    gl!(self.pixel_store(what, int(1)));
                }
            }
        } else if is(Special::shaderSource) {
            let (source, size) = (text.as_ptr().cast::<c_char>(), text.len() as i32);
            gl!(self.shader_source(name(0), 1, &source, &size));
        } else if is(Special::shaderLog) || is(Special::programLog) {
            let mut room = vec![0; 16_384];
            let (most, at) = (room.len() as i32, room.as_mut_ptr());
            if is(Special::shaderLog) {
                gl!(self.shader_log(name(0), most, std::ptr::null_mut(), at));
            } else {
                gl!(self.program_log(name(0), most, std::ptr::null_mut(), at));
            }
            return Some(Reply::Text(words(&room)));
        } else if is(Special::shaderNumber) || is(Special::programNumber) {
            let mut out = [0; 16];
            if is(Special::shaderNumber) {
                gl!(self.shader_iv(name(0), name(1), out.as_mut_ptr()));
            } else {
                gl!(self.program_iv(name(0), name(1), out.as_mut_ptr()));
            }
            return Some(Reply::Number(out[0].into()));
        } else if is(Special::activeUniform) || is(Special::activeAttrib) || is(Special::varying) {
            let mut room = [0; 1100];
            let (mut size, mut kind, mut long) = (0, 0, 0);
            let most = room.len() as i32;
            let at = room.as_mut_ptr();
            let (p, i) = (name(0), name(1));
            if is(Special::activeUniform) {
                gl!(self.active_uniform(p, i, most, &mut long, &mut size, &mut kind, at));
            } else if is(Special::activeAttrib) {
                gl!(self.active_attrib(p, i, most, &mut long, &mut size, &mut kind, at));
            } else {
                gl!(self.varying(p, i, most, &mut long, &mut size, &mut kind, at));
            }
            if kind == 0 {
                return None;
            }
            return Some(Reply::Text(format!("{size} {kind} {}", words(&room))));
        } else if is(Special::varyings) || is(Special::uniformIndices) {
            let lines: Option<Vec<CString>> =
                text.split('\n').map(|l| CString::new(l).ok()).collect();
            let lines = lines?;
            let at: Vec<*const c_char> = lines.iter().map(|l| l.as_ptr()).collect();
            let count = at.len() as i32;
            if is(Special::varyings) {
                gl!(self.varyings(name(0), count, at.as_ptr(), name(1)));
            } else {
                let mut out = vec![!0u32; at.len()];
                gl!(self.uniform_indices(name(0), count, at.as_ptr(), out.as_mut_ptr()));
                return Some(numbers(&out));
            }
        } else if is(Special::attribLocation) {
            let text = own()?;
            return Some(Reply::Number(
                gl!(self.attrib_location(name(0), text.as_ptr())).into(),
            ));
        } else if is(Special::uniformLocation) {
            let text = own()?;
            return Some(Reply::Number(
                gl!(self.uniform_location(name(0), text.as_ptr())).into(),
            ));
        } else if is(Special::fragLocation) {
            let text = own()?;
            return Some(Reply::Number(
                gl!(self.frag_location(name(0), text.as_ptr())).into(),
            ));
        } else if is(Special::bindAttrib) {
            let text = own()?;
            gl!(self.bind_attrib(name(0), name(1), text.as_ptr()));
        } else if is(Special::uniformValue) {
            // The kind: 0 for fractions, 1 for whole numbers, 2 for those
            // without a sign. No uniform has more than 16.
            let count = name(3).min(16) as usize;
            return Some(match int(2) {
                0 => {
                    let mut out = [0f32; 16];
                    gl!(self.uniform_fv(name(0), int(1), out.as_mut_ptr()));
                    numbers(&out[..count])
                }
                1 => {
                    let mut out = [0i32; 16];
                    gl!(self.uniform_iv(name(0), int(1), out.as_mut_ptr()));
                    numbers(&out[..count])
                }
                _ => {
                    let mut out = [0u32; 16];
                    gl!(self.uniform_uiv(name(0), int(1), out.as_mut_ptr()));
                    numbers(&out[..count])
                }
            });
        } else if is(Special::attribValue) {
            if name(1) == 0x8626 {
                let mut out = [0f32; 4];
                gl!(self.attrib_fv(name(0), name(1), out.as_mut_ptr()));
                return Some(numbers(&out));
            }
            let mut out = [0i32; 4];
            gl!(self.attrib_iv(name(0), name(1), out.as_mut_ptr()));
            return Some(Reply::Number(out[0].into()));
        } else if is(Special::attribOffset) {
            let mut out = std::ptr::null_mut();
            gl!(self.attrib_pointer(name(0), name(1), &mut out));
            return Some(Reply::Number(out as usize as f64));
        } else if is(Special::integers) {
            let mut out = [0i32; 512];
            gl!(self.integers(name(0), out.as_mut_ptr()));
            return Some(numbers(&out[..name(1).min(512) as usize]));
        } else if is(Special::floats) {
            let mut out = [0f32; 64];
            gl!(self.floats(name(0), out.as_mut_ptr()));
            return Some(numbers(&out[..name(1).min(64) as usize]));
        } else if is(Special::text) {
            return Some(Reply::Text(self.string(name(0))?));
        } else if is(Special::extension) {
            self.request(text);
            let all = self.string(0x1F03)?;
            return Some(Reply::Number(f64::from(u8::from(
                all.split(' ').any(|e| e == text),
            ))));
        } else if is(Special::facts) {
            // Whether calls are checked by ANGLE, and the extensions.
            let checks = u8::from(self.context.checks());
            let request = match self.context.checks() {
                true => self.string(0x93A8).unwrap_or_default(),
                false => String::new(),
            };
            let all = self.string(0x1F03).unwrap_or_default();
            return Some(Reply::Text(format!("{checks}\n{all} {request}")));
        } else if is(Special::make) {
            let mut out = 0;
            match int(0) {
                0 => gl!(self.gen_buffers(1, &mut out)),
                1 => gl!(self.gen_framebuffers(1, &mut out)),
                2 => gl!(self.gen_renderbuffers(1, &mut out)),
                3 => gl!(self.gen_textures(1, &mut out)),
                4 => gl!(self.gen_queries(1, &mut out)),
                5 => gl!(self.gen_samplers(1, &mut out)),
                6 => gl!(self.gen_feedbacks(1, &mut out)),
                _ => gl!(self.gen_arrays(1, &mut out)),
            }
            return Some(Reply::Number(out.into()));
        } else if is(Special::remove) {
            let it = name(1);
            let c = &self.canvas;
            // The canvas's own are nothing the page may know.
            let frames = [c.frame, c.flat];
            let buffers = [c.color, c.depth, c.flat_color];
            match int(0) {
                0 => gl!(self.delete_buffers(1, &it)),
                1 if frames.contains(&it) => return None,
                1 => {
                    gl!(self.delete_framebuffers(1, &it));
                    self.bound
                        .iter_mut()
                        .filter(|b| **b == it)
                        .for_each(|b| *b = 0);
                    self.bind_again();
                }
                2 if buffers.contains(&it) => return None,
                2 => gl!(self.delete_renderbuffers(1, &it)),
                3 => gl!(self.delete_textures(1, &it)),
                4 => gl!(self.delete_queries(1, &it)),
                5 => gl!(self.delete_samplers(1, &it)),
                6 => gl!(self.delete_feedbacks(1, &it)),
                _ => gl!(self.delete_arrays(1, &it)),
            }
        } else if is(Special::bufferData) {
            // Without bytes, a size: that much, all zeros.
            let size = n.get(1).copied().unwrap_or(-1.0);
            if size < 0.0 {
                let at = data.as_ptr().cast();
                gl!(self.buffer_data(name(0), data.len() as isize, at, name(2)));
            } else if size > f64::from(1 << 30) {
                return self.fail(0x0505);
            } else if self.context.checks() {
                gl!(self.buffer_data(name(0), size as isize, std::ptr::null(), name(2)));
            } else {
                let zeros = vec![0u8; size as usize];
                let at = zeros.as_ptr().cast();
                gl!(self.buffer_data(name(0), zeros.len() as isize, at, name(2)));
            }
        } else if is(Special::bufferSubData) {
            let (at, from) = (n.get(1).copied()? as isize, data.as_ptr().cast());
            gl!(self.buffer_sub(name(0), at, data.len() as isize, from));
        } else if is(Special::bufferRead) {
            let (target, at, size) = (name(0), n.get(1).copied()? as isize, name(2) as usize);
            let mut has = [0; 4];
            gl!(self.buffer_iv(target, 0x8764, has.as_mut_ptr()));
            if at < 0 || at as usize + size > has[0].max(0) as usize || size == 0 {
                return self.fail(BAD_VALUE);
            }
            let from = gl!(self.map(target, at, size as isize, 1));
            if from.is_null() {
                return None;
            }
            // SAFETY: that many bytes are there until it is unmapped.
            let bytes = unsafe { std::slice::from_raw_parts(from.cast::<u8>(), size) }.to_vec();
            gl!(self.unmap(target));
            return Some(Reply::Bytes(bytes));
        } else if is(Special::texImage) || is(Special::texSubImage) {
            return self.upload(is(Special::texImage), n, data);
        } else if is(Special::packedImage) {
            let [t, level, kind, w, h, d] = [0, 1, 2, 3, 4, 5].map(int);
            let (size, at) = (data.len() as i32, data.as_ptr().cast());
            let (t, kind) = (t as u32, kind as u32);
            match d {
                0 => gl!(self.packed_2d(t, level, kind, w, h, 0, size, at)),
                _ => gl!(self.packed_3d(t, level, kind, w, h, d, 0, size, at)),
            }
        } else if is(Special::packedSubImage) {
            let [t, level, x, y, z, w, h, d] = [0, 1, 2, 3, 4, 5, 6, 7].map(int);
            let (size, at) = (data.len() as i32, data.as_ptr().cast());
            let (t, kind) = (t as u32, name(8));
            match d {
                0 => gl!(self.packed_sub_2d(t, level, x, y, w, h, kind, size, at)),
                _ => gl!(self.packed_sub_3d(t, level, x, y, z, w, h, d, kind, size, at)),
            }
        } else if is(Special::readPixels) {
            return self.read(n);
        } else if is(Special::readPixelsTo) {
            let at = n.get(6).copied()? as usize as *mut c_void;
            if self.integer::<1>(0x88ED)? == [0] {
                return self.fail(BAD_OPERATION);
            }
            return self.reading(|gl| {
                let [x, y, w, h] = [0, 1, 2, 3].map(int);
                gl!(gl.read_pixels(x, y, w, h, name(4), name(5), at));
                Some(Reply::Nothing)
            });
        } else if is(Special::uniformf) {
            // How many make one, and where it is.
            let (each, at) = (name(0).clamp(1, 4), int(1));
            let all = four(data, f32::from_ne_bytes);
            let (count, from) = ((all.len() / each as usize) as i32, all.as_ptr());
            match each {
                1 => gl!(self.uniform1fv(at, count, from)),
                2 => gl!(self.uniform2fv(at, count, from)),
                3 => gl!(self.uniform3fv(at, count, from)),
                _ => gl!(self.uniform4fv(at, count, from)),
            }
        } else if is(Special::uniformi) {
            let (each, at) = (name(0).clamp(1, 4), int(1));
            let all = four(data, i32::from_ne_bytes);
            let (count, from) = ((all.len() / each as usize) as i32, all.as_ptr());
            match each {
                1 => gl!(self.uniform1iv(at, count, from)),
                2 => gl!(self.uniform2iv(at, count, from)),
                3 => gl!(self.uniform3iv(at, count, from)),
                _ => gl!(self.uniform4iv(at, count, from)),
            }
        } else if is(Special::uniformu) {
            let (each, at) = (name(0).clamp(1, 4), int(1));
            let all = four(data, u32::from_ne_bytes);
            let (count, from) = ((all.len() / each as usize) as i32, all.as_ptr());
            match each {
                1 => gl!(self.uniform1uiv(at, count, from)),
                2 => gl!(self.uniform2uiv(at, count, from)),
                3 => gl!(self.uniform3uiv(at, count, from)),
                _ => gl!(self.uniform4uiv(at, count, from)),
            }
        } else if is(Special::matrix) {
            let (columns, rows, at, turn) = (name(0), name(1), int(2), u8::from(int(3) != 0));
            let all = four(data, f32::from_ne_bytes);
            let each = (columns * rows).max(1) as usize;
            let (count, from) = ((all.len() / each) as i32, all.as_ptr());
            match (columns, rows) {
                (2, 2) => gl!(self.matrix2(at, count, turn, from)),
                (3, 3) => gl!(self.matrix3(at, count, turn, from)),
                (4, 4) => gl!(self.matrix4(at, count, turn, from)),
                (2, 3) => gl!(self.matrix2x3(at, count, turn, from)),
                (3, 2) => gl!(self.matrix3x2(at, count, turn, from)),
                (2, 4) => gl!(self.matrix2x4(at, count, turn, from)),
                (4, 2) => gl!(self.matrix4x2(at, count, turn, from)),
                (3, 4) => gl!(self.matrix3x4(at, count, turn, from)),
                (4, 3) => gl!(self.matrix4x3(at, count, turn, from)),
                _ => return self.fail(BAD_VALUE),
            }
        } else if is(Special::precision) {
            let (mut range, mut digits) = ([0; 2], 0);
            gl!(self.precision(name(0), name(1), range.as_mut_ptr(), &mut digits));
            return Some(numbers(&[range[0], range[1], digits]));
        } else if is(Special::renderbufferNumber)
            || is(Special::bufferNumber)
            || is(Special::queryNumber)
        {
            let mut out = [0; 4];
            let at = out.as_mut_ptr();
            if is(Special::renderbufferNumber) {
                gl!(self.renderbuffer_iv(name(0), name(1), at));
            } else if is(Special::bufferNumber) {
                gl!(self.buffer_iv(name(0), name(1), at));
            } else {
                gl!(self.query_iv(name(0), name(1), at));
            }
            return Some(Reply::Number(out[0].into()));
        } else if is(Special::texNumber) || is(Special::samplerNumber) {
            let mut out = [0f32; 4];
            if is(Special::texNumber) {
                gl!(self.tex_parameter(name(0), name(1), out.as_mut_ptr()));
            } else {
                gl!(self.sampler_fv(name(0), name(1), out.as_mut_ptr()));
            }
            return Some(Reply::Number(out[0].into()));
        } else if is(Special::attachmentNumber) {
            let mut out = [0; 4];
            let which = if name(1) == BACK { COLOR } else { name(1) };
            gl!(self.attachment(name(0), which, name(2), out.as_mut_ptr()));
            return Some(Reply::Number(out[0].into()));
        } else if is(Special::clearBufferf)
            || is(Special::clearBufferi)
            || is(Special::clearBufferu)
        {
            // A color has four numbers, whatever fewer the page gave.
            if data.len() < if name(0) == 0x1800 { 16 } else { 4 } {
                return self.fail(BAD_VALUE);
            }
            if self.bound[0] == 0 {
                self.begin();
                self.fresh = true;
            }
            let (which, at) = (name(0), int(1));
            if is(Special::clearBufferf) {
                let to = four(data, f32::from_ne_bytes);
                gl!(self.clear_fv(which, at, to.as_ptr()));
            } else if is(Special::clearBufferi) {
                let to = four(data, i32::from_ne_bytes);
                gl!(self.clear_iv(which, at, to.as_ptr()));
            } else {
                let to = four(data, u32::from_ne_bytes);
                gl!(self.clear_uiv(which, at, to.as_ptr()));
            }
        } else if is(Special::activeUniforms) {
            let all = four(data, u32::from_ne_bytes);
            let mut out = vec![0; all.len()];
            let (count, at) = (all.len() as i32, out.as_mut_ptr());
            gl!(self.active_uniforms(name(0), count, all.as_ptr(), name(1), at));
            return Some(numbers(&out));
        } else if is(Special::blockIndex) {
            let text = own()?;
            return Some(Reply::Number(
                gl!(self.block_index(name(0), text.as_ptr())).into(),
            ));
        } else if is(Special::blockNumbers) {
            let mut out = vec![0; 4096];
            if name(2) == 0x8A43 {
                let mut many = [0; 4];
                gl!(self.block_iv(name(0), name(1), 0x8A42, many.as_mut_ptr()));
                out.resize(many[0].clamp(0, 1 << 16) as usize + 1, 0);
                gl!(self.block_iv(name(0), name(1), 0x8A43, out.as_mut_ptr()));
                out.truncate(many[0].max(0) as usize);
            } else {
                gl!(self.block_iv(name(0), name(1), name(2), out.as_mut_ptr()));
                out.truncate(1);
            }
            return Some(numbers(&out));
        } else if is(Special::blockName) {
            let mut room = [0; 1100];
            let most = room.len() as i32;
            let at = room.as_mut_ptr();
            gl!(self.block_name(name(0), name(1), most, std::ptr::null_mut(), at));
            return Some(Reply::Text(words(&room)));
        } else if is(Special::queryResult) {
            let mut out = [0; 4];
            gl!(self.query_uiv(name(0), name(1), out.as_mut_ptr()));
            return Some(Reply::Number(out[0].into()));
        } else if is(Special::fenceSync) {
            let sync = gl!(self.fence(0x9117, 0));
            if sync.is_null() {
                return None;
            }
            self.last_sync += 1;
            self.syncs.insert(self.last_sync, sync);
            return Some(Reply::Number(self.last_sync.into()));
        } else if is(Special::deleteSync) {
            if let Some(sync) = self.syncs.remove(&name(0)) {
                gl!(self.delete_sync(sync));
            }
        } else if is(Special::clientWait) {
            let sync = *self.syncs.get(&name(0))?;
            let wait = n.get(2).copied()?.clamp(0.0, 1e9) as u64;
            return Some(Reply::Number(
                gl!(self.client_wait(sync, name(1), wait)).into(),
            ));
        } else if is(Special::syncNumber) {
            let sync = *self.syncs.get(&name(0))?;
            let mut out = [0; 4];
            gl!(self.sync_iv(sync, name(1), 4, std::ptr::null_mut(), out.as_mut_ptr()));
            return Some(Reply::Number(out[0].into()));
        } else if is(Special::invalidate) {
            // Only leave to forget. The canvas keeps what it has.
            let own = if name(0) == READ {
                self.bound[1]
            } else {
                self.bound[0]
            };
            if own != 0 {
                let all: Vec<u32> = n.iter().skip(1).map(|&n| n as u32).collect();
                gl!(self.invalidate(name(0), all.len() as i32, all.as_ptr()));
            }
        } else if is(Special::indexed) {
            let mut out = [0i64; 4];
            gl!(self.indexed_64(name(0), name(1), out.as_mut_ptr()));
            return Some(Reply::Number(out[0] as f64));
        } else if is(Special::internalNumbers) {
            let mut many = [0; 4];
            gl!(self.internal(name(0), name(1), 0x9380, 1, many.as_mut_ptr()));
            let mut out = [0; 64];
            gl!(self.internal(name(0), name(1), name(2), 64, out.as_mut_ptr()));
            return Some(numbers(&out[..many[0].clamp(0, 64) as usize]));
        }
        Some(Reply::Nothing)
    }

    fn string(&self, name: u32) -> Option<String> {
        let at = gl!(self.string(name));
        if at.is_null() {
            return None;
        }
        // SAFETY: OpenGL's texts end with a zero, and stay.
        Some(unsafe { CStr::from_ptr(at) }.to_string_lossy().into_owned())
    }

    /// `texImage2D` and those like it, with the bytes of the page: target,
    /// level, internal format, x, y, z, width, height, depth (0 in two
    /// dimensions), format, type, and where they come from: 0 for nowhere,
    /// 1 for `data`, 2 for a buffer from the place that follows.
    fn upload(&mut self, whole: bool, n: &[f64], data: &[u8]) -> Option<Reply> {
        let int = |i: usize| n.get(i).copied().unwrap_or(0.0) as i64 as i32;
        let [w, h, d] = [int(6), int(7), int(8)];
        let (format, kind, from) = (int(9) as u32, int(10) as u32, int(11));
        if w < 0 || h < 0 || d < 0 {
            return self.fail(BAD_VALUE);
        }
        let Some(each) = pixels::bytes(format, kind) else {
            return self.fail(BAD_ENUM);
        };
        let size = [w as usize, h as usize, d.max(1) as usize];
        if from == 2 {
            if self.integer::<1>(0x88EF)? == [0] {
                return self.fail(BAD_OPERATION);
            }
            return self.store(whole, n, int(12).max(0) as usize as *const c_void);
        }
        let mut made = Vec::new();
        let mut plain = false;
        let at = match from {
            1 => {
                let Some(needs) = self.unpack.needs(size, each) else {
                    return self.fail(BAD_VALUE);
                };
                if data.len() < needs {
                    return self.fail(BAD_OPERATION);
                }
                if (self.flip || self.multiply) && needs > 0 {
                    made = self.unpack.tight(data, size, each, self.flip);
                    if self.multiply {
                        pixels::multiply(&mut made, format, kind);
                    }
                    plain = true;
                    made.as_ptr()
                } else {
                    data.as_ptr()
                }
            }
            // Nothing: ANGLE fills it with zeros by itself.
            _ if whole && !self.context.checks() => {
                let bytes = size.iter().try_fold(each, |a, &b| a.checked_mul(b))?;
                if bytes > 1 << 30 {
                    return self.fail(0x0505);
                }
                made.resize(bytes, 0);
                plain = true;
                made.as_ptr()
            }
            _ => std::ptr::null(),
        };
        if plain {
            self.packed_tight(|gl| gl.store(whole, n, at.cast()))
        } else {
            self.store(whole, n, at.cast())
        }
    }

    /// A picture of the page as a texture. `n` is as for `texImage`, up to
    /// the type; without a width it is the picture's own size. A picture
    /// that is `ready` is not turned or multiplied as the page asked for
    /// others.
    pub fn picture(&mut self, whole: bool, n: &[f64], ready: bool, [w, h]: [u32; 2], rgba: &[u8]) {
        let _turn = turn();
        if self.context.make_current() {
            self.put(whole, n, ready, [w as usize, h as usize], rgba);
        }
    }

    fn put(
        &mut self,
        whole: bool,
        n: &[f64],
        ready: bool,
        [w, h]: [usize; 2],
        rgba: &[u8],
    ) -> Option<Reply> {
        let mut n = n.to_vec();
        n.resize(11, 0.0);
        if n[6] <= 0.0 {
            (n[6], n[7]) = (w as f64, h as f64);
        }
        let (tw, th) = (n[6] as usize, n[7] as usize);
        let (format, kind) = (n[9] as u32, n[10] as u32);
        if tw > w || th > h || n[8] > 1.0 || rgba.len() < w * h * 4 {
            return self.fail(BAD_OPERATION);
        }
        let from = Layout {
            align: 1,
            row: w,
            ..Layout::default()
        };
        let mut p = from.tight(rgba, [tw, th, 1], 4, self.flip && !ready);
        if self.multiply && !ready {
            pixels::multiply(&mut p, RGBA, BYTE);
        }
        let Some(made) = pixels::convert(&p, format, kind) else {
            return self.fail(BAD_ENUM);
        };
        self.packed_tight(|gl| gl.store(whole, &n, made.as_ptr().cast()))
    }

    /// Does `f` while uploads are read without gaps, and not from a buffer.
    fn packed_tight(&mut self, f: impl FnOnce(&mut Gl) -> Option<Reply>) -> Option<Reply> {
        let two = self.wishes.two;
        let mut buffer = 0;
        gl!(self.pixel_store(0x0CF5, 1));
        if two {
            buffer = self.integer::<1>(0x88EF)?[0];
            // SAFETY: it takes numbers only.
            unsafe { self.f.bindBuffer?(UNPACK, 0) };
            for name in [0x0CF2, 0x806E, 0x0CF4, 0x0CF3, 0x806D] {
                gl!(self.pixel_store(name, 0));
            }
        }
        let done = f(self);
        let u = self.unpack;
        gl!(self.pixel_store(0x0CF5, u.align as i32));
        if two {
            for (name, n) in [
                (0x0CF2, u.row),
                (0x806E, u.rows),
                (0x0CF4, u.skip_pixels),
                (0x0CF3, u.skip_rows),
                (0x806D, u.skip_images),
            ] {
                gl!(self.pixel_store(name, n as i32));
            }
            // SAFETY: as above.
            unsafe { self.f.bindBuffer?(UNPACK, buffer as u32) };
        }
        done
    }

    fn store(&mut self, whole: bool, n: &[f64], at: *const c_void) -> Option<Reply> {
        let int = |i: usize| n.get(i).copied().unwrap_or(0.0) as i64 as i32;
        let [t, level, inside, x, y, z, w, h, d] = [0, 1, 2, 3, 4, 5, 6, 7, 8].map(int);
        let (t, format, kind) = (t as u32, int(9) as u32, int(10) as u32);
        match (whole, d) {
            (true, 0) => gl!(self.tex_image_2d(t, level, inside, w, h, 0, format, kind, at)),
            (true, _) => gl!(self.tex_image_3d(t, level, inside, w, h, d, 0, format, kind, at)),
            (_, 0) => gl!(self.tex_sub_2d(t, level, x, y, w, h, format, kind, at)),
            _ => gl!(self.tex_sub_3d(t, level, x, y, z, w, h, d, format, kind, at)),
        }
        Some(Reply::Nothing)
    }

    /// `readPixels`: the bytes as the page has asked for them to be laid out.
    fn read(&mut self, n: &[f64]) -> Option<Reply> {
        let int = |i: usize| n.get(i).copied().unwrap_or(0.0) as i64 as i32;
        let [x, y, w, h] = [0, 1, 2, 3].map(int);
        let (format, kind) = (int(4) as u32, int(5) as u32);
        let Some(each) = pixels::bytes(format, kind) else {
            return self.fail(BAD_ENUM);
        };
        if w < 0 || h < 0 {
            return self.fail(BAD_VALUE);
        }
        let mut pack = Layout {
            align: self.integer::<1>(0x0D05)?[0].max(1) as usize,
            ..Layout::default()
        };
        if self.wishes.two {
            let get = |name| self.integer::<1>(name).map(|n| n[0].max(0) as usize);
            pack.row = get(0x0D02)?;
            pack.skip_rows = get(0x0D03)?;
            pack.skip_pixels = get(0x0D04)?;
            if get(0x88ED)? != 0 {
                return self.fail(BAD_OPERATION);
            }
        }
        let needs = pack
            .needs([w as usize, h as usize, 1], each)
            .filter(|&n| n <= 1 << 30);
        let Some(needs) = needs else {
            return self.fail(BAD_VALUE);
        };
        // Some write whole rows even at the end.
        let mut out = vec![0u8; needs + pack.align];
        self.reading(|gl| {
            gl!(gl.read_pixels(x, y, w, h, format, kind, out.as_mut_ptr().cast()));
            Some(())
        });
        out.truncate(needs);
        Some(Reply::Bytes(out))
    }
}

/// Those that version 2 of OpenGL ES knows only as extensions.
const NEW: &[&str] = &[
    "glBindVertexArray",
    "glBlitFramebuffer",
    "glDeleteVertexArrays",
    "glDrawArraysInstanced",
    "glDrawBuffers",
    "glDrawElementsInstanced",
    "glGenVertexArrays",
    "glIsVertexArray",
    "glRenderbufferStorageMultisample",
    "glVertexAttribDivisor",
];

fn gl_bind(f: &Functions, target: u32, name: u32) {
    if let Some(f) = f.bind_framebuffer {
        // SAFETY: it takes two numbers.
        unsafe { f(target, name) }
    }
}

impl Drop for Gl {
    fn drop(&mut self) {
        let _turn = turn();
        // All it made goes with the context.
        self.context.make_current();
    }
}

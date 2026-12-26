// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Draws with a real OpenGL ES. Where a machine has none there is nothing
//! to test, unless `PRISM_NEEDS_GL` says that there must be.

use prism_webgl::{Gl, Reply, Wishes, names};

struct Page(Gl);

impl Page {
    fn new(size: [u32; 2], two: bool, smooth: bool) -> Option<Page> {
        let wishes = Wishes {
            two,
            alpha: true,
            depth: true,
            stencil: true,
            smooth,
            multiplied: true,
            stays: false,
        };
        let gl = Gl::new(size, wishes);
        let must = std::env::var_os("PRISM_NEEDS_GL").is_some();
        assert!(gl.is_some() || !must, "no OpenGL ES");
        gl.map(Page)
    }

    fn with(&mut self, name: &str, n: &[f64], text: &str, data: &[u8]) -> Reply {
        let op = names().position(|o| o == name).expect(name);
        self.0.call(op as u32, n, text, data)
    }

    fn call(&mut self, name: &str, n: &[f64]) -> Reply {
        self.with(name, n, "", &[])
    }

    fn number(&mut self, name: &str, n: &[f64]) -> f64 {
        match self.call(name, n) {
            Reply::Number(n) => n,
            r => panic!("{name}: {r:?}"),
        }
    }

    fn fine(&mut self) {
        assert_eq!(self.number("getError", &[]), 0.0);
    }

    /// A program that draws triangles in one color.
    fn program(&mut self, color: &str) -> f64 {
        let program = self.number("createProgram", &[]);
        let sources = [
            (
                0x8B31,
                "attribute vec2 at; void main() { gl_Position = vec4(at, 0, 1); }".into(),
            ),
            (
                0x8B30,
                format!(
                    "precision mediump float; uniform vec4 c; void main() {{ gl_FragColor = {color}; }}"
                ),
            ),
        ];
        for (kind, source) in sources {
            let shader = self.number("createShader", &[f64::from(kind)]);
            self.with("shaderSource", &[shader], &source, &[]);
            self.call("compileShader", &[shader]);
            let log = self.call("shaderLog", &[shader]);
            assert_eq!(
                self.number("shaderNumber", &[shader, 35713.0]),
                1.0,
                "{log:?}"
            );
            self.call("attachShader", &[program, shader]);
        }
        self.with("bindAttrib", &[program, 0.0], "at", &[]);
        self.call("linkProgram", &[program]);
        assert_eq!(self.number("programNumber", &[program, 35714.0]), 1.0);
        self.call("useProgram", &[program]);
        program
    }

    /// A triangle over the lower left half.
    fn corners(&mut self) {
        let buffer = self.number("make", &[0.0]);
        self.call("bindBuffer", &[34962.0, buffer]);
        let at: Vec<u8> = [-1f32, -1.0, 1.0, -1.0, -1.0, 1.0]
            .iter()
            .flat_map(|n| n.to_ne_bytes())
            .collect();
        self.with("bufferData", &[34962.0, -1.0, 35044.0], "", &at);
        self.call("enableVertexAttribArray", &[0.0]);
        self.call("vertexAttribPointer", &[0.0, 2.0, 5126.0, 0.0, 0.0, 0.0]);
    }
}

fn at(p: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
    p[(y * w + x) * 4..][..4].try_into().unwrap()
}

#[test]
fn a_triangle_shows() {
    for (two, smooth) in [(false, false), (false, true), (true, false), (true, true)] {
        let Some(mut page) = Page::new([20, 10], two, smooth) else {
            return;
        };
        let program = page.program("c");
        let Reply::Number(c) = page.with("uniformLocation", &[program], "c", &[]) else {
            panic!("no place")
        };
        page.call("uniform4f", &[c, 1.0, 0.0, 0.0, 1.0]);
        page.corners();
        page.call("clearColor", &[0.0, 0.0, 1.0, 1.0]);
        page.call("clear", &[16384.0]);
        page.call("drawArrays", &[4.0, 0.0, 3.0]);
        page.fine();
        let p = page.0.shown().expect("something was drawn");
        assert_eq!(at(&p, 20, 1, 8), [255, 0, 0, 255], "{two} {smooth}");
        assert_eq!(at(&p, 20, 18, 1), [0, 0, 255, 255]);
        assert_eq!(page.0.shown(), None, "nothing new");
        let read = page.call("readPixels", &[1.0, 1.0, 1.0, 1.0, 6408.0, 5121.0]);
        assert_eq!(read, Reply::Bytes(vec![255, 0, 0, 255]));
        // Once shown, the next picture begins empty.
        page.0.presented();
        page.call("enable", &[3089.0]);
        page.call("scissor", &[0.0, 0.0, 2.0, 2.0]);
        page.call("clear", &[16384.0]);
        let p = page.0.shown().expect("drawn again");
        assert_eq!(at(&p, 20, 1, 8), [0, 0, 255, 255]);
        assert_eq!(at(&p, 20, 10, 4), [0; 4]);
        assert_eq!(
            page.number("isEnabled", &[3089.0]),
            1.0,
            "what was set stays"
        );
        page.0.resize([4, 4]);
        assert_eq!(page.0.shown().map(|p| p.len()), Some(64));
        page.fine();
    }
}

#[test]
fn uploads_that_are_too_short_are_refused() {
    let Some(mut page) = Page::new([4, 4], true, false) else {
        return;
    };
    let texture = page.number("make", &[3.0]);
    page.call("bindTexture", &[3553.0, texture]);
    let whole = [
        3553.0, 0.0, 6408.0, 0.0, 0.0, 0.0, 2.0, 2.0, 0.0, 6408.0, 5121.0, 1.0,
    ];
    page.with("texImage", &whole, "", &[0; 15]);
    assert_eq!(page.number("getError", &[]), 1282.0);
    page.fine();
    page.with("texImage", &whole, "", &[9; 16]);
    page.fine();
    // Read back through a framebuffer, the right way up and turned over.
    let frame = page.number("make", &[1.0]);
    page.call("bindFramebuffer", &[36160.0, frame]);
    page.call(
        "framebufferTexture2D",
        &[36160.0, 36064.0, 3553.0, texture, 0.0],
    );
    assert_eq!(page.number("checkFramebufferStatus", &[36160.0]), 36053.0);
    page.call("pixelStorei", &[37440.0, 1.0]);
    let rows: Vec<u8> = (0..16).collect();
    page.with("texImage", &whole, "", &rows);
    let Reply::Bytes(got) = page.call("readPixels", &[0.0, 0.0, 2.0, 2.0, 6408.0, 5121.0]) else {
        panic!("nothing read")
    };
    assert_eq!(got[..8], rows[8..]);
    // An empty one is all zeros, not what was in the memory before.
    let mut empty = whole;
    empty[11] = 0.0;
    page.call("texImage", &empty);
    let got = page.call("readPixels", &[0.0, 0.0, 2.0, 2.0, 6408.0, 5121.0]);
    assert_eq!(got, Reply::Bytes(vec![0; 16]));
    page.0.picture(true, &whole[..11], false, [2, 2], &rows);
    page.fine();
    // The canvas's own framebuffer is not the page's to change.
    page.call("bindFramebuffer", &[36160.0, 0.0]);
    page.call(
        "framebufferTexture2D",
        &[36160.0, 36064.0, 3553.0, texture, 0.0],
    );
    assert_eq!(page.number("getError", &[]), 1282.0);
}

#[test]
fn drawing_needs_buffers() {
    let Some(mut page) = Page::new([4, 4], false, false) else {
        return;
    };
    page.program("vec4(1)");
    page.call("enableVertexAttribArray", &[0.0]);
    page.call("vertexAttribPointer", &[0.0, 2.0, 5126.0, 0.0, 0.0, 4096.0]);
    assert_eq!(page.number("getError", &[]), 1282.0);
    page.call("drawArrays", &[4.0, 0.0, 3.0]);
    assert_eq!(page.number("getError", &[]), 1282.0);
    page.call("drawElements", &[4.0, 3.0, 5123.0, 64.0]);
    assert_eq!(page.number("getError", &[]), 1282.0);
}

#[test]
fn many_contexts_take_turns() {
    let (Some(mut a), Some(mut b)) = (
        Page::new([2, 2], false, false),
        Page::new([2, 2], true, false),
    ) else {
        return;
    };
    for red in [1.0, 0.0, 1.0] {
        let page = if red == 1.0 { &mut a } else { &mut b };
        page.call("clearColor", &[red, 0.0, 0.0, 1.0]);
        page.call("clear", &[16384.0]);
    }
    assert_eq!(a.0.shown().unwrap()[..4], [255, 0, 0, 255]);
    drop(a);
    assert_eq!(b.0.shown().unwrap()[..4], [0, 0, 0, 255]);
}

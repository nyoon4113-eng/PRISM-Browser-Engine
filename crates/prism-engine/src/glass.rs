// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A canvas drawn on with WebGL, among the canvases of a page.

use prism_canvas::Canvas;
use prism_image::Picture;
use prism_js::Given;
use prism_webgl::{Gl, Reply, Wishes};

/// The number of the call that puts a picture of the page in a texture. The
/// others have their place in the list of prism-webgl.
pub(crate) const PICTURE: u32 = 1 << 16;

/// How many there may be in a page at once.
pub(crate) const MOST: usize = 16;

/// What the script needs to know first: the names of the calls, and those
/// of the numbers.
pub(crate) fn names() -> String {
    let names: Vec<&str> = prism_webgl::names().collect();
    format!("{}\n{}", names.join(" "), prism_webgl::NAMES)
}

pub(crate) struct Glass {
    pub gl: Gl,
    /// What was on it when somebody last looked.
    picture: Option<Picture>,
    /// The canvas that others draw from is older than the picture.
    behind: bool,
}

impl Glass {
    /// `wishes` has a bit for each, as `lib/page/webgl.js` counts them.
    pub fn new(size: [u32; 2], wishes: u32) -> Option<Glass> {
        let wants = |bit: u32| wishes & 1 << bit != 0;
        let gl = Gl::new(
            size,
            Wishes {
                two: wants(0),
                alpha: wants(1),
                depth: wants(2),
                stencil: wants(3),
                smooth: wants(4),
                multiplied: wants(5),
                stays: wants(6),
            },
        )?;
        Some(Glass {
            gl,
            picture: None,
            behind: true,
        })
    }

    pub fn is_fresh(&self) -> bool {
        self.gl.is_fresh()
    }

    pub fn presented(&mut self) {
        self.gl.presented();
    }

    pub fn call(&mut self, op: u32, n: &[f64], text: &str, data: &[u8]) -> Given {
        match self.gl.call(op, n, text, data) {
            Reply::Nothing => Given::Nothing,
            Reply::Number(n) => Given::Number(n),
            Reply::Numbers(n) => Given::Numbers(n),
            Reply::Text(s) => Given::Text(s),
            Reply::Bytes(b) => Given::Bytes(b),
        }
    }

    /// What is on it now.
    pub fn picture(&mut self) -> Option<&Picture> {
        if let Some(pixels) = self.gl.shown() {
            let [width, height] = self.gl.size();
            let pixels = match self.gl.is_multiplied() {
                true => prism_canvas::plain(&pixels),
                false => pixels,
            };
            self.picture = Some(Picture {
                width,
                height,
                pixels,
            });
            self.behind = true;
        }
        self.picture.as_ref()
    }

    pub fn settle(&mut self, canvas: &mut Canvas) {
        self.picture();
        if let Some(p) = &self.picture
            && std::mem::take(&mut self.behind)
        {
            let (w, h) = (p.width, p.height);
            canvas.set(w, h, &vec![0; p.pixels.len()]);
            canvas.write(&p.pixels, w, h, 0, 0, [0, 0, w as i32, h as i32]);
        }
    }
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The processor lane: tiles drawn by vello_cpu on the processor's cores
//! instead of by the graphics card.
//!
//! On a computer without a graphics card, the "card" is itself a program
//! running on the processor, and it pays for pretending to be a GPU on
//! every pixel. There, drawing tiles straight on the processor is faster.
//! Each tile is one beam: the tiles are shared out across the cores, and
//! each core draws its own with its own [`Painter`] and [`Canvas`], so the
//! cores share nothing but the display list. Which lane is faster on a
//! computer is not guessed: the renderer times both (see
//! [`crate::renderer`]).

use crate::draw::{self, Painter, Place};
use prism_paint::DisplayList;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use vello::Glyph;
use vello::kurbo::{Affine, BezPath, Rect, Shape, Stroke};
use vello::peniko::{BrushRef, Color, Fill, FontData, ImageBrush};
use vello_cpu::{
    ImageSource, PixmapMut, RasterizerSettings, RenderContext, RenderMode, RenderSettings,
    Resources,
};

/// Pixels the processor draws into, one tile at a time: `side` wide and
/// `rows` tall, fewer than `side` for a tile the screen's edge cuts.
pub struct Canvas {
    ctx: RenderContext,
    /// What vello_cpu keeps from one drawing to the next.
    kept: Resources,
    side: u16,
    rows: u16,
    /// The last shape drawn, kept so its room is reused.
    path: BezPath,
    /// Pictures made ready for vello_cpu, by the identity of their
    /// pixels, shared by every core's canvas.
    images: Pictures,
}

/// Pictures made ready for vello_cpu, by the identity of their pixels.
type Pictures = Arc<Mutex<Kept>>;

/// With how many bytes they have together.
#[derive(Default)]
struct Kept {
    all: HashMap<u64, ImageSource>,
    bytes: usize,
}

impl Canvas {
    /// A canvas `side` pixels wide and `rows` tall, keeping pictures in
    /// `images`.
    fn new(side: u16, rows: u16, images: Pictures) -> Canvas {
        Canvas {
            // Each core draws its own tile, so it needs no helpers.
            ctx: RenderContext::new_with(
                side,
                rows,
                RenderSettings {
                    num_threads: 0,
                    ..RenderSettings::default()
                },
            ),
            kept: Resources::new(),
            side,
            rows,
            path: BezPath::new(),
            images,
        }
    }

    /// Draws `background`, then the items numbered `items` of `list` at
    /// `place` with `painter`, and gives the pixels as rows of red, green,
    /// blue and alpha bytes, not premultiplied, as the atlas keeps them.
    pub fn draw(
        &mut self,
        painter: &mut Painter,
        list: &DisplayList,
        items: &[u32],
        place: Place,
        background: Color,
    ) -> Vec<u8> {
        let (w, h) = (self.side, self.rows);
        self.ctx.reset();
        self.ctx.set_paint(background);
        self.ctx
            .fill_rect(&Rect::new(0.0, 0.0, f64::from(w), f64::from(h)));
        painter.draw(self, list, items.iter().copied(), place);
        self.ctx.flush();
        let mut pixels = self.pixels();
        unpremultiply(&mut pixels);
        pixels
    }

    /// What was drawn, premultiplied.
    fn pixels(&mut self) -> Vec<u8> {
        let mut pixels = vec![0; usize::from(self.side) * usize::from(self.rows) * 4];
        let settings = RasterizerSettings {
            render_mode: RenderMode::OptimizeSpeed,
            ..RasterizerSettings::default()
        };
        if let Some(target) = PixmapMut::new(self.side, self.rows, &mut pixels) {
            self.ctx.render_with(target, &mut self.kept, settings);
        }
        pixels
    }

    /// Places the next shape by `to`, and keeps its outline in `path`.
    fn shape(&mut self, to: Affine, shape: &impl Shape) {
        self.ctx.set_transform(to);
        self.path.truncate(0);
        self.path.extend(shape.path_elements(0.1));
    }

    fn brush(&mut self, brush: BrushRef<'_>, brush_to: Option<Affine>) {
        self.ctx
            .set_paint_transform(brush_to.unwrap_or(Affine::IDENTITY));
        match brush {
            BrushRef::Solid(c) => self.ctx.set_paint(c),
            BrushRef::Gradient(g) => self.ctx.set_paint(g.clone()),
            BrushRef::Image(picture) => {
                // Turned into vello_cpu's form once; the pixels are shared
                // when it is drawn again.
                let mut images = self.images.lock().unwrap_or_else(|e| e.into_inner());
                let size = picture.image.data.len();
                let id = picture.image.data.id();
                if !images.all.contains_key(&id) {
                    if images.bytes > crate::draw::MOST_KEPT {
                        *images = Kept::default();
                    }
                    images.bytes += size;
                }
                let image = images
                    .all
                    .entry(id)
                    .or_insert_with(|| ImageSource::from_peniko_image_data(picture.image))
                    .clone();
                drop(images);
                let sampler = picture.sampler;
                self.ctx.set_paint(ImageBrush { image, sampler });
            }
        }
    }
}

impl draw::Canvas for Canvas {
    fn fill<'b>(
        &mut self,
        rule: Fill,
        to: Affine,
        brush: impl Into<BrushRef<'b>>,
        brush_to: Option<Affine>,
        shape: &impl Shape,
    ) {
        self.brush(brush.into(), brush_to);
        self.ctx.set_fill_rule(rule);
        match shape.as_rect() {
            Some(rect) => {
                self.ctx.set_transform(to);
                self.ctx.fill_rect(&rect);
            }
            None => {
                self.shape(to, shape);
                self.ctx.fill_path(&self.path);
            }
        }
    }

    fn stroke(&mut self, style: &Stroke, to: Affine, color: Color, shape: &impl Shape) {
        self.brush(BrushRef::Solid(color), None);
        self.ctx.set_stroke(style.clone());
        self.shape(to, shape);
        self.ctx.stroke_path(&self.path);
    }

    fn clip(&mut self, to: Affine, shape: &impl Shape) {
        // Clips fill by the nonzero rule, as vello's do.
        self.ctx.set_fill_rule(Fill::NonZero);
        self.shape(to, shape);
        self.ctx.push_clip_layer(&self.path);
    }

    fn fade(&mut self, alpha: f32, to: Affine, clip: Option<Rect>) {
        self.ctx.set_fill_rule(Fill::NonZero);
        match clip {
            Some(clip) => {
                self.shape(to, &clip);
                self.ctx
                    .push_layer(Some(&self.path), None, Some(alpha), None, None);
            }
            None => self.ctx.push_opacity_layer(alpha),
        }
    }

    fn pop(&mut self) {
        self.ctx.pop_layer();
    }

    fn blur(&mut self, to: Affine, rect: Rect, color: Color, radius: f64, std_dev: f64) {
        self.brush(BrushRef::Solid(color), None);
        self.ctx.set_transform(to);
        self.ctx
            .fill_blurred_rounded_rect(&rect, radius as f32, std_dev as f32);
    }

    fn glyphs(
        &mut self,
        font: &(FontData, Vec<i16>),
        size: f32,
        to: Affine,
        color: Color,
        glyphs: impl Iterator<Item = Glyph> + Clone,
    ) {
        self.brush(BrushRef::Solid(color), None);
        self.ctx.set_transform(to);
        // Unhinted, as vello draws them, so both lanes give one picture.
        // A font that does not read draws nothing.
        let _ = self
            .ctx
            .glyph_run(&mut self.kept, &font.0)
            .normalized_coords(&font.1)
            .font_size(size)
            .hint(false)
            .fill_glyphs(glyphs.map(|g| vello_cpu::Glyph {
                id: g.id,
                x: g.x,
                y: g.y,
            }));
    }
}

/// One tile to draw: its items, where they land on the canvas, and how
/// many of its rows to draw.
pub struct Job<'a> {
    pub items: &'a [u32],
    pub place: Place,
    pub rows: u16,
}

/// The processor lane: a painter for each core, and the pictures they
/// share.
pub struct Lane {
    painters: Vec<Mutex<Painter>>,
    images: Pictures,
    side: u16,
}

impl Lane {
    /// A lane drawing tiles of `side` pixels, with copies of `painter`.
    pub fn new(painter: &Painter, side: u32) -> Lane {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Lane {
            painters: (0..cores).map(|_| Mutex::new(painter.clone())).collect(),
            images: Pictures::default(),
            side: u16::try_from(side).unwrap_or(u16::MAX),
        }
    }

    /// Draws every job of `list` over `background`, the cores taking the
    /// next job as each finishes, and gives each job's pixels in order.
    pub fn draw(&self, list: &DisplayList, jobs: &[Job], background: Color) -> Vec<Vec<u8>> {
        let next = AtomicUsize::new(0);
        let done = Mutex::new(vec![Vec::new(); jobs.len()]);
        let work = |painter: &Mutex<Painter>| {
            let mut painter = painter.lock().unwrap_or_else(|e| e.into_inner());
            let mut canvas = Canvas::new(self.side, self.side, self.images.clone());
            loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(job) = jobs.get(i) else { break };
                // A cut tile, at most one row of them a frame, gets a
                // canvas of its own height.
                if canvas.rows != job.rows {
                    canvas = Canvas::new(self.side, job.rows, self.images.clone());
                }
                let pixels = canvas.draw(&mut painter, list, job.items, job.place, background);
                done.lock().unwrap_or_else(|e| e.into_inner())[i] = pixels;
            }
        };
        // Fewer jobs than cores need fewer helpers; the calling thread is
        // one of them.
        let helpers = self.painters.len().min(jobs.len()).saturating_sub(1);
        std::thread::scope(|s| {
            for painter in &self.painters[1..=helpers] {
                s.spawn(|| work(painter));
            }
            work(&self.painters[0]);
        });
        done.into_inner().unwrap_or_else(|e| e.into_inner())
    }
}

/// Turns premultiplied pixels (each colour already scaled by its alpha,
/// as vello_cpu gives them) into plain ones (as vello gives them).
/// Opaque pixels, nearly all of a page, are left as they are.
fn unpremultiply(pixels: &mut [u8]) {
    for p in pixels.as_chunks_mut::<4>().0 {
        let a = u16::from(p[3]);
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((u16::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Canvas, unpremultiply};
    use crate::draw::Canvas as _;
    use vello::kurbo::{Affine, Rect};
    use vello::peniko::{Color, Fill};

    #[test]
    fn premultiplied_colours_become_plain() {
        let mut px = [128, 64, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0];
        unpremultiply(&mut px);
        assert_eq!(px, [255, 128, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn the_processor_paints_shapes_where_they_go() {
        let mut canvas = Canvas::new(16, 16, Default::default());
        canvas.ctx.reset();
        canvas.ctx.set_paint(Color::WHITE);
        canvas.ctx.fill_rect(&Rect::new(0.0, 0.0, 16.0, 16.0));
        let red = Color::from_rgba8(255, 0, 0, 255);
        let half = Affine::scale(0.5);
        canvas.fill(
            Fill::NonZero,
            half,
            red,
            None,
            &Rect::new(0.0, 0.0, 16.0, 16.0),
        );
        canvas.ctx.flush();
        let px = canvas.pixels();
        let at = |x: usize, y: usize| &px[(y * 16 + x) * 4..][..4];
        assert_eq!(at(2, 2), [255, 0, 0, 255]);
        assert_eq!(at(12, 12), [255, 255, 255, 255]);
    }
}

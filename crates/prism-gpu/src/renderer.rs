// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The renderer: keeps the tiles of one page and draws frames of it.

use crate::atlas::{Atlas, LAYER};
use crate::compose::{Compose, Layer, Quad};
use crate::draw::{Painter, Place};
use crate::gpu::{Error, Gpu};
use crate::helper::{self, Drawn as Shared, Helpers, Job};
use crate::platform;
use prism_paint::{DisplayList, TILE, Tiles};
use prism_text::FontDb;
use std::sync::Arc;
use std::time::Instant;
use vello::kurbo::{Affine, Rect};
use vello::peniko::{Color, Mix};
use vello::wgpu::{self, Texture, TextureFormat, TextureView};
use vello::{AaConfig, AaSupport, RenderParams, RendererOptions, Scene};

/// Rows of tiles above and below the screen drawn ahead of time, in frames
/// that had nothing else to draw.
const AHEAD: f32 = 1.0;

/// A frame with at least this many tiles to draw shares them out to the
/// helpers, if there are any. A 1280x800 screen shows 20 tiles.
const SHARE_FROM: usize = 32;

/// What a frame took.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Drawn {
    /// Tiles drawn because they came into view.
    pub painted: usize,
    /// Tiles drawn ahead of time, just off the screen.
    pub ahead: usize,
    /// Animations are still running, so the next frame will differ.
    pub moving: bool,
}

pub struct Renderer {
    pre: Instant,
    painter: Painter,
    vello: vello::Renderer,
    /// More software GPUs that draw a big frame's tiles with this one.
    helpers: Helpers,
    scene: Scene,
    /// Where tiles are drawn before they are copied into the atlas.
    scratch: Texture,
    scratch_view: TextureView,
    atlas: Atlas,
    compose: Compose,
    /// The items lifted out of the tiles (fixed and animated boxes, and
    /// what they may pass under), drawn over the page each frame they
    /// change.
    overlay: Option<Overlay>,
    list: Arc<DisplayList>,
    tiles: Tiles,
    /// Some lifted items scroll with the page.
    lifted_scroll: bool,
    /// When the page was first shown: its animations' clock.
    start: Option<Instant>,
    size: [u32; 2],
    scale: f32,
    frame: u64,
}

struct Overlay {
    texture: Texture,
    layers: TextureView,
    /// Drawn, and at this scroll.
    drawn: Option<f32>,
}

impl Renderer {
    /// A renderer for screens of `size` pixels that draws to textures of
    /// `format` (not sRGB). `scale` is how many pixels a CSS pixel is.
    /// `fonts` is the font list the page's text was shaped with.
    pub fn new(
        gpu: &Gpu,
        fonts: Arc<FontDb>,
        format: TextureFormat,
        size: [u32; 2],
        scale: f32,
    ) -> Result<Renderer, Error> {
        let device = &gpu.device;
        let vello = vello::Renderer::new(
            device,
            RendererOptions {
                use_cpu: platform::vello_on_cpu(gpu.is_software()),
                antialiasing_support: AaSupport::area_only(),
                // Its shaders compile on all the processor's cores at once.
                num_init_threads: std::thread::available_parallelism().ok(),
                pipeline_cache: None,
            },
        )
        .map_err(|e| format!("vello: {e}"))?;
        let scratch = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("scratch"),
            size: wgpu::Extent3d {
                width: LAYER,
                height: LAYER,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let size = size.map(|n| n.max(1));
        let (tile, slots) = atlas_for(size, scale);
        let mut renderer = Renderer {
            pre: Instant::now(),
            helpers: Helpers::start(helper::how_many(gpu), &fonts),
            painter: Painter::new(fonts),
            vello,
            scene: Scene::new(),
            scratch_view: scratch.create_view(&Default::default()),
            scratch,
            atlas: Atlas::new(device, tile, slots),
            compose: Compose::new(device, format),
            overlay: None,
            list: Arc::new(DisplayList::default()),
            tiles: Tiles::new(true),
            lifted_scroll: false,
            start: None,
            size,
            scale,
            frame: 0,
        };
        renderer.resize(gpu, size, scale);
        Ok(renderer)
    }

    /// Shows a new display list of the page. Only the tiles that changed
    /// are drawn again. Its animations run from when the first list was
    /// shown.
    pub fn show(&mut self, list: Arc<DisplayList>) {
        let t = Instant::now();
        let n = self.tiles.update(&list);
        if std::env::var("PRISM_TRACE").is_ok() { eprintln!("TRACE show {:.1} ms changed {} items {}", t.elapsed().as_secs_f64()*1e3, n, list.items.len()); }
        self.lifted_scroll = list
            .lifted
            .iter()
            .any(|&i| !list.groups[list.items[i as usize].group as usize].fixed);
        self.list = list;
        self.start.get_or_insert_with(Instant::now);
        if let Some(o) = &mut self.overlay {
            o.drawn = None;
        }
    }

    /// Waits until the helpers are ready, for a timed run.
    pub fn wait_for_helpers(&mut self) {
        self.helpers.wait();
    }

    pub fn list(&self) -> &Arc<DisplayList> {
        &self.list
    }

    /// The screen's new size in pixels, and how many pixels a CSS pixel
    /// is.
    pub fn resize(&mut self, gpu: &Gpu, size: [u32; 2], scale: f32) {
        let size = size.map(|n| n.max(1));
        let (tile, slots) = atlas_for(size, scale);
        if tile != self.atlas.tile || slots > self.atlas.slots() {
            self.atlas = Atlas::new(&gpu.device, tile, slots);
            self.tiles = Tiles::new(true);
            self.tiles.update(&self.list);
        }
        if self.overlay.is_none() || size != self.size {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("lifted boxes"),
                size: wgpu::Extent3d {
                    width: size[0],
                    height: size[1],
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let layers = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            self.overlay = Some(Overlay {
                texture,
                layers,
                drawn: None,
            });
        }
        if let Some(o) = &mut self.overlay {
            o.drawn = None;
        }
        self.size = size;
        self.scale = scale;
    }

    /// How many pixels a CSS pixel is, rounded so a tile is a whole number
    /// of pixels.
    pub fn scale(&self) -> f32 {
        self.atlas.tile as f32 / TILE
    }

    /// The farthest the page scrolls down, in CSS pixels.
    pub fn bottom(&self) -> f32 {
        (self.list.size[1] - self.size[1] as f32 / self.scale()).max(0.0)
    }

    /// Draws the page scrolled down by `scroll` CSS pixels to `target`, a
    /// texture of the screen's size, with its animations where they are
    /// now. Draws the tiles that come into view; when there are none,
    /// draws the next ones ahead instead.
    pub fn draw(&mut self, gpu: &Gpu, target: &TextureView, scroll: f32) -> Drawn {
        let time = self.start.map_or(0.0, |s| s.elapsed().as_secs_f32());
        self.draw_at(gpu, target, scroll, time)
    }

    /// [`Renderer::draw`], with the animations `time` seconds in. Once
    /// they are all over, the page settles back into the tiles.
    pub fn draw_at(&mut self, gpu: &Gpu, target: &TextureView, scroll: f32, time: f32) -> Drawn {
        self.pre = Instant::now();
        let moving = self.list.running(time);
        if !moving && self.list.groups.iter().any(|g| g.motion.is_some()) {
            self.show(Arc::new(self.list.settled(time)));
        }
        self.frame += 1;
        let s = self.scale();
        let tile = self.atlas.tile;
        // Whole pixels, so each pixel of a tile lands on one of the screen.
        let offset = (scroll.clamp(0.0, self.bottom()) * s).round();
        let view = [
            0.0,
            offset / s,
            self.size[0] as f32 / s,
            self.size[1] as f32 / s,
        ];
        let shown: Vec<u32> = self.tiles.in_view(view).collect();
        for &t in &shown {
            self.atlas.find(t, self.frame);
        }
        let painted = self.tiles.to_paint(view);
        let ahead = match painted.is_empty() {
            true => self.tiles.to_paint([
                view[0],
                view[1] - AHEAD * TILE,
                view[2],
                view[3] + 2.0 * AHEAD * TILE,
            ]),
            false => Vec::new(),
        };
        let mut drawing = painted.clone();
        drawing.extend(&ahead);
        // While tiles come into view, the screen's bottom edge is where
        // drawing them can stop; tiles drawn ahead are drawn whole.
        let bottom = ahead.is_empty().then_some(offset + self.size[1] as f32);
        if std::env::var("PRISM_TRACE").is_ok() { eprintln!("TRACE pre {:.1}", self.pre.elapsed().as_secs_f64()*1e3); }
        let t0 = Instant::now();
        self.draw_tiles(gpu, &drawing, bottom);
        gpu.wait();
        let t1 = Instant::now();
        self.draw_overlay(gpu, offset / s, time, moving);
        gpu.wait();
        let t2 = Instant::now();

        let quads: Vec<Quad> = shown
            .iter()
            .filter_map(|&t| {
                let slot = self.atlas.find(t, self.frame)?;
                let [x, y, ..] = self.tiles.rect(t);
                let [sx, sy, layer] = self.atlas.origin(slot).map(|n| n as f32);
                let t = tile as f32;
                Some([x * s, y * s - offset, t, t, sx, sy, layer, 0.0])
            })
            .collect();
        let over = [[
            0.0,
            0.0,
            self.size[0] as f32,
            self.size[1] as f32,
            0.0,
            0.0,
            0.0,
            0.0,
        ]];
        let overlay = self.overlay.as_ref().expect("made by resize");
        let mut layers = vec![Layer {
            pixels: &self.atlas.view,
            quads: &quads,
            blend: false,
        }];
        if !self.list.lifted.is_empty() {
            layers.push(Layer {
                pixels: &overlay.layers,
                quads: &over,
                blend: true,
            });
        }
        self.compose.draw(
            &gpu.device,
            &gpu.queue,
            target,
            self.size,
            self.list.background,
            &layers,
        );
        gpu.wait();
        if std::env::var("PRISM_TRACE").is_ok() {
            eprintln!("TRACE tiles {} drawn {:.1} overlay {:.1} compose {:.1} lifted {}", drawing.len(), (t1-t0).as_secs_f64()*1e3, (t2-t1).as_secs_f64()*1e3, t2.elapsed().as_secs_f64()*1e3, self.list.lifted.len());
        }
        Drawn {
            painted: painted.len(),
            ahead: ahead.len(),
            moving,
        }
    }

    /// Draws tiles with vello, as many at a time as fit in the scratch
    /// texture, and copies them into their atlas slots.
    ///
    /// A tile the screen's `bottom` edge (in pixels down the page) cuts
    /// through is drawn only down to that edge, which on a 1280x800 screen
    /// of 256-pixel tiles is 224 rows fewer for each tile of the last row:
    /// the first frame draws only what shows. Such a tile is then marked
    /// as not painted, so the next frame draws it whole. That frame's cut
    /// tiles are all it has to draw, and alone they are drawn whole.
    fn draw_tiles(&mut self, gpu: &Gpu, tiles: &[u32], bottom: Option<f32>) {
        let tile = self.atlas.tile;
        // A tile with nothing in it is only the page's background, which
        // the compositor clears the screen to: it needs no drawing and no
        // slot. Its old pixels, if it had any, must no longer show.
        let (blank, tiles): (Vec<u32>, Vec<u32>) =
            tiles.iter().partition(|&&t| self.tiles.items(t).is_empty());
        for t in blank {
            self.atlas.release(t);
        }
        let s = self.scale();
        // How many rows of each tile show above the bottom edge.
        let rows_shown = |t: u32| match bottom {
            Some(b) => ((b - self.tiles.rect(t)[1] * s).ceil().max(1.0) as u32).min(tile),
            None => tile,
        };
        let (mut whole, mut cut, mut shown) = (Vec::new(), Vec::new(), 0);
        for t in tiles {
            match rows_shown(t) {
                rows if rows == tile => whole.push(t),
                rows => {
                    cut.push(t);
                    shown = shown.max(rows);
                }
            }
        }
        if whole.is_empty() {
            whole = std::mem::take(&mut cut);
        }
        let whole = self.share(gpu, whole);
        let most = LAYER / tile;
        for batch in whole.chunks((most * most) as usize) {
            // Vello draws every pixel of the area it is given, so the
            // tiles are laid out in it with as few empty cells as can be.
            self.draw_batch(gpu, batch, cells(batch.len() as u32, most), tile);
        }
        // The cut tiles go side by side in one row, as tall as the
        // tallest of them shows.
        for batch in cut.chunks(most as usize) {
            self.draw_batch(gpu, batch, batch.len() as u32, shown);
        }
        for t in cut {
            self.tiles.forget(t);
        }
    }

    /// Draws one `batch` of tiles, `per_row` to a row of the scratch
    /// texture, the last row only `last` pixels tall, and copies them into
    /// their atlas slots.
    fn draw_batch(&mut self, gpu: &Gpu, batch: &[u32], per_row: u32, last: u32) {
        let tile = self.atlas.tile;
        let s = f64::from(self.scale());
        let mut slots = Vec::with_capacity(batch.len());
        for &t in batch {
            let (slot, old) = self.atlas.place(t, self.frame);
            if let Some(old) = old {
                self.tiles.forget(old);
            }
            slots.push(slot);
        }
        self.scene.reset();
        let tiles = batch
            .iter()
            .map(|&t| (self.tiles.rect(t), self.tiles.items(t)));
        encode(
            &mut self.scene,
            &mut self.painter,
            &self.list,
            tiles,
            per_row,
            tile,
            s,
        );
        let n = batch.len() as u32;
        let rows = n.div_ceil(per_row);
        let [r, g, b, a] = self.list.background;
        let rendered = self.vello.render_to_texture(
            &gpu.device,
            &gpu.queue,
            &self.scene,
            &self.scratch_view,
            &RenderParams {
                base_color: Color::from_rgba8(r, g, b, a),
                width: n.min(per_row) * tile,
                height: (rows - 1) * tile + last,
                antialiasing_method: AaConfig::Area,
            },
        );
        if let Err(e) = rendered {
            eprintln!("prism-gpu: drawing tiles failed: {e}");
            return;
        }
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        for (i, slot) in slots.into_iter().enumerate() {
            let [x, y, z] = self.atlas.origin(slot);
            let i = i as u32;
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.scratch,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: i % per_row * tile,
                        y: i / per_row * tile,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: tile,
                    height: tile,
                    depth_or_array_layers: 1,
                },
            );
        }
        gpu.queue.submit([encoder.finish()]);
    }

    /// Shares a frame's `whole` tiles out to the helpers when there are
    /// enough of them, draws this GPU's share at the same time, and copies
    /// the helpers' pixels into the atlas. Gives back the tiles still to
    /// draw: all of them when there was no sharing, and otherwise none.
    fn share(&mut self, gpu: &Gpu, whole: Vec<u32>) -> Vec<u32> {
        self.helpers.collect();
        let n = self.helpers.ready.len();
        if n == 0 || whole.len() < SHARE_FROM {
            return whole;
        }
        let tile = self.atlas.tile;
        let most = LAYER / tile;
        // Each helper draws no more than its scratch texture holds.
        let each = whole.len().div_ceil(n + 1).min((most * most) as usize);
        let (mine, theirs) = whole.split_at(whole.len() - (each * n).min(whole.len() - each));
        let jobs: Vec<Vec<Job>> = theirs
            .chunks(each)
            .map(|c| {
                let job = |&t: &u32| (t, self.tiles.rect(t), self.tiles.items(t).to_vec());
                c.iter().map(job).collect()
            })
            .collect();
        let (list, s) = (self.list.clone(), f64::from(self.scale()));
        let mut helpers = std::mem::take(&mut self.helpers.ready);
        let drawn: Vec<Result<Shared, Error>> = std::thread::scope(|scope| {
            let list = &list;
            let t = Instant::now();
            let running: Vec<_> = helpers
                .iter_mut()
                .zip(&jobs)
                .map(|(h, jobs)| scope.spawn(move || { let t = Instant::now(); let r = h.draw(list, jobs, tile, s); if std::env::var("PRISM_TRACE").is_ok() { eprintln!("TRACE helper {} tiles {:.1} ms", jobs.len(), t.elapsed().as_secs_f64()*1e3); } r }))
                .collect();
            for batch in mine.chunks((most * most) as usize) {
                self.draw_batch(gpu, batch, cells(batch.len() as u32, most), tile);
            }
            gpu.wait();
            if std::env::var("PRISM_TRACE").is_ok() { eprintln!("TRACE mine {} tiles {:.1} ms", mine.len(), t.elapsed().as_secs_f64()*1e3); }
            let failed = || Err::<Shared, Error>("a helper stopped".into());
            running
                .into_iter()
                .map(|r| r.join().unwrap_or_else(|_| failed()))
                .collect()
        });
        self.helpers.ready = helpers;
        for (drawn, jobs) in drawn.into_iter().zip(&jobs) {
            match drawn {
                Ok(d) => self.copy_in(gpu, &d),
                // Drawn here instead.
                Err(e) => {
                    eprintln!("prism-gpu: a helper could not draw: {e}");
                    let batch: Vec<u32> = jobs.iter().map(|j| j.0).collect();
                    self.draw_batch(gpu, &batch, cells(batch.len() as u32, most), tile);
                }
            }
        }
        Vec::new()
    }

    /// Copies the tiles a helper drew into their atlas slots.
    fn copy_in(&mut self, gpu: &Gpu, d: &Shared) {
        let tile = self.atlas.tile;
        for (i, &t) in d.tiles.iter().enumerate() {
            let (slot, old) = self.atlas.place(t, self.frame);
            if let Some(old) = old {
                self.tiles.forget(old);
            }
            let [x, y, z] = self.atlas.origin(slot);
            let i = i as u32;
            let offset = (i / d.per_row) * tile * d.stride + (i % d.per_row) * tile * 4;
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z },
                    aspect: wgpu::TextureAspect::All,
                },
                &d.pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: u64::from(offset),
                    bytes_per_row: Some(d.stride),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: tile,
                    height: tile,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Draws the lifted items at `scroll` and `time`, if they changed:
    /// while animations are `moving`, and when the page scrolled under
    /// items that scroll with it.
    fn draw_overlay(&mut self, gpu: &Gpu, scroll: f32, time: f32, moving: bool) {
        let Some(overlay) = &mut self.overlay else {
            return;
        };
        let same = match overlay.drawn {
            Some(at) => !moving && (at == scroll || !self.lifted_scroll),
            None => false,
        };
        if same || self.list.lifted.is_empty() {
            return;
        }
        overlay.drawn = Some(scroll);
        self.scene.reset();
        let place = Place {
            to: Affine::scale(f64::from(self.atlas.tile as f32 / TILE)),
            scroll,
            time,
            area: Rect::new(0.0, 0.0, f64::from(self.size[0]), f64::from(self.size[1])),
        };
        let items = self.list.lifted.iter().copied();
        self.painter.draw(&mut self.scene, &self.list, items, place);
        let view = overlay.texture.create_view(&Default::default());
        let rendered = self.vello.render_to_texture(
            &gpu.device,
            &gpu.queue,
            &self.scene,
            &view,
            &RenderParams {
                base_color: Color::TRANSPARENT,
                width: self.size[0],
                height: self.size[1],
                antialiasing_method: AaConfig::Area,
            },
        );
        if let Err(e) = rendered {
            eprintln!("prism-gpu: drawing lifted boxes failed: {e}");
        }
    }
}

/// Puts `tiles` (where each is on the page, and its items) into `scene`,
/// `per_row` to a row of `tile`-pixel cells at `s` pixels per CSS pixel,
/// each clipped to its cell.
pub(crate) fn encode<'a>(
    scene: &mut Scene,
    painter: &mut Painter,
    list: &DisplayList,
    tiles: impl Iterator<Item = ([f32; 4], &'a [u32])>,
    per_row: u32,
    tile: u32,
    s: f64,
) {
    for (i, (rect, items)) in tiles.enumerate() {
        let cell = [i as u32 % per_row, i as u32 / per_row].map(|n| f64::from(n * tile));
        let side = f64::from(tile);
        let [x, y, ..] = rect.map(f64::from);
        let to =
            Affine::translate((cell[0], cell[1])) * Affine::scale(s) * Affine::translate((-x, -y));
        let clip = Rect::new(cell[0], cell[1], cell[0] + side, cell[1] + side);
        scene.push_layer(Mix::Clip, 1.0, Affine::IDENTITY, &clip);
        let place = Place {
            to,
            scroll: 0.0,
            time: 0.0,
            area: clip,
        };
        painter.draw(scene, list, items.iter().copied(), place);
        scene.pop_layer();
    }
}

/// How many of `n` tiles to put in each row of the scratch texture, which
/// takes at most `most` across and `most` down: the fewest cells in all,
/// and of those the squarest shape. For 20 tiles that is 5 rows of 4, not
/// 3 rows of 8 with 4 cells drawn for nothing.
pub(crate) fn cells(n: u32, most: u32) -> u32 {
    let n = n.max(1);
    (1..=most.min(n))
        .filter(|&across| n.div_ceil(across) <= most)
        .min_by_key(|&across| {
            let rows = n.div_ceil(across);
            (across * rows, across.abs_diff(rows))
        })
        .unwrap_or(most)
}

/// How big the tiles of the atlas are for a screen of `size` pixels and
/// `scale` pixels to a CSS pixel, and how many it needs: room for the
/// screen's tiles, the rows ahead above and below, and as many again to
/// keep tiles scrolled past.
fn atlas_for(size: [u32; 2], scale: f32) -> (u32, u32) {
    let tile = ((TILE * scale).round() as u32).clamp(16, LAYER);
    let [cols, rows] = size.map(|n| n.div_ceil(tile) + 1);
    (tile, 2 * cols * (rows + 2 * AHEAD as u32))
}

#[cfg(test)]
mod tests {
    use super::cells;

    #[test]
    fn tiles_fill_the_drawn_area() {
        assert_eq!(cells(20, 8), 4);
        assert_eq!(cells(1, 8), 1);
        assert_eq!(cells(7, 8) * 7_u32.div_ceil(cells(7, 8)), 7);
        assert_eq!(cells(64, 8), 8);
        assert_eq!(cells(0, 8), 1);
        for n in 1..=64 {
            let across = cells(n, 8);
            assert!(across <= 8 && n.div_ceil(across) <= 8, "{n} tiles");
        }
    }
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The renderer: keeps the tiles of one page and draws frames of it.

use crate::atlas::{Atlas, LAYER};
use crate::compose::{Compose, Layer, Quad};
use crate::cpu::{Job, Lane};
use crate::draw::{Painter, Place};
use crate::gpu::{Error, Gpu};
use crate::platform;
use prism_paint::{DisplayList, TILE, Tiles};
use prism_text::FontDb;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use vello::kurbo::{Affine, Rect};
use vello::peniko::{Color, Fill};
use vello::wgpu::{self, Texture, TextureFormat, TextureView};
use vello::{AaConfig, AaSupport, RenderParams, RendererOptions, Scene};

/// Rows of tiles above and below the screen drawn ahead of time, in frames
/// that had nothing else to draw.
const AHEAD: f32 = 1.0;

/// How long a tile took to draw on this computer, in seconds, on the
/// graphics card and on the processor: measured once each, the first
/// times tiles are drawn, then used to choose. This is Calibrate's way:
/// time both, keep the faster.
static LANES: Mutex<[Option<f64>; 2]> = Mutex::new([None, None]);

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
    painter: Painter,
    /// Draws tiles on the processor's cores; made the first time it is
    /// chosen.
    lane: Option<Lane>,
    vello: vello::Renderer,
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
    /// Where on the screen the lifted items were drawn (x, y, width,
    /// height in pixels), the texture's top-left corner holding them; none
    /// when none of them shows.
    area: Option<[u32; 4]>,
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
            painter: Painter::new(fonts),
            lane: None,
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
        self.tiles.update(&list);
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
            self.lane = None;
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
                area: None,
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
        self.draw_tiles(gpu, &drawing, bottom);
        self.draw_overlay(gpu, offset / s, time, moving);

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
        let overlay = self.overlay.as_ref().expect("made by resize");
        let over = overlay.area.map(|a| {
            let [x, y, w, h] = a.map(|n| n as f32);
            [x, y, w, h, 0.0, 0.0, 0.0, 0.0]
        });
        let mut layers = vec![Layer {
            pixels: &self.atlas.view,
            quads: &quads,
            blend: false,
        }];
        if let (false, Some(over)) = (self.list.lifted.is_empty(), &over) {
            layers.push(Layer {
                pixels: &overlay.layers,
                quads: std::slice::from_ref(over),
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
        // A tile with nothing in it is only the page's background, which
        // the compositor clears the screen to: it needs no drawing and no
        // slot. Its old pixels, if it had any, must no longer show.
        let (blank, tiles): (Vec<u32>, Vec<u32>) =
            tiles.iter().partition(|&&t| self.tiles.items(t).is_empty());
        for t in blank {
            self.atlas.release(t);
        }
        if tiles.is_empty() {
            return;
        }
        let on_cpu = on_cpu(gpu);
        let start = Instant::now();
        match on_cpu {
            true => self.draw_on_cpu(gpu, &tiles, bottom),
            false => self.draw_on_gpu(gpu, &tiles, bottom),
        }
        // Each lane is timed once, on a frame with enough tiles to tell.
        let mut lanes = LANES.lock().unwrap_or_else(|e| e.into_inner());
        let lane = &mut lanes[usize::from(on_cpu)];
        if lane.is_none() && tiles.len() >= 4 && gpu.is_software() {
            gpu.wait();
            *lane = Some(start.elapsed().as_secs_f64() / tiles.len() as f64);
        }
    }

    /// Draws tiles on the processor's cores, one tile to a core at a time,
    /// and copies their pixels into their atlas slots. Tiles the screen's
    /// edge cuts are drawn only down to it, as on the graphics card.
    fn draw_on_cpu(&mut self, gpu: &Gpu, tiles: &[u32], bottom: Option<f32>) {
        let tile = self.atlas.tile;
        let s = f64::from(self.scale());
        let (whole, cut) = self.split(tiles, bottom);
        let todo: Vec<(u32, u32)> = whole
            .iter()
            .map(|&t| (t, tile))
            .chain(cut.iter().copied())
            .collect();
        let lane = self
            .lane
            .get_or_insert_with(|| Lane::new(&self.painter, tile));
        let jobs: Vec<Job> = todo
            .iter()
            .map(|&(t, rows)| {
                let [x, y, ..] = self.tiles.rect(t).map(f64::from);
                let place = Place {
                    to: Affine::scale(s) * Affine::translate((-x, -y)),
                    scroll: 0.0,
                    time: 0.0,
                    area: Rect::new(0.0, 0.0, f64::from(tile), f64::from(rows)),
                };
                Job {
                    items: self.tiles.items(t),
                    place,
                    rows: rows as u16,
                }
            })
            .collect();
        let [r, g, b, a] = self.list.background;
        let drawn = lane.draw(&self.list, &jobs, Color::from_rgba8(r, g, b, a));
        drop(jobs);
        for (&(t, rows), pixels) in todo.iter().zip(drawn) {
            let (slot, old) = self.atlas.place(t, self.frame);
            if let Some(old) = old {
                self.tiles.forget(old);
            }
            let [x, y, z] = self.atlas.origin(slot);
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z },
                    aspect: wgpu::TextureAspect::All,
                },
                &pixels,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * tile),
                    rows_per_image: Some(rows),
                },
                wgpu::Extent3d {
                    width: tile,
                    height: rows,
                    depth_or_array_layers: 1,
                },
            );
        }
        for (t, _) in cut {
            self.tiles.forget(t);
        }
    }

    /// Splits `tiles` into those drawn whole and those the screen's
    /// `bottom` edge cuts, with how many of their rows show; see
    /// [`Renderer::draw_tiles`]. When every tile is cut, all are whole.
    fn split(&self, tiles: &[u32], bottom: Option<f32>) -> (Vec<u32>, Vec<(u32, u32)>) {
        let tile = self.atlas.tile;
        let s = self.scale();
        let rows_shown = |t: u32| match bottom {
            Some(b) => ((b - self.tiles.rect(t)[1] * s).ceil().max(1.0) as u32).min(tile),
            None => tile,
        };
        let (mut whole, mut cut) = (Vec::new(), Vec::new());
        for &t in tiles {
            match rows_shown(t) {
                rows if rows == tile => whole.push(t),
                rows => cut.push((t, rows)),
            }
        }
        if whole.is_empty() {
            return (cut.into_iter().map(|c| c.0).collect(), Vec::new());
        }
        (whole, cut)
    }

    /// Draws tiles with vello on the graphics card; see
    /// [`Renderer::draw_tiles`].
    fn draw_on_gpu(&mut self, gpu: &Gpu, tiles: &[u32], bottom: Option<f32>) {
        let tile = self.atlas.tile;
        let (whole, cut) = self.split(tiles, bottom);
        let shown = cut.iter().map(|c| c.1).max().unwrap_or(tile);
        let cut: Vec<u32> = cut.into_iter().map(|c| c.0).collect();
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
        self.scene.reset();
        let mut slots = Vec::with_capacity(batch.len());
        for (i, &t) in batch.iter().enumerate() {
            let (slot, old) = self.atlas.place(t, self.frame);
            if let Some(old) = old {
                self.tiles.forget(old);
            }
            slots.push(slot);
            let cell = [i as u32 % per_row, i as u32 / per_row].map(|n| f64::from(n * tile));
            let side = f64::from(tile);
            let [x, y, ..] = self.tiles.rect(t).map(f64::from);
            let to = Affine::translate((cell[0], cell[1]))
                * Affine::scale(s)
                * Affine::translate((-x, -y));
            let clip = Rect::new(cell[0], cell[1], cell[0] + side, cell[1] + side);
            self.scene
                .push_clip_layer(Fill::NonZero, Affine::IDENTITY, &clip);
            let place = Place {
                to,
                scroll: 0.0,
                time: 0.0,
                area: clip,
            };
            self.painter.draw(
                &mut self.scene,
                &self.list,
                self.tiles.items(t).iter().copied(),
                place,
            );
            self.scene.pop_layer();
        }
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
        // Vello draws every pixel it is given, so only the part of the
        // screen the lifted items can cover is drawn: on a tall screen,
        // a fixed bar is a sliver of it.
        let s = self.atlas.tile as f32 / TILE;
        overlay.area = lifted_area(&self.list, scroll, time, s, self.size);
        let Some([x, y, width, height]) = overlay.area else {
            return;
        };
        self.scene.reset();
        let place = Place {
            to: Affine::translate((-f64::from(x), -f64::from(y))) * Affine::scale(f64::from(s)),
            scroll,
            time,
            area: Rect::new(0.0, 0.0, f64::from(width), f64::from(height)),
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
                width,
                height,
                antialiasing_method: AaConfig::Area,
            },
        );
        if let Err(e) = rendered {
            eprintln!("prism-gpu: drawing lifted boxes failed: {e}");
        }
    }
}

/// The part of a screen of `size` pixels that `list`'s lifted items can
/// cover at `scroll` and `time`, `s` pixels to a CSS pixel: x, y, width
/// and height in whole pixels, one more all round for the soft edges
/// shapes are drawn with. None if none of them shows.
fn lifted_area(
    list: &DisplayList,
    scroll: f32,
    time: f32,
    s: f32,
    size: [u32; 2],
) -> Option<[u32; 4]> {
    // Left, top, right and bottom edges, in CSS pixels.
    let mut edges = [
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ];
    for &i in &list.lifted {
        if let Some([x, y, w, h]) = list.on_screen(&list.items[i as usize], scroll, time) {
            edges = [
                edges[0].min(x),
                edges[1].min(y),
                edges[2].max(x + w),
                edges[3].max(y + h),
            ];
        }
    }
    let [l, t, r, b] = edges.map(|v| v * s);
    let screen = size.map(|n| n as f32);
    let x0 = (l.floor() - 1.0).clamp(0.0, screen[0]);
    let y0 = (t.floor() - 1.0).clamp(0.0, screen[1]);
    let x1 = (r.ceil() + 1.0).clamp(0.0, screen[0]);
    let y1 = (b.ceil() + 1.0).clamp(0.0, screen[1]);
    // Not a number anywhere gives an empty area.
    (x1 > x0 && y1 > y0).then(|| [x0, y0, x1 - x0, y1 - y0].map(|v| v as u32))
}

/// Whether tiles are drawn on the processor rather than the graphics
/// card. Only a software graphics card, itself running on the processor,
/// can lose to it; there each lane is tried once and the faster kept.
/// `PRISM_LANE=cpu` or `PRISM_LANE=gpu` picks one.
fn on_cpu(gpu: &Gpu) -> bool {
    match std::env::var("PRISM_LANE").as_deref() {
        Ok("cpu") => return true,
        Ok("gpu") => return false,
        _ => {}
    }
    if !gpu.is_software() {
        return false;
    }
    match *LANES.lock().unwrap_or_else(|e| e.into_inner()) {
        [_, None] => true,
        [None, _] => false,
        [Some(card), Some(cores)] => cores < card,
    }
}

/// How many of `n` tiles to put in each row of the scratch texture, which
/// takes at most `most` across and `most` down: the fewest cells in all,
/// and of those the squarest shape. For 20 tiles that is 5 rows of 4, not
/// 3 rows of 8 with 4 cells drawn for nothing.
fn cells(n: u32, most: u32) -> u32 {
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
    use super::{cells, lifted_area};
    use prism_paint::{DisplayList, Group, Item, ItemKind};

    #[test]
    fn only_the_lifted_items_area_is_drawn() {
        let group = |parent, fixed| Group {
            parent,
            opacity: 1.0,
            clip: None,
            fixed,
            transform: None,
            motion: None,
            moving: false,
        };
        let item = |rect, group| Item {
            rect,
            group,
            kind: ItemKind::Fill([0, 0, 255, 255]),
        };
        let mut list = DisplayList {
            size: [300.0, 3000.0],
            groups: vec![group(u32::MAX, false), group(0, true)],
            items: vec![
                item([0.0, 0.0, 300.0, 3000.0], 0),
                item([10.0, 0.0, 100.0, 20.0], 1),
            ],
            ..DisplayList::default()
        };
        let area = |list: &DisplayList, scroll| lifted_area(list, scroll, 0.0, 2.0, [600, 2000]);
        // Nothing lifted, nothing drawn.
        assert_eq!(area(&list, 0.0), None);
        // A fixed bar: its pixels at twice the size, one more all round,
        // wherever the page is scrolled.
        list.lifted = vec![1];
        assert_eq!(area(&list, 0.0), Some([19, 0, 202, 41]));
        assert_eq!(area(&list, 500.0), Some([19, 0, 202, 41]));
        // A lifted item that scrolled off the screen shows nowhere.
        list.items.push(item([0.0, 100.0, 50.0, 50.0], 0));
        list.lifted = vec![2];
        assert_eq!(area(&list, 0.0), Some([0, 199, 101, 102]));
        assert_eq!(area(&list, 400.0), None);
    }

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

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The renderer: keeps the tiles of one page and draws frames of it.

use crate::atlas::{Atlas, LAYER};
use crate::compose::{Compose, Layer, Quad};
use crate::draw::Painter;
use crate::gpu::{Error, Gpu};
use prism_paint::{DisplayList, TILE, Tiles};
use prism_text::FontDb;
use std::sync::Arc;
use vello::kurbo::{Affine, Rect};
use vello::peniko::{Color, Mix};
use vello::wgpu::{self, Texture, TextureFormat, TextureView};
use vello::{AaConfig, AaSupport, RenderParams, RendererOptions, Scene};

/// Rows of tiles above and below the screen drawn ahead of time, in frames
/// that had nothing else to draw.
const AHEAD: f32 = 1.0;

/// What a frame took.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Drawn {
    /// Tiles drawn because they came into view.
    pub painted: usize,
    /// Tiles drawn ahead of time, just off the screen.
    pub ahead: usize,
}

pub struct Renderer {
    painter: Painter,
    vello: vello::Renderer,
    scene: Scene,
    /// Where tiles are drawn before they are copied into the atlas.
    scratch: Texture,
    scratch_view: TextureView,
    atlas: Atlas,
    compose: Compose,
    /// Fixed boxes, drawn over the page where scrolling does not move
    /// them.
    overlay: Option<Overlay>,
    list: Arc<DisplayList>,
    tiles: Tiles,
    /// The items of fixed groups.
    fixed: Vec<u32>,
    size: [u32; 2],
    scale: f32,
    frame: u64,
}

struct Overlay {
    texture: Texture,
    layers: TextureView,
    drawn: bool,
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
                use_cpu: std::env::var("PRISM_VELLO_CPU").is_ok(),
                antialiasing_support: AaSupport::area_only(),
                num_init_threads: None,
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
            vello,
            scene: Scene::new(),
            scratch_view: scratch.create_view(&Default::default()),
            scratch,
            atlas: Atlas::new(device, tile, slots),
            compose: Compose::new(device, format),
            overlay: None,
            list: Arc::new(DisplayList::default()),
            tiles: Tiles::new(),
            fixed: Vec::new(),
            size,
            scale,
            frame: 0,
        };
        renderer.resize(gpu, size, scale);
        Ok(renderer)
    }

    /// Shows a new display list of the page. Only the tiles that changed
    /// are drawn again.
    pub fn show(&mut self, list: Arc<DisplayList>) {
        self.tiles.update(&list);
        self.fixed = (0..list.items.len() as u32)
            .filter(|&i| list.groups[list.items[i as usize].group as usize].fixed)
            .collect();
        self.list = list;
        if let Some(o) = &mut self.overlay {
            o.drawn = false;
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
            self.tiles = Tiles::new();
            self.tiles.update(&self.list);
        }
        if self.overlay.is_none() || size != self.size {
            let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("fixed boxes"),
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
                drawn: false,
            });
        }
        if let Some(o) = &mut self.overlay {
            o.drawn = false;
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
    /// texture of the screen's size. Draws the tiles that come into view;
    /// when there are none, draws the next ones ahead instead.
    pub fn draw(&mut self, gpu: &Gpu, target: &TextureView, scroll: f32) -> Drawn {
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
        eprintln!("TRACE tiles {}", painted.len());
        let mut drawing = painted.clone();
        drawing.extend(&ahead);
        self.draw_tiles(gpu, &drawing);
        eprintln!("TRACE drew tiles");
        self.draw_overlay(gpu);
        gpu.wait();
        eprintln!("TRACE overlay");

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
        if !self.fixed.is_empty() {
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
        eprintln!("TRACE composed");
        Drawn {
            painted: painted.len(),
            ahead: ahead.len(),
        }
    }

    /// Draws tiles with vello, as many at a time as fit in the scratch
    /// texture, and copies them into their atlas slots.
    fn draw_tiles(&mut self, gpu: &Gpu, tiles: &[u32]) {
        let tile = self.atlas.tile;
        let per_row = LAYER / tile;
        let s = f64::from(self.scale());
        for batch in tiles.chunks((per_row * per_row) as usize) {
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
                    .push_layer(Mix::Clip, 1.0, Affine::IDENTITY, &clip);
                self.painter.draw(
                    &mut self.scene,
                    &self.list,
                    self.tiles.items(t).iter().copied(),
                    to,
                );
                self.scene.pop_layer();
            }
            eprintln!("TRACE scene");
            let n = batch.len() as u32;
            let [r, g, b, a] = self.list.background;
            let rendered = self.vello.render_to_texture(
                &gpu.device,
                &gpu.queue,
                &self.scene,
                &self.scratch_view,
                &RenderParams {
                    base_color: Color::from_rgba8(r, g, b, a),
                    width: n.min(per_row) * tile,
                    height: n.div_ceil(per_row) * tile,
                    antialiasing_method: AaConfig::Area,
                },
            );
            if let Err(e) = rendered {
                eprintln!("prism-gpu: drawing tiles failed: {e}");
                return;
            }
            gpu.wait();
            eprintln!("TRACE rendered");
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
            gpu.wait();
            eprintln!("TRACE copied");
        }
    }

    /// Draws the fixed boxes, if they changed.
    fn draw_overlay(&mut self, gpu: &Gpu) {
        let Some(overlay) = &mut self.overlay else {
            return;
        };
        if overlay.drawn || self.fixed.is_empty() {
            return;
        }
        overlay.drawn = true;
        self.scene.reset();
        let to = Affine::scale(f64::from(self.atlas.tile as f32 / TILE));
        self.painter
            .draw(&mut self.scene, &self.list, self.fixed.iter().copied(), to);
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
            eprintln!("prism-gpu: drawing fixed boxes failed: {e}");
        }
    }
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

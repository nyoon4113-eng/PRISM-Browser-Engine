// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Helpers: more software GPUs that draw tiles at the same time as the
//! renderer's own.
//!
//! A software GPU (Mesa's lavapipe) runs vello's compute shaders on the
//! thread that hands it the work, so it draws on one core however many the
//! computer has. A tall screen shows a hundred tiles or more at once, and
//! drawing them was most of its first frame. So the renderer shares such a
//! frame's tiles out: each helper is a GPU device of its own, with its own
//! vello, that draws its share on its own thread and hands back the
//! pixels, which the renderer copies into its atlas. A graphics card
//! already uses all of itself, so only software GPUs get helpers.

use crate::atlas::LAYER;
use crate::draw::Painter;
use crate::gpu::{Error, Gpu};
use crate::renderer::{cells, encode};
use prism_paint::DisplayList;
use prism_text::FontDb;
use std::sync::Arc;
use std::thread::JoinHandle;
use vello::peniko::Color;
use vello::wgpu::{self, Texture, TextureView};
use vello::{AaConfig, AaSupport, RenderParams, RendererOptions, Scene};

/// One tile to draw: its number, where it is on the page and its items.
pub type Job = (u32, [f32; 4], Vec<u32>);

/// A helper's tiles, drawn `per_row` to a row: rows of `stride` bytes.
pub struct Drawn {
    pub tiles: Vec<u32>,
    pub per_row: u32,
    pub stride: u32,
    pub pixels: Vec<u8>,
}

pub struct Helper {
    gpu: Gpu,
    vello: vello::Renderer,
    painter: Painter,
    scene: Scene,
    scratch: Texture,
    view: TextureView,
}

impl Helper {
    /// A helper on a software GPU of its own. `None` if there is none.
    fn new(fonts: Arc<FontDb>) -> Option<Helper> {
        let gpu = Gpu::new().ok().filter(Gpu::is_software)?;
        let vello = vello::Renderer::new(
            &gpu.device,
            RendererOptions {
                use_cpu: false,
                antialiasing_support: AaSupport::area_only(),
                num_init_threads: None,
                pipeline_cache: None,
            },
        )
        .ok()?;
        let scratch = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("helper scratch"),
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
        Some(Helper {
            view: scratch.create_view(&Default::default()),
            scratch,
            gpu,
            vello,
            painter: Painter::new(fonts),
            scene: Scene::new(),
        })
    }

    /// Draws `jobs` (no more than fit in the scratch texture) as tiles
    /// `tile` pixels wide at `scale` pixels per CSS pixel, and reads the
    /// pixels back.
    pub fn draw(
        &mut self,
        list: &DisplayList,
        jobs: &[Job],
        tile: u32,
        scale: f64,
    ) -> Result<Drawn, Error> {
        let n = jobs.len() as u32;
        let per_row = cells(n, LAYER / tile);
        let [w, h] = [n.min(per_row) * tile, n.div_ceil(per_row) * tile];
        self.scene.reset();
        let tiles = jobs
            .iter()
            .map(|(_, rect, items)| (*rect, items.as_slice()));
        encode(
            &mut self.scene,
            &mut self.painter,
            list,
            tiles,
            per_row,
            tile,
            scale,
        );
        let [r, g, b, a] = list.background;
        self.vello.render_to_texture(
            &self.gpu.device,
            &self.gpu.queue,
            &self.scene,
            &self.view,
            &RenderParams {
                base_color: Color::from_rgba8(r, g, b, a),
                width: w,
                height: h,
                antialiasing_method: AaConfig::Area,
            },
        )?;
        let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("helper read back"),
            size: u64::from(stride * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            self.scratch.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        self.gpu.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.gpu.wait();
        let pixels = slice.get_mapped_range().to_vec();
        Ok(Drawn {
            tiles: jobs.iter().map(|j| j.0).collect(),
            per_row,
            stride,
            pixels,
        })
    }
}

/// Helpers that are made on threads of their own, so making them (vello
/// compiles its shaders for each) never holds up a frame. Each is used
/// once it is ready.
#[derive(Default)]
pub struct Helpers {
    coming: Vec<JoinHandle<Option<Helper>>>,
    pub ready: Vec<Helper>,
}

impl Helpers {
    /// Starts making `n` helpers.
    pub fn start(n: usize, fonts: &Arc<FontDb>) -> Helpers {
        let coming = (0..n)
            .map(|_| {
                let fonts = fonts.clone();
                std::thread::spawn(move || Helper::new(fonts))
            })
            .collect();
        Helpers {
            coming,
            ready: Vec::new(),
        }
    }

    /// Moves the helpers that are made into `ready`.
    pub fn collect(&mut self) {
        let (done, coming) = std::mem::take(&mut self.coming)
            .into_iter()
            .partition(JoinHandle::is_finished);
        self.coming = coming;
        let made = done.into_iter().filter_map(|h| h.join().ok().flatten());
        self.ready.extend(made);
    }

    /// Waits until every helper is made: for a timed run, where the first
    /// frame should not depend on how fast the shaders compiled.
    pub fn wait(&mut self) {
        let made = self
            .coming
            .drain(..)
            .filter_map(|h| h.join().ok().flatten());
        self.ready.extend(made);
    }
}

/// How many helpers a GPU gets: none for a graphics card, and for a
/// software GPU one per core beyond the first, at most three.
pub fn how_many(gpu: &Gpu) -> usize {
    match gpu.is_software() && crate::platform::helpers() {
        true => std::thread::available_parallelism().map_or(0, |n| (n.get() - 1).min(3)),
        false => 0,
    }
}

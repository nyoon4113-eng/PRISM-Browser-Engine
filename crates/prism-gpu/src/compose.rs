// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The compositing pass: puts kept pixels on the screen, see
//! `compose.wgsl`.

use prism_paint::Rgba;
use vello::wgpu::{self, Device, TextureFormat, TextureView};

/// A rectangle of pixels to copy: where on the screen (x, y, width,
/// height) and where from (x, y, layer, unused).
pub type Quad = [f32; 8];

/// Rectangles copied from one texture.
pub struct Layer<'a> {
    pub pixels: &'a TextureView,
    pub quads: &'a [Quad],
    /// Whether it is see-through, so it blends with what is below.
    pub blend: bool,
}

pub struct Compose {
    opaque: wgpu::RenderPipeline,
    blended: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    screen: wgpu::Buffer,
    quads: wgpu::Buffer,
}

const QUAD_BYTES: u64 = std::mem::size_of::<Quad>() as u64;

impl Compose {
    /// A pass that draws to textures of `format`, which must not be sRGB:
    /// vello's pixels are already sRGB.
    pub fn new(device: &Device, format: TextureFormat) -> Compose {
        let module = device.create_shader_module(wgpu::include_wgsl!("compose.wgsl"));
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("compose"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("compose"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("compose"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vertex"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: QUAD_BYTES,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4],
                    })],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleStrip,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fragment"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        Compose {
            opaque: pipeline(None),
            blended: pipeline(Some(wgpu::BlendState::ALPHA_BLENDING)),
            screen: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("screen"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            quads: quads_buffer(device, 64),
            layout,
        }
    }

    /// Clears `target` to `background`, then copies each layer's quads
    /// onto it, in order.
    pub fn draw(
        &mut self,
        device: &Device,
        queue: &wgpu::Queue,
        target: &TextureView,
        size: [u32; 2],
        background: Rgba,
        layers: &[Layer],
    ) {
        let all: Vec<Quad> = layers
            .iter()
            .flat_map(|l| l.quads.iter().copied())
            .collect();
        if self.quads.size() < all.len() as u64 * QUAD_BYTES {
            self.quads = quads_buffer(device, all.len().next_power_of_two() as u64);
        }
        if !all.is_empty() {
            queue.write_buffer(&self.quads, 0, &bytes(all.iter().flatten()));
        }
        let screen = [size[0] as f32, size[1] as f32, 0.0, 0.0];
        queue.write_buffer(&self.screen, 0, &bytes(&screen));
        let groups: Vec<wgpu::BindGroup> = layers
            .iter()
            .map(|l| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("compose"),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.screen.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(l.pixels),
                        },
                    ],
                })
            })
            .collect();
        let [r, g, b, a] = background.map(|c| f64::from(c) / 255.0);
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("compose"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_vertex_buffer(0, self.quads.slice(..));
            let mut first = 0;
            for (layer, group) in layers.iter().zip(&groups) {
                let n = layer.quads.len() as u32;
                if n > 0 {
                    pass.set_pipeline(match layer.blend {
                        true => &self.blended,
                        false => &self.opaque,
                    });
                    pass.set_bind_group(0, group, &[]);
                    pass.draw(0..4, first..first + n);
                }
                first += n;
            }
        }
        queue.submit([encoder.finish()]);
    }
}

fn quads_buffer(device: &Device, quads: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("quads"),
        size: quads * QUAD_BYTES,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn bytes<'a>(floats: impl IntoIterator<Item = &'a f32>) -> Vec<u8> {
    floats.into_iter().flat_map(|f| f.to_ne_bytes()).collect()
}

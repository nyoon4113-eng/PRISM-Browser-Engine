// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding a GPU and talking to it.

use crate::platform;
use vello::wgpu::{
    self, Adapter, Device, DeviceType, Instance, InstanceDescriptor, Queue, Surface, Texture,
};

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// A graphics card, or a software one, ready to draw.
pub struct Gpu {
    pub instance: Instance,
    pub adapter: Adapter,
    pub device: Device,
    pub queue: Queue,
}

impl Gpu {
    /// A GPU for drawing off screen.
    pub fn new() -> Result<Gpu, Error> {
        Gpu::open(Gpu::instance(), None)
    }

    /// The instance every surface and GPU of PRISM's comes from.
    pub fn instance() -> Instance {
        Instance::new(InstanceDescriptor {
            backends: platform::backends(),
            ..InstanceDescriptor::new_without_display_handle()
        })
    }

    /// A GPU that can draw to `surface`. A graphics card is tried first,
    /// then the system's software renderer (WARP on Windows), so the page
    /// shows even on a computer without one. Set `PRISM_GPU=software` to
    /// skip the card.
    pub fn open(instance: Instance, surface: Option<&Surface>) -> Result<Gpu, Error> {
        let software = std::env::var("PRISM_GPU").is_ok_and(|v| v == "software");
        let ask = |force_fallback_adapter| {
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter,
                compatible_surface: surface,
                // Pages never see the card's limits, so there is nothing
                // to hide.
                apply_limit_buckets: false,
            }))
        };
        let adapter = match software {
            true => ask(true),
            false => ask(false).or_else(|_| ask(true)),
        }
        .map_err(|_| "no GPU found, not even a software one")?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("prism"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default().using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            }))?;
        Ok(Gpu {
            instance,
            adapter,
            device,
            queue,
        })
    }

    /// What it is: the card's name, the graphics API, and whether it is a
    /// software renderer.
    pub fn describe(&self) -> String {
        let info = self.adapter.get_info();
        let kind = match info.device_type {
            DeviceType::Cpu => "software",
            DeviceType::IntegratedGpu => "integrated",
            DeviceType::DiscreteGpu => "graphics card",
            _ => "other",
        };
        format!("{} ({:?}, {kind})", info.name, info.backend)
    }

    /// Whether it draws with the processor instead of a graphics card.
    pub fn is_software(&self) -> bool {
        self.adapter.get_info().device_type == DeviceType::Cpu
    }

    /// Waits until the GPU has done all the work it was given.
    pub fn wait(&self) {
        // It only fails when the GPU is gone; the next use reports that.
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
    }
}

/// Reads the pixels of an RGBA texture back from the GPU, row by row.
pub fn read_pixels(gpu: &Gpu, texture: &Texture) -> Vec<[u8; 4]> {
    let [w, h] = [texture.width(), texture.height()];
    // Rows are copied in steps of 256 bytes.
    let stride = (w * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read back"),
        size: u64::from(stride * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    gpu.wait();
    let bytes = slice.get_mapped_range().expect("mapped by the wait");
    bytes
        .chunks(stride as usize)
        .flat_map(|row| row[..(w * 4) as usize].as_chunks::<4>().0.iter().copied())
        .collect()
}

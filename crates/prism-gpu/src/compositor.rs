// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The compositor thread: owns a window's surface and a renderer, and
//! draws a frame whenever the page changes or scrolls. Scrolling glides
//! toward where it was asked to go, a step each frame, and the screen's
//! refresh paces the frames, so it moves at the screen's rate (60 frames a
//! second on most screens) however busy the rest of the browser is. CSS
//! animations of opacity and transform run here too, a frame each refresh,
//! without the page being styled or laid out again.

use crate::gpu::{Error, Gpu};
use crate::renderer::Renderer;
use prism_paint::DisplayList;
use prism_text::FontDb;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use vello::wgpu::{self, Surface, SurfaceTarget, TextureFormat};

/// What the compositor is told.
#[derive(Debug, Clone)]
pub enum Msg {
    /// A new display list of the page.
    Show(Arc<DisplayList>),
    /// Scroll down by this many CSS pixels (up when negative).
    ScrollBy(f32),
    /// Scroll to this many CSS pixels from the top.
    ScrollTo(f32),
    /// The window's new size in pixels, and how many pixels a CSS pixel
    /// is.
    Resize([u32; 2], f32),
    /// The window needs drawing again.
    Redraw,
}

/// How much of the way to where it is going scrolling moves each frame.
const GLIDE: f32 = 0.35;

/// A compositor thread drawing to one window.
pub struct Compositor {
    tx: Option<Sender<Msg>>,
    thread: Option<JoinHandle<()>>,
    gpu: String,
    /// How far down the page is, in CSS pixels, as the bits of an `f32`.
    scroll: Arc<AtomicU32>,
}

impl Compositor {
    /// Starts drawing to `window`, of `size` pixels and `scale` pixels to
    /// a CSS pixel. The window must outlive the compositor.
    pub fn start(
        window: impl Into<SurfaceTarget<'static>>,
        size: [u32; 2],
        scale: f32,
        fonts: Arc<FontDb>,
    ) -> Result<Compositor, Error> {
        let instance = Gpu::instance();
        let surface = instance.create_surface(window)?;
        let gpu = Gpu::open(instance, Some(&surface))?;
        // Vello's pixels are sRGB already, so the screen must not convert
        // them again: draw to a plain view of an sRGB screen.
        let caps = surface.get_capabilities(&gpu.adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or(caps.formats.first().copied())
            .ok_or("the window cannot be drawn to")?;
        let plain = format.remove_srgb_suffix();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size[0].max(1),
            height: size[1].max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            color_space: Default::default(),
            alpha_mode: caps.alpha_modes[0],
            view_formats: match plain == format {
                true => vec![],
                false => vec![plain],
            },
        };
        surface.configure(&gpu.device, &config);
        let renderer = Renderer::new(&gpu, fonts, plain, size, scale)?;
        let describe = gpu.describe();
        let (tx, rx) = channel();
        let scroll = Arc::new(AtomicU32::new(0));
        let screen = Screen {
            gpu,
            surface,
            config,
            plain,
            renderer,
            scroll: scroll.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("compositor".into())
            .spawn(move || screen.run(rx))?;
        Ok(Compositor {
            tx: Some(tx),
            thread: Some(thread),
            gpu: describe,
            scroll,
        })
    }

    /// Tells the compositor something.
    pub fn send(&self, msg: Msg) {
        if let Some(tx) = &self.tx {
            // It only stops when this is dropped.
            let _ = tx.send(msg);
        }
    }

    /// A sender for other threads, such as the one laying pages out.
    pub fn sender(&self) -> Sender<Msg> {
        self.tx.clone().expect("taken only when dropped")
    }

    /// How far down the page the last frame showed, in CSS pixels.
    pub fn scroll(&self) -> f32 {
        f32::from_bits(self.scroll.load(Relaxed))
    }

    /// The GPU it draws with.
    pub fn gpu(&self) -> &str {
        &self.gpu
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        // Closing the channel stops the thread, once every sender is gone.
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Screen {
    gpu: Gpu,
    surface: Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    plain: TextureFormat,
    renderer: Renderer,
    scroll: Arc<AtomicU32>,
}

impl Screen {
    fn run(mut self, rx: Receiver<Msg>) {
        let (mut at, mut to) = (0.0f32, 0.0f32);
        let mut dirty = true;
        loop {
            // Sleep until told something, unless still gliding or drawing
            // tiles ahead.
            let first = match dirty || at != to {
                true => rx.try_recv().ok(),
                false => match rx.recv() {
                    Ok(msg) => Some(msg),
                    Err(_) => return,
                },
            };
            for msg in first.into_iter().chain(rx.try_iter()) {
                match msg {
                    Msg::Show(list) => self.renderer.show(list),
                    Msg::ScrollBy(dy) => to += dy,
                    Msg::ScrollTo(y) => to = y,
                    Msg::Resize(size, scale) => self.resize(size, scale),
                    Msg::Redraw => {}
                }
            }
            to = to.clamp(0.0, self.renderer.bottom());
            at = match (to - at).abs() < 0.5 {
                true => to,
                false => at + (to - at) * GLIDE,
            };
            self.scroll.store(at.to_bits(), Relaxed);
            let drawn = self.frame(at);
            // Keep drawing while tiles ahead are left to draw, and while
            // animations run.
            dirty = drawn.is_some_and(|d| d.ahead > 0 || d.painted > 0 || d.moving);
        }
    }

    fn resize(&mut self, size: [u32; 2], scale: f32) {
        self.config.width = size[0].max(1);
        self.config.height = size[1].max(1);
        self.surface.configure(&self.gpu.device, &self.config);
        self.renderer.resize(&self.gpu, size, scale);
    }

    /// Draws a frame and shows it, when the screen's refresh comes.
    fn frame(&mut self, scroll: f32) -> Option<crate::Drawn> {
        use wgpu::CurrentSurfaceTexture as Now;
        let frame = match self.surface.get_current_texture() {
            Now::Success(frame) | Now::Suboptimal(frame) => frame,
            Now::Outdated | Now::Lost => {
                self.surface.configure(&self.gpu.device, &self.config);
                return None;
            }
            Now::Timeout | Now::Occluded | Now::Validation => return None,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.plain),
            ..Default::default()
        });
        let drawn = self.renderer.draw(&self.gpu, &view, scroll);
        self.gpu.queue.present(frame);
        Some(drawn)
    }
}

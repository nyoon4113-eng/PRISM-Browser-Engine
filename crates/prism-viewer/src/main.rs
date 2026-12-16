// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The PRISM viewer: opens a saved web page and draws it with PRISM's own
//! engine, from the HTML loader to the GPU.
//!
//! Open a page by naming it (`prism-viewer page.html`) or by dropping it on
//! the window. Scroll with the mouse wheel, the arrow keys, Page Up and
//! Page Down, the space bar, Home and End. F5 reads the page again.
//!
//! Three threads share the work: this one handles the window, the loader
//! runs pages through prism-engine (scripts, style, layout, paint), and the
//! compositor draws. A slow layout never holds up scrolling.
//!
//! `prism-viewer --headless page.html shot.rgba` draws the page with no
//! window instead and times each stage (see [`headless`]).

// Open as a window, with no console behind it.
#![windows_subsystem = "windows"]

mod headless;
mod loader;

use loader::Loader;
use prism_gpu::{Compositor, Msg};
use prism_text::FontDb;
use std::path::PathBuf;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId};

/// How far one notch of the mouse wheel or an arrow key scrolls, in CSS
/// pixels.
const LINE: f32 = 48.0;

#[derive(Default)]
struct App {
    // Dropped in this order: the loader holds a sender to the compositor,
    // which stops once every sender is gone.
    loader: Option<Loader>,
    compositor: Option<Compositor>,
    window: Option<Arc<Window>>,
    page: Option<PathBuf>,
}

impl App {
    fn open(&mut self, path: Option<PathBuf>) {
        let (Some(window), Some(loader)) = (&self.window, &self.loader) else {
            return;
        };
        let name = path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned());
        window.set_title(&match name {
            Some(name) => format!("{name} - PRISM"),
            None => "PRISM".to_owned(),
        });
        loader.open(path.clone());
        self.page = path;
    }

    /// The window's size in CSS pixels.
    fn viewport(window: &Window) -> [f32; 2] {
        let size = window.inner_size().to_logical::<f32>(window.scale_factor());
        [size.width, size.height]
    }

    fn key(&mut self, key: &Key) {
        let Some(c) = &self.compositor else {
            return;
        };
        let page = self
            .window
            .as_deref()
            .map_or(600.0, |w| App::viewport(w)[1])
            * 0.9;
        let msg = match key {
            Key::Named(NamedKey::ArrowDown) => Msg::ScrollBy(LINE),
            Key::Named(NamedKey::ArrowUp) => Msg::ScrollBy(-LINE),
            Key::Named(NamedKey::PageDown | NamedKey::Space) => Msg::ScrollBy(page),
            Key::Named(NamedKey::PageUp) => Msg::ScrollBy(-page),
            Key::Named(NamedKey::Home) => Msg::ScrollTo(0.0),
            Key::Named(NamedKey::End) => Msg::ScrollTo(f32::MAX),
            Key::Named(NamedKey::F5) => {
                self.open(self.page.clone());
                return;
            }
            _ => return,
        };
        c.send(msg);
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("PRISM")
            .with_inner_size(winit::dpi::LogicalSize::new(1200.0, 800.0));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("prism-viewer: could not open a window: {e}");
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();
        let scale = window.scale_factor() as f32;
        let fonts = FontDb::shared();
        let compositor =
            match Compositor::start(window.clone(), [size.width, size.height], scale, fonts) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("prism-viewer: could not draw to the window: {e}");
                    event_loop.exit();
                    return;
                }
            };
        self.loader = Some(Loader::start(compositor.sender(), App::viewport(&window)));
        self.compositor = Some(compositor);
        self.window = Some(window);
        self.open(std::env::args_os().nth(1).map(PathBuf::from));
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let (Some(c), Some(w), Some(l)) = (&self.compositor, &self.window, &self.loader)
                {
                    c.send(Msg::Resize(
                        [size.width, size.height],
                        w.scale_factor() as f32,
                    ));
                    l.resize(App::viewport(w));
                }
            }
            WindowEvent::RedrawRequested => {
                if let Some(c) = &self.compositor {
                    c.send(Msg::Redraw);
                }
            }
            WindowEvent::DroppedFile(path) => self.open(Some(path)),
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        logical_key,
                        state: ElementState::Pressed,
                        ..
                    },
                ..
            } => self.key(&logical_key),
            WindowEvent::MouseWheel { delta, .. } => {
                let (Some(c), Some(w)) = (&self.compositor, &self.window) else {
                    return;
                };
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => -y * LINE,
                    MouseScrollDelta::PixelDelta(p) => -(p.y / w.scale_factor()) as f32,
                };
                c.send(Msg::ScrollBy(dy));
            }
            _ => {}
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|a| a == "--headless") {
        std::process::exit(headless::main(&args[2..]));
    }
    let event_loop = match EventLoop::new() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("prism-viewer: {e}");
            return;
        }
    };
    if let Err(e) = event_loop.run_app(&mut App::default()) {
        eprintln!("prism-viewer: {e}");
    }
}

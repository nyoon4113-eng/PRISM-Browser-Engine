// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The PRISM viewer: opens a web page and draws it with PRISM's own engine,
//! from the network to the GPU.
//!
//! Open a page by naming it (`prism-viewer example.com`, or a saved
//! `page.html`), by pressing Ctrl+L and typing its address, or by dropping a
//! saved page on the window. Click a link to follow it; Backspace or
//! Alt+Left goes back. Scroll with the mouse wheel, the arrow keys, Page Up and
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
use prism_net::Url;
use prism_text::FontDb;
use std::sync::Arc;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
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
    /// Where the mouse is, in pixels of the window.
    mouse: [f64; 2],
    keys: ModifiersState,
    /// The address being typed, after Ctrl+L.
    typing: Option<String>,
    title: String,
    /// How the loader thread reaches this one.
    proxy: Option<EventLoopProxy<Title>>,
}

/// The loader's news: what the window should be called.
struct Title(String);

impl App {
    fn open(&self, url: Option<Url>) {
        if let Some(loader) = &self.loader {
            loader.open(url);
        }
    }

    /// Shows the address being typed, or the page's name, as the window's
    /// title: PRISM has no address bar of its own.
    fn show_title(&self) {
        let Some(window) = &self.window else {
            return;
        };
        match &self.typing {
            Some(text) => window.set_title(&format!("Go to: {text}_")),
            None => window.set_title(&self.title),
        }
    }

    /// A key pressed while typing an address.
    fn type_key(&mut self, event: &KeyEvent) {
        let Some(text) = &mut self.typing else {
            return;
        };
        match &event.logical_key {
            Key::Named(NamedKey::Enter) => {
                let url = prism_net::typed(text);
                self.typing = None;
                if url.is_some() {
                    self.open(url);
                }
            }
            Key::Named(NamedKey::Escape) => self.typing = None,
            Key::Named(NamedKey::Backspace) => {
                text.pop();
            }
            _ => {
                let typed = event.text.iter().flat_map(|t| t.chars());
                text.extend(typed.filter(|c| !c.is_control()));
            }
        }
        self.show_title();
    }

    fn tell(&self, what: fn(&Loader)) {
        if let Some(loader) = &self.loader {
            what(loader);
        }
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
            Key::Named(NamedKey::F5) => return self.tell(Loader::reload),
            Key::Named(NamedKey::Backspace | NamedKey::BrowserBack) => {
                return self.tell(Loader::back);
            }
            Key::Named(NamedKey::ArrowLeft) if self.keys.alt_key() => {
                return self.tell(Loader::back);
            }
            Key::Character(c) if self.keys.control_key() && c.eq_ignore_ascii_case("l") => {
                self.typing = Some(String::new());
                self.show_title();
                return;
            }
            _ => return,
        };
        c.send(msg);
    }
}

impl ApplicationHandler<Title> for App {
    fn user_event(&mut self, _: &ActiveEventLoop, Title(title): Title) {
        self.title = title;
        self.show_title();
    }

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
        let proxy = self.proxy.clone();
        let title = move |title| {
            if let Some(proxy) = &proxy {
                // It only fails once the window is closing.
                let _ = proxy.send_event(Title(title));
            }
        };
        let view = App::viewport(&window);
        self.loader = Some(Loader::start(compositor.sender(), view, title));
        self.compositor = Some(compositor);
        self.window = Some(window);
        let page = std::env::args().nth(1);
        self.open(page.and_then(|p| prism_net::typed(&p)));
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
            WindowEvent::DroppedFile(path) => self.open(Url::from_file_path(path).ok()),
            WindowEvent::ModifiersChanged(keys) => self.keys = keys.state(),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                match self.typing {
                    Some(_) => self.type_key(&event),
                    None => self.key(&event.logical_key),
                }
            }
            WindowEvent::CursorMoved { position, .. } => self.mouse = [position.x, position.y],
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button: MouseButton::Left,
                ..
            } => {
                let (Some(c), Some(w), Some(l)) = (&self.compositor, &self.window, &self.loader)
                else {
                    return;
                };
                let [x, y] = self.mouse.map(|p| (p / w.scale_factor()) as f32);
                let scroll = c.scroll();
                l.click(x, y + scroll, scroll);
            }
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
    let event_loop = match EventLoop::<Title>::with_user_event().build() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("prism-viewer: {e}");
            return;
        }
    };
    let mut app = App {
        title: "PRISM".into(),
        proxy: Some(event_loop.create_proxy()),
        ..App::default()
    };
    if let Err(e) = event_loop.run_app(&mut app) {
        eprintln!("prism-viewer: {e}");
    }
}

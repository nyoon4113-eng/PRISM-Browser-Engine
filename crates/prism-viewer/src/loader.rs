// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The loader thread: reads a page, styles it, lays it out with the
//! system's fonts and builds its display list for the compositor. When the
//! window's width changes it lays the page out again; only the newest
//! request is worked on.

use prism_css::Styler;
use prism_dom::Dom;
use prism_gpu::Msg;
use prism_layout::Layout;
use prism_paint::DisplayList;
use prism_text::TextShaper;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;

enum Job {
    /// Read this page, or show the welcome page.
    Open(Option<PathBuf>),
    /// The window's new size in CSS pixels.
    Resize([f32; 2]),
}

pub struct Loader {
    tx: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Loader {
    pub fn start(to: Sender<Msg>, viewport: [f32; 2]) -> Loader {
        let (tx, rx) = channel();
        let thread = std::thread::Builder::new()
            .name("loader".into())
            .spawn(move || run(rx, to, viewport))
            .ok();
        Loader {
            tx: Some(tx),
            thread,
        }
    }

    pub fn open(&self, page: Option<PathBuf>) {
        self.send(Job::Open(page));
    }

    pub fn resize(&self, viewport: [f32; 2]) {
        self.send(Job::Resize(viewport));
    }

    fn send(&self, job: Job) {
        if let Some(tx) = &self.tx {
            // It only stops when this is dropped.
            let _ = tx.send(job);
        }
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Page {
    dom: Dom,
    styler: Styler,
}

fn run(rx: Receiver<Job>, to: Sender<Msg>, mut viewport: [f32; 2]) {
    // Styling and layout run as beams across the cores, as the tiles
    // already do: big pages style and lay out sooner, small ones the same.
    let mut layout = Layout::new(true);
    layout.set_shaper(Arc::new(TextShaper::default()));
    let mut page: Option<Page> = None;
    while let Ok(job) = rx.recv() {
        // Only the newest page and size matter.
        let mut open = None;
        for job in std::iter::once(job).chain(rx.try_iter()) {
            match job {
                Job::Open(path) => open = Some(path),
                Job::Resize(size) => viewport = size,
            }
        }
        let opened = open.is_some();
        if let Some(path) = open {
            let html = match &path {
                Some(path) => std::fs::read(path)
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_else(|e| message("Could not open the page", &e.to_string())),
                None => message(
                    "PRISM",
                    "Drop a saved web page (an .html file) on this window to open it.",
                ),
            };
            page = Some(Page {
                dom: Dom::from_html(&html),
                styler: Styler::new(true),
            });
        }
        let Some(Page { dom, styler }) = &mut page else {
            continue;
        };
        styler.set_viewport(viewport[0], viewport[1]);
        styler.style_page(dom);
        let (laid_out, _) = layout.layout(dom, styler, viewport);
        let list = DisplayList::build(dom, &laid_out);
        if opened && to.send(Msg::ScrollTo(0.0)).is_err() {
            return;
        }
        if to.send(Msg::Show(Arc::new(list))).is_err() {
            return;
        }
    }
}

/// A page with a heading and a line of text.
fn message(heading: &str, text: &str) -> String {
    let escape = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;");
    format!(
        "<style>body{{font:16px/1.5 sans-serif;margin:80px auto;max-width:560px;color:#222}}\
         h1{{font-size:28px}}</style><h1>{}</h1><p>{}</p>",
        escape(heading),
        escape(text)
    )
}

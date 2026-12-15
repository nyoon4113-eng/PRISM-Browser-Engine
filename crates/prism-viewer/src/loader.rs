// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The loader thread: opens pages in prism-engine, with the system's fonts
//! and PRISM JS plugged in, and hands each display list to the compositor.
//! When the window's width changes the engine lays the page out again;
//! only the newest request is worked on.

use prism_engine::{Engine, Parts};
use prism_gpu::Msg;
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

fn run(rx: Receiver<Job>, to: Sender<Msg>, viewport: [f32; 2]) {
    let parts = Parts {
        shaper: Arc::new(TextShaper::default()),
        beams: false,
        script: Some(prism_engine::glow()),
    };
    let mut engine = Engine::new(parts, viewport);
    let mut opened_any = false;
    while let Ok(job) = rx.recv() {
        // Only the newest page and size matter.
        let mut open = None;
        for job in std::iter::once(job).chain(rx.try_iter()) {
            match job {
                Job::Open(path) => open = Some(path),
                Job::Resize(size) => engine.resize(size),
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
            engine.load(&html);
            opened_any = true;
            for line in engine.take_console() {
                println!("{line}");
            }
        }
        if !opened_any {
            continue;
        }
        if opened && to.send(Msg::ScrollTo(0.0)).is_err() {
            return;
        }
        if to.send(Msg::Show(Arc::new(engine.frame()))).is_err() {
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

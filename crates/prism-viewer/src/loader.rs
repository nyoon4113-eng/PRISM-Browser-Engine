// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The loader thread: opens pages, runs them through prism-engine, and
//! sends each display list to the compositor. Fetching and layout happen
//! here, so neither ever holds up the window or scrolling.

use prism_engine::{Engine, Parts};
use prism_gpu::Msg;
use prism_net::{Fetcher, Url};
use prism_text::TextShaper;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

enum Job {
    /// Open this page, or say how to open one.
    Open(Option<Url>),
    /// Open the page again.
    Reload,
    /// Open the page before this one.
    Back,
    /// The mouse was clicked here on the page, in CSS pixels, with the page
    /// scrolled down this far.
    Click(f32, f32, f32),
    /// The window's size in CSS pixels.
    Resize([f32; 2]),
}

/// A thread that opens pages and hands them to the compositor.
pub struct Loader {
    tx: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Loader {
    /// Starts the thread. It sends display lists to `to`, for a window
    /// `viewport` wide and high in CSS pixels, and tells `title` what the
    /// window should be called.
    pub fn start(
        to: Sender<Msg>,
        viewport: [f32; 2],
        title: impl Fn(String) + Send + 'static,
    ) -> Loader {
        let (tx, rx) = channel();
        let thread = std::thread::Builder::new()
            .name("loader".into())
            // Deep pages need room for recursive parsing and layout.
            .stack_size(16 << 20)
            .spawn(move || run(&rx, &to, viewport, &title))
            .ok();
        Loader {
            tx: Some(tx),
            thread,
        }
    }

    pub fn open(&self, page: Option<Url>) {
        self.send(Job::Open(page));
    }

    pub fn reload(&self) {
        self.send(Job::Reload);
    }

    pub fn back(&self) {
        self.send(Job::Back);
    }

    pub fn click(&self, x: f32, y: f32, scroll: f32) {
        self.send(Job::Click(x, y, scroll));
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

/// The compositor is gone, so the thread should stop.
struct Closed;

fn run(rx: &Receiver<Job>, to: &Sender<Msg>, viewport: [f32; 2], title: &dyn Fn(String)) {
    let parts = Parts {
        shaper: Arc::new(TextShaper::default()),
        beams: false,
        script: Some(prism_engine::glow()),
    };
    let mut engine = Engine::new(parts, viewport);
    let net = Fetcher::new();
    // The pages opened so far; the last one is showing.
    let mut history: Vec<Url> = Vec::new();
    // The page's clock starts when it opens.
    let mut opened = Instant::now();
    loop {
        // Sleep until told something, or until a timer of the page is due.
        let now = opened.elapsed().as_secs_f64() * 1000.0;
        let job = match engine.next_tick() {
            Some(due) => {
                let wait = Duration::from_secs_f64((due - now).clamp(1.0, 60_000.0) / 1000.0);
                rx.recv_timeout(wait)
            }
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };
        let job = match job {
            Ok(job) => Some(job),
            Err(RecvTimeoutError::Timeout) => {
                engine.tick(opened.elapsed().as_secs_f64() * 1000.0);
                None
            }
            Err(RecvTimeoutError::Disconnected) => return,
        };
        // Only the newest page and size matter.
        let mut open = None;
        for job in job.into_iter().chain(rx.try_iter()) {
            match job {
                Job::Open(url) => {
                    history.extend(url);
                    open = Some(history.last().cloned());
                }
                Job::Reload => open = Some(history.last().cloned()),
                Job::Back => {
                    if history.len() > 1 {
                        history.pop();
                        open = Some(history.last().cloned());
                    }
                }
                Job::Click(x, y, scroll) => {
                    let link = engine.click(x, y, scroll);
                    let Some(url) = link.and_then(|l| engine.resolve(&l)) else {
                        continue;
                    };
                    // A link to a part of this page only scrolls to it.
                    let mut here = engine.url();
                    if let (Some(here), Some(part)) = (&mut here, url.fragment()) {
                        here.set_fragment(Some(part));
                        if *here == url {
                            if let Some(y) = engine.part_at(part) {
                                let _ = to.send(Msg::ScrollTo(y));
                            }
                            continue;
                        }
                    }
                    history.push(url.clone());
                    open = Some(Some(url));
                }
                Job::Resize(size) => engine.resize(size),
            }
        }
        let shown = match open {
            Some(url) => {
                opened = Instant::now();
                show(&mut engine, &net, url, to, title)
            }
            None if engine.is_open() && engine.changed() => draw(&mut engine, to),
            None => Ok(()),
        };
        for line in engine.take_console() {
            println!("{line}");
        }
        if shown.is_err() {
            return;
        }
    }
}

/// Opens a page and shows it, then again with its pictures.
fn show(
    engine: &mut Engine,
    net: &Fetcher,
    url: Option<Url>,
    to: &Sender<Msg>,
    title: &dyn Fn(String),
) -> Result<(), Closed> {
    let Some(url) = url else {
        engine.load(&message(
            "PRISM",
            "Press Ctrl+L and type an address, or drop a saved web page on this window.",
        ));
        title("PRISM".into());
        to.send(Msg::ScrollTo(0.0)).map_err(|_| Closed)?;
        return draw(engine, to);
    };
    title(format!("Opening {url}"));
    if let Err(e) = engine.open(net, &url) {
        engine.load(&message("Could not open the page", &format!("{url}: {e}")));
    }
    let name = engine.title().unwrap_or_else(|| url.to_string());
    title(format!("{name} - PRISM"));
    let top = url.fragment().and_then(|part| engine.part_at(part));
    to.send(Msg::ScrollTo(top.unwrap_or(0.0)))
        .map_err(|_| Closed)?;
    draw(engine, to)?;
    match engine.load_pictures(net) {
        true => draw(engine, to),
        false => Ok(()),
    }
}

fn draw(engine: &mut Engine, to: &Sender<Msg>) -> Result<(), Closed> {
    to.send(Msg::Show(Arc::new(engine.frame())))
        .map_err(|_| Closed)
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

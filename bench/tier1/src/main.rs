// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Runs PRISM's Tier 1 stages on one saved page, on one thread: read the
//! HTML, work out styles, lay out (with made-up text sizes, then with
//! real fonts), build the display list and fingerprint the tiles.
//!
//! `prism-tier1 <page.html>` times each stage (the fastest of a few runs)
//! and measures the bytes each stage's result keeps, and adds them to the
//! file `PRISM_SCORES` names, for the CI ratchet.
//!
//! `prism-tier1 <page.html> --once` runs each stage once and prints
//! nothing. CI runs it under callgrind, which counts every CPU
//! instruction exactly, once per stage, with collection turned on only
//! inside that stage's function (`--toggle-collect=*stage_html*` and so
//! on). Instruction counts barely move from run to run, unlike times on a
//! shared machine, so the speed gate uses them.
//!
//! `prism-tier1 <page.html> --boxes <file>` lays the page out with real
//! fonts and writes one line per element, in page order: its tag, top and
//! height in whole pixels. `bench/chrome/time.mjs` writes the same lines
//! from Chrome when `BOXES` is set, so the two files show where PRISM's
//! page first runs taller or shorter than Chrome's.

mod pictures;

use prism_css::Styler;
use prism_dom::{Dom, NodeKind};
use prism_layout::{Layout, Page, ShaperFonts};
use prism_paint::{DisplayList, Tiles};
use prism_text::{FontDb, TextShaper};
use std::alloc::{GlobalAlloc, Layout as Shape, System};
use std::hint::black_box;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

const VIEWPORT: [f32; 2] = [1280.0, 800.0];
const RUNS: usize = 5;

/// Counts the bytes in use, to measure what each stage keeps.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call is passed unchanged to the system allocator, so its
// rules hold; the counter only records sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, shape: Shape) -> *mut u8 {
        LIVE.fetch_add(shape.size(), Relaxed);
        // SAFETY: same layout the caller gave us.
        unsafe { System.alloc(shape) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, shape: Shape) {
        LIVE.fetch_sub(shape.size(), Relaxed);
        // SAFETY: `ptr` came from `alloc` above with this layout.
        unsafe { System.dealloc(ptr, shape) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, shape: Shape, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(new_size, Relaxed);
        LIVE.fetch_sub(shape.size(), Relaxed);
        // SAFETY: `ptr` came from `alloc` above with this layout.
        unsafe { System.realloc(ptr, shape, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

// One function per stage, never inlined, so callgrind can find each one
// by name.

#[inline(never)]
fn stage_html(html: &str) -> Dom {
    Dom::from_html(html)
}

#[inline(never)]
fn stage_style(styler: &mut Styler, dom: &mut Dom) {
    styler.style_page(dom);
}

/// Layout with made-up text sizes, as the layout benchmark does.
#[inline(never)]
fn stage_layout(dom: &Dom, styler: &Styler) -> Page {
    Layout::new(false).layout(dom, styler, VIEWPORT).0
}

/// Layout with real fonts, by a shaper that has shaped nothing yet.
#[inline(never)]
fn stage_text(fonts: &Arc<FontDb>, dom: &Dom, styler: &Styler) -> Page {
    let mut layout = Layout::new(false);
    layout.set_shaper(Arc::new(TextShaper::new(fonts.clone())));
    layout.layout(dom, styler, VIEWPORT).0
}

#[inline(never)]
fn stage_list(dom: &Dom, page: &Page) -> DisplayList {
    DisplayList::build(dom, page)
}

#[inline(never)]
fn stage_tiles(list: &Arc<DisplayList>) -> usize {
    Tiles::new(false).update(list)
}

/// One `tag top height` line per element, in page order; an element
/// with no box (display: none) gets `tag 0 0`, as in Chrome. Boxes are
/// moved by their transforms, as `getBoundingClientRect` moves them.
fn boxes(dom: &Dom, page: &Page) -> String {
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element)
        .map(|n| {
            let [_, y, _, h] = prism_paint::client_rect(dom, page, n).unwrap_or_default();
            format!("{} {:.0} {:.0}\n", dom.name(n), y, h)
        })
        .collect()
}

fn styler() -> Styler {
    let mut styler = Styler::new(false);
    styler.set_viewport(VIEWPORT[0], VIEWPORT[1]);
    styler
}

/// The fastest of `RUNS` runs of `f`, in milliseconds.
fn best(mut f: impl FnMut()) -> f64 {
    (0..RUNS)
        .map(|_| {
            let started = Instant::now();
            f();
            started.elapsed().as_secs_f64() * 1e3
        })
        .fold(f64::MAX, f64::min)
}

/// Runs `f` and gives its result and the bytes still in use from it.
fn kept<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = LIVE.load(Relaxed);
    let out = f();
    (out, LIVE.load(Relaxed).saturating_sub(before))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: prism-tier1 <page.html> [--once]");
        std::process::exit(2);
    };
    let html = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let fonts = Arc::new(FontDb::system());

    if let Some(i) = args.iter().position(|a| a == "--boxes") {
        let out = args.get(i + 1).expect("--boxes needs a file");
        let mut dom = stage_html(&html);
        let mut styler = styler();
        let shaper = Arc::new(TextShaper::new(fonts.clone()));
        styler.set_fonts(Arc::new(ShaperFonts(shaper.clone())));
        stage_style(&mut styler, &mut dom);
        // As a browser shows the page: `@container` rules styled with
        // their containers' sizes.
        let mut layout = Layout::new(false);
        layout.set_shaper(shaper);
        layout.set_images(pictures::inline_pictures(&dom, VIEWPORT));
        let page = layout.layout_styled(&mut dom, &mut styler, VIEWPORT).0;
        std::fs::write(out, boxes(&dom, &page)).unwrap_or_else(|e| panic!("{out}: {e}"));
        return;
    }
    if args.iter().any(|a| a == "--once") {
        let mut dom = stage_html(&html);
        let mut styler = styler();
        stage_style(&mut styler, &mut dom);
        black_box(stage_layout(&dom, &styler));
        let page = stage_text(&fonts, &dom, &styler);
        let list = Arc::new(stage_list(&dom, &page));
        black_box(stage_tiles(&list));
        return;
    }

    // Memory first, on fresh state, then times.
    let (mut dom, dom_bytes) = kept(|| stage_html(&html));
    let (styler, style_bytes) = kept(|| {
        let mut styler = styler();
        stage_style(&mut styler, &mut dom);
        styler
    });
    let (page, page_bytes) = kept(|| stage_text(&fonts, &dom, &styler));
    let (list, list_bytes) = kept(|| Arc::new(stage_list(&dom, &page)));

    let html_ms = best(|| drop(black_box(stage_html(&html))));
    let style_ms = (0..RUNS)
        .map(|_| {
            let (mut dom, mut styler) = (Dom::from_html(&html), self::styler());
            let started = Instant::now();
            stage_style(&mut styler, &mut dom);
            started.elapsed().as_secs_f64() * 1e3
        })
        .fold(f64::MAX, f64::min);
    let layout_ms = best(|| drop(stage_layout(&dom, &styler)));
    let text_ms = best(|| drop(stage_text(&fonts, &dom, &styler)));
    let list_ms = best(|| drop(stage_list(&dom, &page)));
    let tiles_ms = best(|| {
        black_box(stage_tiles(&list));
    });

    println!("PRISM Tier 1 on {path}, {} KB of HTML", html.len() / 1024);
    let rows: [(&str, f64, usize); 6] = [
        ("html", html_ms, dom_bytes),
        ("style", style_ms, style_bytes),
        ("layout", layout_ms, 0),
        ("text", text_ms, page_bytes),
        ("list", list_ms, list_bytes),
        ("tiles", tiles_ms, 0),
    ];
    for (stage, ms, bytes) in rows {
        let kb = if bytes > 0 {
            format!("{:>8} KB kept", bytes / 1024)
        } else {
            String::new()
        };
        println!("{stage:<8} {ms:>8.2} ms {kb}");
    }
    println!(
        "page     {:.0} px tall at {:.0} px wide",
        page.height(),
        VIEWPORT[0]
    );

    let Some(scores) = std::env::var_os("PRISM_SCORES").filter(|p| !p.is_empty()) else {
        return;
    };
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(scores)
        .expect("a scores file");
    for (stage, ms, bytes) in rows {
        writeln!(file, "time.{stage}_ms {ms:.3}").expect("room");
        if bytes > 0 {
            writeln!(file, "mem.{stage} {bytes}").expect("room");
        }
    }
    writeln!(file, "page.height {:.0}", page.height()).expect("room");
}

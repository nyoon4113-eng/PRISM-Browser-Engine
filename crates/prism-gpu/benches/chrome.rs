// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Draws the test pages in `tests/chrome` and compares them with Chrome's
//! screenshots of the same pages, the layout gate's "test pages match
//! Chrome screenshots".
//!
//! Set `PRISM_CHROME` to a folder of Chrome's screenshots, one
//! `<page>.rgba` of raw RGBA pixels, 800 by 600, for each `<page>.html`
//! (CI takes them with headless Chrome). Set `PRISM_SHOTS` to a folder to
//! save PRISM's pictures there too, as BMP pictures.
//!
//! The pages are compared in squares of 8 by 8 pixels, by their average
//! color: a box in the wrong place, of the wrong size or the wrong color
//! changes squares, while the two browsers smoothing the edges of letters
//! differently barely does. A page passes when fewer than 2% of its
//! squares differ, and when the same picture moved one square lower
//! differs clearly, so a page that tests nothing fails too.

use prism_css::Styler;
use prism_dom::Dom;
use prism_gpu::{Gpu, Renderer, read_pixels, wgpu};
use prism_layout::Layout;
use prism_paint::DisplayList;
use prism_text::{FontDb, TextShaper};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SIZE: [u32; 2] = [800, 600];
const SQUARE: u32 = 8;
/// How far apart two squares' average colors may be, in any channel.
const NEAR: i32 = 24;
/// The share of squares that may differ on a page that passes.
const ALLOWED: f64 = 0.02;
/// How many squares must differ when PRISM's picture is moved one square
/// lower, for the page to count as testing something.
const MOVED_AT_LEAST: usize = 20;

/// Draws `html` at the top, as RGBA pixels.
fn draw(gpu: &Gpu, html: &str) -> Vec<[u8; 4]> {
    let view = SIZE.map(|n| n as f32);
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    styler.set_viewport(view[0], view[1]);
    styler.style_page(&mut dom);
    let mut layout = Layout::new(false);
    layout.set_shaper(Arc::new(TextShaper::default()));
    let (page, _) = layout.layout(&dom, &styler, view);
    let list = Arc::new(DisplayList::build(&dom, &page));
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer =
        Renderer::new(gpu, FontDb::shared(), format, SIZE, 1.0).expect("vello starts");
    renderer.show(list);
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screen"),
        size: wgpu::Extent3d {
            width: SIZE[0],
            height: SIZE[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    renderer.draw(gpu, &target.create_view(&Default::default()), 0.0);
    gpu.wait();
    read_pixels(gpu, &target)
}

/// The average color of each square, in rows from the top.
fn squares(pixels: &[[u8; 4]]) -> Vec<[i32; 3]> {
    let [w, h] = SIZE.map(|n| n / SQUARE);
    let mut out = Vec::with_capacity((w * h) as usize);
    for sy in 0..h {
        for sx in 0..w {
            let mut sum = [0i32; 3];
            for y in sy * SQUARE..(sy + 1) * SQUARE {
                for x in sx * SQUARE..(sx + 1) * SQUARE {
                    let p = pixels[(y * SIZE[0] + x) as usize];
                    for (s, &c) in sum.iter_mut().zip(&p[..3]) {
                        *s += i32::from(c);
                    }
                }
            }
            out.push(sum.map(|s| s / (SQUARE * SQUARE) as i32));
        }
    }
    out
}

/// How many squares differ in color by more than [`NEAR`].
fn differing(a: &[[i32; 3]], b: &[[i32; 3]]) -> usize {
    a.iter()
        .zip(b)
        .filter(|(x, y)| x.iter().zip(*y).any(|(p, q)| (p - q).abs() > NEAR))
        .count()
}

/// Saves RGBA pixels as a BMP picture.
fn save_bmp(path: &Path, pixels: &[[u8; 4]]) {
    let [w, h] = SIZE;
    let data = w * h * 4;
    let mut out = Vec::with_capacity(54 + data as usize);
    out.extend(b"BM");
    for n in [54 + data, 0, 54, 40, w] {
        out.extend(n.to_le_bytes());
    }
    // Rows from the top down: a negative height.
    out.extend((-(h as i32)).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    for n in [0, data, 2835, 2835, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    for &[r, g, b, a] in pixels {
        out.extend([b, g, r, a]);
    }
    if let Err(e) = std::fs::write(path, out) {
        panic!("could not save {}: {e}", path.display());
    }
}

/// Adds `name value` lines to the file `PRISM_SCORES` names, if set, for
/// the CI ratchet (`bench/ratchet`).
fn record(scores: &[(String, u32)]) {
    let Some(path) = std::env::var_os("PRISM_SCORES").filter(|p| !p.is_empty()) else {
        return;
    };
    let lines: String = scores.iter().map(|(n, v)| format!("{n} {v}\n")).collect();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .expect("a scores file");
    std::io::Write::write_all(&mut file, lines.as_bytes()).expect("room in the scores file");
}

fn main() {
    let Some(chrome) = std::env::var_os("PRISM_CHROME").map(PathBuf::from) else {
        println!("Set PRISM_CHROME to a folder of Chrome's screenshots to compare with.");
        return;
    };
    let shots = std::env::var_os("PRISM_SHOTS").map(PathBuf::from);
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).expect("a folder for pictures");
    }
    let pages = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/chrome");
    let mut names: Vec<PathBuf> = std::fs::read_dir(&pages)
        .expect("the test pages")
        .map(|e| e.expect("a test page").path())
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
        .collect();
    names.sort();

    let gpu = Gpu::new().expect("a GPU, or a software one");
    println!(
        "Comparing test pages with Chrome, drawn on {}:",
        gpu.describe()
    );
    let mut failed = Vec::new();
    for path in &names {
        let name = path.file_stem().and_then(|s| s.to_str()).expect("a name");
        let html = std::fs::read_to_string(path).expect("a readable page");
        let ours = draw(&gpu, &html);
        let bytes = std::fs::read(chrome.join(format!("{name}.rgba")))
            .unwrap_or_else(|e| panic!("no Chrome screenshot of {name}: {e}"));
        let theirs = bytes.as_chunks::<4>().0;
        assert_eq!(
            theirs.len(),
            ours.len(),
            "Chrome's screenshot of {name} is not {}x{}",
            SIZE[0],
            SIZE[1]
        );
        if let Some(dir) = &shots {
            save_bmp(&dir.join(format!("{name}.bmp")), &ours);
        }
        let (a, b) = (squares(&ours), squares(theirs));
        // A check that the page tests something: PRISM's picture one
        // square lower must not match.
        let lower: Vec<[i32; 3]> = std::iter::repeat_n([255; 3], (SIZE[0] / SQUARE) as usize)
            .chain(a.iter().copied())
            .take(a.len())
            .collect();
        let (off, moved) = (differing(&a, &b), differing(&lower, &b));
        let drawn = b.iter().filter(|s| *s != &[255; 3]).count();
        let share = off as f64 / a.len() as f64;
        let verdict = if share < ALLOWED {
            "matches"
        } else {
            "differs"
        };
        println!(
            "  {name}: {verdict}, {off} of {} squares differ ({:.2}%); {drawn} squares hold \
             something, and {moved} would differ {SQUARE} px lower",
            a.len(),
            share * 100.0
        );
        if share >= ALLOWED || moved < MOVED_AT_LEAST {
            failed.push(name.to_owned());
        }
    }
    record(&[
        (
            "chrome.pages.match".into(),
            (names.len() - failed.len()) as u32,
        ),
        ("chrome.pages".into(), names.len() as u32),
    ]);
    assert!(
        failed.is_empty(),
        "these pages do not match Chrome: {}",
        failed.join(", ")
    );
}

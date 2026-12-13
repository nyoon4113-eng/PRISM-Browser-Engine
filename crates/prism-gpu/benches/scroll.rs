// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Draws a whole page on the GPU and scrolls it from top to bottom and
//! back, as smooth scrolling would at 1,500 pixels a second: 25 pixels a
//! frame. Each frame is timed until the GPU has finished it; at 60 frames
//! a second a frame has 16.7 ms.
//!
//! Set `PRISM_PAGE` to a saved HTML page (CI uses a Wikipedia article);
//! without it, a made-up page of cards is used. Set `PRISM_SHOTS` to a
//! folder to save the top of the page and a frame from its middle there,
//! as BMP pictures.

use prism_css::Styler;
use prism_dom::Dom;
use prism_gpu::{Gpu, Renderer, read_pixels, wgpu};
use prism_layout::Layout;
use prism_paint::DisplayList;
use prism_text::{FontDb, TextShaper};
use std::sync::Arc;
use std::time::Instant;

const SIZE: [u32; 2] = [1280, 800];
const STEP: f32 = 25.0;
const FRAME_MS: f64 = 1000.0 / 60.0;

fn made_up_page() -> String {
    let mut html = String::from(
        "<style>body{font:14px/1.5 sans-serif} .card{background:#eef;border:1px solid #99c;\
         padding:8px;margin:8px 0;border-radius:4px} .card b{background:oklch(0.9 0.1 90)}\
         nav{position:fixed;top:0;right:0;width:200px;background:#333;color:white}</style>\
         <nav>A fixed menu</nav>",
    );
    for i in 0..600 {
        html += &format!(
            "<div class=card><h3>Card {i}</h3><p>Some words about card {i}, with <b>a bright note</b> \
             and <u>an underline</u>.</p></div>"
        );
    }
    html
}

fn ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1e3
}

/// The middle, the 95th percentile and the slowest of frame times, and how
/// many took longer than a frame at 60 a second.
fn summary(times: &mut [f64]) -> String {
    if times.is_empty() {
        return "no frames".into();
    }
    times.sort_by(f64::total_cmp);
    let pick = |q: f64| times[((times.len() - 1) as f64 * q).round() as usize];
    let slow = times.iter().filter(|&&t| t > FRAME_MS).count();
    format!(
        "{} frames, middle {:.2} ms, 95% under {:.2} ms, slowest {:.2} ms, {slow} over {FRAME_MS:.1} ms",
        times.len(),
        pick(0.5),
        pick(0.95),
        pick(1.0)
    )
}

/// Saves RGBA pixels as a BMP picture.
fn save_bmp(path: &std::path::Path, size: [u32; 2], pixels: &[[u8; 4]]) {
    let [w, h] = size;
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

fn main() {
    let (source, html) = match std::env::var("PRISM_PAGE") {
        Ok(path) => match std::fs::read_to_string(&path) {
            Ok(html) => (path, html),
            Err(e) => panic!("could not read PRISM_PAGE {path}: {e}"),
        },
        Err(_) => ("a made-up page".to_owned(), made_up_page()),
    };
    let started = Instant::now();
    let gpu = Gpu::new().expect("a GPU, or a software one");
    let gpu_ms = ms(started);
    eprintln!("TRACE gpu {}", gpu.describe());

    let started = Instant::now();
    let view = SIZE.map(|n| n as f32);
    let mut dom = Dom::from_html(&html);
    let mut styler = Styler::new(false);
    styler.set_viewport(view[0], view[1]);
    styler.style_page(&mut dom);
    let mut layout = Layout::new(false);
    layout.set_shaper(Arc::new(TextShaper::default()));
    let (page, _) = layout.layout(&dom, &styler, view);
    let list = Arc::new(DisplayList::build(&dom, &page));
    let page_ms = ms(started);

    eprintln!("TRACE page");
    let started = Instant::now();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer =
        Renderer::new(&gpu, FontDb::shared(), format, SIZE, 1.0).expect("vello starts");
    eprintln!("TRACE vello");
    renderer.show(list.clone());
    let start_ms = ms(started);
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
    let screen = target.create_view(&Default::default());

    let started = Instant::now();
    let first = renderer.draw(&gpu, &screen, 0.0);
    gpu.wait();
    let first_ms = ms(started);
    eprintln!("TRACE first");
    let top = read_pixels(&gpu, &target);
    let shots = std::env::var_os("PRISM_SHOTS").map(std::path::PathBuf::from);
    if let Some(dir) = &shots {
        std::fs::create_dir_all(dir).expect("a folder for pictures");
        save_bmp(&dir.join("top.bmp"), SIZE, &top);
    }

    // Down, then back up. Frames that only copy kept tiles are timed apart
    // from frames that draw tiles too.
    let bottom = renderer.bottom();
    let steps = (bottom / STEP).ceil() as usize;
    let mut ys: Vec<f32> = (1..=steps).map(|s| (s as f32 * STEP).min(bottom)).collect();
    ys.extend(ys.clone().into_iter().rev().skip(1));
    let (mut copying, mut drawing) = (Vec::new(), Vec::new());
    let (mut painted, mut ahead) = (first.painted, first.ahead);
    for (i, &y) in ys.iter().enumerate() {
        let started = Instant::now();
        let drawn = renderer.draw(&gpu, &screen, y);
        gpu.wait();
        let t = ms(started);
        painted += drawn.painted;
        ahead += drawn.ahead;
        match drawn.painted + drawn.ahead {
            0 => copying.push(t),
            _ => drawing.push(t),
        }
        if i == steps / 2
            && let Some(dir) = &shots
        {
            save_bmp(&dir.join("middle.bmp"), SIZE, &read_pixels(&gpu, &target));
        }
    }
    let mut all: Vec<f64> = copying.iter().chain(&drawing).copied().collect();

    let ink = top
        .iter()
        .filter(|p| p[..3].iter().all(|&c| c < 96))
        .count();
    let colors = {
        let mut seen: Vec<[u8; 4]> = top.clone();
        seen.sort_unstable();
        seen.dedup();
        seen.len()
    };
    println!("Drawing {source} on {}:", gpu.describe());
    println!(
        "  found the GPU in {gpu_ms:.0} ms; styled, laid out and listed the page in {page_ms:.0} ms; \
         started vello in {start_ms:.0} ms"
    );
    println!(
        "  first frame: {first_ms:.1} ms, {} tiles; {ink} dark pixels and {colors} colors in it",
        first.painted
    );
    println!(
        "  scrolling {bottom} px down and back up, {STEP} px a frame: {painted} tiles drawn as they came \
         into view, {ahead} drawn ahead"
    );
    println!("  all frames: {}", summary(&mut all));
    println!(
        "  frames that only copy kept tiles: {}",
        summary(&mut copying)
    );
    println!("  frames that also draw tiles: {}", summary(&mut drawing));
    if gpu.is_software() {
        println!("  (a software GPU: a graphics card is many times faster)");
    }
    assert!(first.painted > 0, "the first frame drew no tiles");
    assert!(
        ink > 500,
        "the top of the page has almost no text: {ink} dark pixels"
    );
    assert!(colors > 16, "the top of the page has only {colors} colors");
}

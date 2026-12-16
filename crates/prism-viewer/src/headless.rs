// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Headless mode: draws a page's first screen with no window, saves the
//! picture and says how long each stage took. The render benchmark
//! (`bench/render`) uses it to compare PRISM with Chrome.
//!
//! ```text
//! prism-viewer --headless page.html shot.rgba [--size 1280x800] [--runs 5] [--beams]
//! ```
//!
//! The picture is saved as raw RGBA pixels, rows from the top. The times
//! are printed as one line of JSON, in milliseconds: the middle (median)
//! of `--runs` runs after one warm-up run. Each run starts from the page's
//! bytes with a new DOM, styler, layout and text shaper; the list of the
//! computer's fonts and the GPU's compiled shaders are kept, as Chrome
//! keeps them between pages.

use prism_css::Styler;
use prism_dom::Dom;
use prism_gpu::{Gpu, Renderer, read_pixels, wgpu};
use prism_layout::Layout;
use prism_paint::DisplayList;
use prism_text::{FontDb, TextShaper};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

/// What the command line asked for.
struct Ask {
    page: PathBuf,
    out: PathBuf,
    size: [u32; 2],
    runs: usize,
    beams: bool,
}

/// The stages of one run, in milliseconds.
#[derive(Clone, Copy, Default)]
struct Times {
    parse: f64,
    style: f64,
    layout: f64,
    paint: f64,
    raster: f64,
}

impl Times {
    fn total(&self) -> f64 {
        self.parse + self.style + self.layout + self.paint + self.raster
    }
}

/// Reads the words after `--headless`. Returns why they don't make sense.
fn ask(args: &[String]) -> Result<Ask, String> {
    let mut paths = Vec::new();
    let (mut size, mut runs, mut beams) = ([1280, 800], 5, false);
    let mut words = args.iter();
    while let Some(w) = words.next() {
        match w.as_str() {
            "--size" => {
                let s = words.next().ok_or("--size needs WIDTHxHEIGHT")?;
                let (w, h) = s.split_once('x').ok_or("--size needs WIDTHxHEIGHT")?;
                size = [w, h].map(|n| n.parse::<u32>().unwrap_or(0));
                if size.contains(&0) {
                    return Err(format!("not a size: {s}"));
                }
            }
            "--runs" => {
                let n = words.next().ok_or("--runs needs a number")?;
                runs = n.parse().map_err(|_| format!("not a number: {n}"))?;
                runs = runs.max(1);
            }
            "--beams" => beams = true,
            _ => paths.push(PathBuf::from(w)),
        }
    }
    let [page, out] = <[PathBuf; 2]>::try_from(paths)
        .map_err(|_| "name the page and the file for its picture".to_owned())?;
    Ok(Ask {
        page,
        out,
        size,
        runs,
        beams,
    })
}

/// Milliseconds since `t`.
fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// One run: the page's bytes to pixels on the GPU.
fn run(
    gpu: &Gpu,
    renderer: &mut Renderer,
    target: &wgpu::Texture,
    html: &str,
    a: &Ask,
) -> (Times, usize) {
    let view = a.size.map(|n| n as f32);
    let mut styler = Styler::new(a.beams);
    let mut layout = Layout::new(a.beams);
    layout.set_shaper(Arc::new(TextShaper::default()));
    let mut t = Times::default();

    let start = Instant::now();
    let mut dom = Dom::from_html(html);
    t.parse = ms(start);

    let start = Instant::now();
    styler.set_viewport(view[0], view[1]);
    styler.style_page(&mut dom);
    t.style = ms(start);

    let start = Instant::now();
    let (page, _) = layout.layout(&dom, &styler, view);
    t.layout = ms(start);

    let start = Instant::now();
    let list = Arc::new(DisplayList::build(&dom, &page));
    t.paint = ms(start);

    // An empty list first, so every tile of this one counts as new.
    renderer.show(Arc::new(DisplayList::default()));
    let start = Instant::now();
    renderer.show(list);
    renderer.draw(gpu, &target.create_view(&Default::default()), 0.0);
    gpu.wait();
    t.raster = ms(start);
    (t, dom.node_count())
}

/// The middle value.
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Runs headless mode with the words after `--headless`; returns the
/// process's exit code.
pub fn main(args: &[String]) -> i32 {
    let a = match ask(args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("prism-viewer --headless: {e}");
            return 2;
        }
    };
    let html = match std::fs::read(&a.page) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            eprintln!("prism-viewer: could not open {}: {e}", a.page.display());
            return 1;
        }
    };
    let gpu = match Gpu::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("prism-viewer: no GPU, not even a software one: {e}");
            return 1;
        }
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = match Renderer::new(&gpu, FontDb::shared(), format, a.size, 1.0) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("prism-viewer: {e}");
            return 1;
        }
    };
    // Helpers are made on threads of their own; a timed run waits for
    // them so it measures drawing, not making them.
    renderer.wait_for_helpers();
    let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("screen"),
        size: wgpu::Extent3d {
            width: a.size[0],
            height: a.size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    // The warm-up run also loads the fonts the page uses.
    let (_, nodes) = run(&gpu, &mut renderer, &target, &html, &a);
    let runs: Vec<Times> = (0..a.runs)
        .map(|_| run(&gpu, &mut renderer, &target, &html, &a).0)
        .collect();
    let pick = |f: fn(&Times) -> f64| median(runs.iter().map(f).collect());
    let pixels = read_pixels(&gpu, &target);
    if let Err(e) = std::fs::write(&a.out, pixels.as_flattened()) {
        eprintln!("prism-viewer: could not save {}: {e}", a.out.display());
        return 1;
    }
    println!(
        "{{\"bytes\":{},\"nodes\":{nodes},\"parse\":{:.3},\"style\":{:.3},\"layout\":{:.3},\
         \"paint\":{:.3},\"raster\":{:.3},\"total\":{:.3},\"gpu\":\"{}\"}}",
        html.len(),
        pick(|t| t.parse),
        pick(|t| t.style),
        pick(|t| t.layout),
        pick(|t| t.paint),
        pick(|t| t.raster),
        pick(Times::total),
        gpu.describe().replace(['"', '\\'], "'"),
    );
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn reads_the_command_line() {
        let a = ask(&words("p.html out.rgba --size 640x480 --runs 3 --beams")).unwrap();
        assert_eq!(a.page, PathBuf::from("p.html"));
        assert_eq!(a.out, PathBuf::from("out.rgba"));
        assert_eq!((a.size, a.runs, a.beams), ([640, 480], 3, true));
        let d = ask(&words("p.html out.rgba")).unwrap();
        assert_eq!((d.size, d.runs, d.beams), ([1280, 800], 5, false));
    }

    #[test]
    fn refuses_what_makes_no_sense() {
        assert!(ask(&words("p.html")).is_err());
        assert!(ask(&words("a b c")).is_err());
        assert!(ask(&words("p.html o --size 0x5")).is_err());
        assert!(ask(&words("p.html o --size big")).is_err());
        assert!(ask(&words("p.html o --runs many")).is_err());
    }

    #[test]
    fn the_median_is_the_middle() {
        assert_eq!(median(vec![5.0, 1.0, 3.0]), 3.0);
        assert_eq!(median(vec![2.0]), 2.0);
    }
}

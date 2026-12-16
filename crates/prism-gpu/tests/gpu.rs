// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Small pages drawn off screen on the GPU, checked pixel by pixel. They
//! need a GPU or a software one (lavapipe on Linux, WARP on Windows).

use prism_css::Styler;
use prism_dom::Dom;
use prism_gpu::{Gpu, Renderer, read_pixels, wgpu};
use prism_layout::Layout;
use prism_paint::{DisplayList, TILE};
use prism_text::{FontDb, TextShaper};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const SIZE: [u32; 2] = [300, 200];
const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 128, 0, 255];
const WHITE: [u8; 4] = [255; 4];

/// Tests take turns on the GPU: Windows' software GPU can fail when
/// several threads draw on it at once.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn gpu() -> &'static Gpu {
    static GPU: OnceLock<Gpu> = OnceLock::new();
    GPU.get_or_init(|| Gpu::new().expect("a GPU, or a software one such as lavapipe or WARP"))
}

/// The display list of `html` in a window of `SIZE`, with text measured
/// by the real fonts when `text`.
fn list(html: &str, text: bool) -> Arc<DisplayList> {
    let mut dom = Dom::from_html(html);
    let mut styler = Styler::new(false);
    let view = SIZE.map(|n| n as f32);
    styler.set_viewport(view[0], view[1]);
    styler.style_page(&mut dom);
    let mut layout = Layout::new(false);
    if text {
        layout.set_shaper(Arc::new(TextShaper::default()));
    }
    let (page, _) = layout.layout(&dom, &styler, view);
    Arc::new(DisplayList::build(&dom, &page))
}

struct Screen {
    renderer: Renderer,
    target: wgpu::Texture,
}

impl Screen {
    fn new(html: &str) -> Screen {
        Screen::with(list(html, false))
    }

    fn with(list: Arc<DisplayList>) -> Screen {
        Screen::sized(list, SIZE)
    }

    /// A screen `size` pixels big; as wide as [`SIZE`], so [`at`] can
    /// find its pixels.
    fn sized(list: Arc<DisplayList>, size: [u32; 2]) -> Screen {
        let gpu = gpu();
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let mut renderer =
            Renderer::new(gpu, FontDb::shared(), format, size, 1.0).expect("vello starts");
        renderer.show(list);
        let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("screen"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        Screen { renderer, target }
    }

    /// Draws a frame scrolled down by `scroll`; gives how many tiles it
    /// drew because they came into view. Waits for the GPU each frame, as
    /// a screen does: a software GPU stops waiting after a minute, and a
    /// test's frames all at once can take that long on a slow computer.
    fn draw(&mut self, scroll: f32) -> usize {
        let view = self.target.create_view(&Default::default());
        let painted = self.renderer.draw(gpu(), &view, scroll).painted;
        gpu().wait();
        painted
    }

    /// Draws a frame `time` seconds into the page's animations; gives
    /// whether they are still running.
    fn draw_at(&mut self, scroll: f32, time: f32) -> bool {
        let view = self.target.create_view(&Default::default());
        let moving = self.renderer.draw_at(gpu(), &view, scroll, time).moving;
        gpu().wait();
        moving
    }

    fn pixels(&self) -> Vec<[u8; 4]> {
        read_pixels(gpu(), &self.target)
    }
}

fn at(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIZE[0] + x) as usize]
}

fn close(a: [u8; 4], b: [u8; 4]) -> bool {
    a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 2)
}

#[track_caller]
fn assert_pixel(pixels: &[[u8; 4]], x: u32, y: u32, want: [u8; 4]) {
    let got = at(pixels, x, y);
    assert!(close(got, want), "pixel {x},{y} is {got:?}, not {want:?}");
}

const RESET: &str = "<style>body{margin:0}</style>";

#[test]
fn boxes_land_where_layout_put_them() {
    let _turn = turn();
    let mut s = Screen::new(&format!(
        "{RESET}<div style='height:100px;background:red'></div>\
         <div style='width:50px;height:50px;background:blue'></div>"
    ));
    s.draw(0.0);
    let p = s.pixels();
    assert_pixel(&p, 10, 0, RED);
    assert_pixel(&p, 299, 99, RED);
    assert_pixel(&p, 0, 100, BLUE);
    assert_pixel(&p, 49, 149, BLUE);
    assert_pixel(&p, 50, 120, WHITE);
    assert_pixel(&p, 10, 150, WHITE);
}

#[test]
fn scrolling_moves_whole_pixels_and_draws_each_tile_once() {
    let _turn = turn();
    // Stripes of 100 pixels, red then blue, 3,000 pixels down.
    let stripes: String = (0..30)
        .map(|i| {
            let color = ["red", "blue"][i % 2];
            format!("<div style='height:100px;background:{color}'></div>")
        })
        .collect();
    let mut s = Screen::new(&format!("{RESET}{stripes}"));
    let mut painted = 0;
    let mut y = 0.0;
    while y <= 2800.0 {
        painted += s.draw(y);
        y += 61.0;
    }
    s.draw(1030.0);
    let p = s.pixels();
    // 1030 is in a red stripe (1000 to 1100); 1100 is blue.
    assert_pixel(&p, 5, 0, RED);
    assert_pixel(&p, 5, 69, RED);
    assert_pixel(&p, 5, 70, BLUE);
    assert_pixel(&p, 5, 169, BLUE);
    assert_pixel(&p, 5, 170, RED);
    // Going back up finds every tile kept: none is drawn again.
    let mut again = 0;
    while y > 0.0 {
        y -= 61.0;
        again += s.draw(y.max(0.0));
    }
    let rows = (3000.0 / TILE).ceil() as usize;
    assert!(
        painted <= rows * 2,
        "painted {painted} tiles for {rows} rows"
    );
    assert_eq!(again, 0, "tiles drawn again on the way back up");
}

#[test]
fn see_through_and_clipped_boxes() {
    let _turn = turn();
    let mut s = Screen::new(&format!(
        "{RESET}<div style='height:50px;background:red;opacity:0.5'></div>\
         <div style='width:100px;height:50px;overflow:hidden'>\
           <div style='width:200px;height:200px;background:blue'></div></div>"
    ));
    s.draw(0.0);
    let p = s.pixels();
    let half = at(&p, 10, 10);
    assert!(
        close(half, [255, 128, 128, 255]) || close(half, [255, 127, 127, 255]),
        "half see-through red over white is {half:?}"
    );
    assert_pixel(&p, 99, 60, BLUE);
    assert_pixel(&p, 100, 60, WHITE);
    assert_pixel(&p, 50, 100, WHITE);
}

#[test]
fn fixed_boxes_stay_put_while_scrolling() {
    let _turn = turn();
    let mut s = Screen::new(&format!(
        "{RESET}<div style='position:fixed;top:0;left:0;width:40px;height:20px;background:green'></div>\
         <div style='height:2000px;background:blue'></div>"
    ));
    s.draw(500.0);
    let p = s.pixels();
    assert_pixel(&p, 5, 5, GREEN);
    assert_pixel(&p, 39, 19, GREEN);
    assert_pixel(&p, 40, 5, BLUE);
    assert_pixel(&p, 5, 20, BLUE);
}

#[test]
fn borders_take_each_sides_color() {
    let _turn = turn();
    let mut s = Screen::new(&format!(
        "{RESET}<div style='width:80px;height:80px;border:10px solid;\
         border-color:red green blue black'></div>"
    ));
    s.draw(0.0);
    let p = s.pixels();
    assert_pixel(&p, 50, 3, RED);
    assert_pixel(&p, 96, 50, GREEN);
    assert_pixel(&p, 50, 96, BLUE);
    assert_pixel(&p, 3, 50, [0, 0, 0, 255]);
    assert_pixel(&p, 50, 50, WHITE);
}

#[test]
fn a_shadow_shows_only_outside_its_box() {
    let _turn = turn();
    let mut s = Screen::new(&format!(
        "{RESET}<div style='margin:10px;width:60px;height:20px;box-shadow:0 4px red'></div>\
         <div style='margin:40px 10px;width:60px;height:40px;border-radius:12px;\
         box-shadow:0 0 6px 4px blue'></div>"
    ));
    s.draw(0.0);
    let p = s.pixels();
    // The box has no background, so the page shows through it.
    assert_pixel(&p, 40, 20, WHITE);
    assert_pixel(&p, 40, 32, RED);
    assert_pixel(&p, 40, 90, WHITE);
    assert_pixel(&p, 12, 80, WHITE);
}

#[test]
fn text_is_drawn_with_the_fonts_it_was_shaped_with() {
    let _turn = turn();
    let mut s = Screen::with(list(
        &format!("{RESET}<p style='margin:0;font:40px/50px sans-serif'>MMMM</p>"),
        true,
    ));
    s.draw(0.0);
    let p = s.pixels();
    let ink = |x0: u32, x1: u32, y0: u32, y1: u32| {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| at(&p, x, y)[0] < 128)
            .count()
    };
    assert!(ink(0, 150, 0, 50) > 200, "the letters left too little ink");
    assert_eq!(ink(0, 300, 60, 200), 0, "ink below the line");
}

#[test]
fn a_tile_left_empty_shows_the_page_background() {
    let _turn = turn();
    let mut s = Screen::new(&format!(
        "{RESET}<div style='width:50px;height:50px;background:red'></div>"
    ));
    s.draw(0.0);
    assert_pixel(&s.pixels(), 5, 5, RED);
    // The box is gone: its tile now holds nothing and is not drawn, so
    // its old pixels must not show through.
    s.renderer.show(list(RESET, false));
    s.draw(0.0);
    assert_pixel(&s.pixels(), 5, 5, WHITE);
}

#[test]
fn a_tile_of_one_color_is_filled_whole_and_changes_with_the_page() {
    let _turn = turn();
    // The first tile lies wholly under the red box; the second sticks
    // out past it, so it is drawn.
    let red = format!("{RESET}<div style='height:300px;background:red'></div>");
    let mut s = Screen::new(&red);
    s.draw(0.0);
    let p = s.pixels();
    assert_pixel(&p, 0, 0, RED);
    assert_pixel(&p, 255, 199, RED);
    assert_pixel(&p, 290, 100, RED);
    // A box over the fill: the tile is drawn in the same slot.
    s.renderer.show(list(
        &format!(
            "{RESET}<div style='height:300px;background:red'>\
             <div style='width:20px;height:20px;background:blue'></div></div>"
        ),
        false,
    ));
    s.draw(0.0);
    let p = s.pixels();
    assert_pixel(&p, 5, 5, BLUE);
    assert_pixel(&p, 100, 100, RED);
    // And filled again, in a new color.
    s.renderer.show(list(
        &format!("{RESET}<div style='height:300px;background:green'></div>"),
        false,
    ));
    s.draw(0.0);
    assert_pixel(&s.pixels(), 5, 5, GREEN);
}

#[test]
fn the_first_frame_draws_tiles_only_down_to_the_screens_edge() {
    let _turn = turn();
    // Blue to 280 pixels down, red below: the second row of tiles, 256
    // to 512, shows only its top 44 pixels on a screen 300 tall.
    let page = list(
        &format!(
            "{RESET}<div style='height:280px;background:blue'></div>\
             <div style='height:300px;background:red'></div>"
        ),
        false,
    );
    let mut s = Screen::sized(page, [SIZE[0], 300]);
    assert_eq!(s.draw(0.0), 4);
    let p = s.pixels();
    assert_pixel(&p, 5, 270, BLUE);
    assert_pixel(&p, 5, 299, RED);
    // The next frame draws the two cut tiles whole, and then all is done.
    assert_eq!(s.draw(0.0), 2);
    assert_eq!(s.draw(0.0), 0);
    // Their lower parts were drawn, not kept from the first frame.
    assert_eq!(s.draw(200.0), 0);
    let p = s.pixels();
    assert_pixel(&p, 5, 70, BLUE);
    assert_pixel(&p, 5, 290, RED);
}

#[test]
fn a_change_draws_only_the_tiles_it_touches() {
    let _turn = turn();
    let page = |color: &str| {
        list(
            &format!(
                "{RESET}<div style='height:600px;background:blue'></div>\
                 <div style='height:20px;background:{color}'></div>"
            ),
            false,
        )
    };
    // Scrolled to the bottom, 420 pixels down.
    let mut s = Screen::with(page("red"));
    s.draw(420.0);
    s.renderer.show(page("green"));
    // The change is at 600 to 620: one row of tiles, two across.
    assert_eq!(s.draw(420.0), 2);
    assert_eq!(s.draw(420.0), 0);
    assert_pixel(&s.pixels(), 5, 185, GREEN);
    assert_pixel(&s.pixels(), 5, 175, BLUE);
}

#[test]
fn animations_move_boxes_each_frame_and_then_settle() {
    let _turn = turn();
    let mut s = Screen::new(&format!(
        "{RESET}<style>@keyframes slide{{from{{transform:translateX(0)}}\
         to{{transform:translateX(100px)}}}}</style>\
         <div style='width:50px;height:50px;background:blue;\
         animation:slide 1s linear'></div>\
         <div style='height:450px;background:green'></div>"
    ));
    assert!(s.draw_at(0.0, 0.0));
    let p = s.pixels();
    assert_pixel(&p, 25, 25, BLUE);
    assert_pixel(&p, 75, 25, WHITE);
    assert!(s.draw_at(0.0, 0.5));
    let p = s.pixels();
    assert_pixel(&p, 25, 25, WHITE);
    assert_pixel(&p, 75, 25, BLUE);
    assert_pixel(&p, 75, 75, GREEN);
    // Scrolled, the moving box goes up with the page.
    assert!(s.draw_at(10.0, 0.5));
    assert_pixel(&s.pixels(), 75, 35, BLUE);
    // Over: back where layout put it, drawn in the tiles again.
    assert!(!s.draw_at(0.0, 2.0));
    let p = s.pixels();
    assert_pixel(&p, 25, 25, BLUE);
    assert_pixel(&p, 75, 25, WHITE);
    assert!(s.renderer.list().lifted.is_empty());
}

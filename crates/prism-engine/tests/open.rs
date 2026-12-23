// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Opening pages by their address, from a small server on this computer.
#![cfg(all(feature = "js", feature = "net"))]

use prism_engine::{Engine, Parts};
use prism_layout::Fixed;
use prism_net::{Fetcher, Url};
use prism_paint::{DisplayList, ItemKind};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::Arc;

const PAGE: &str = "<!DOCTYPE html><title>Shop</title>
    <link rel=stylesheet href=css/main.css>
    <link rel=stylesheet href=print.css media=print>
    <link rel='alternate stylesheet' href=print.css>
    <link rel=stylesheet href=gone.css>
    <style>@import 'css/more.css'; #e { height: 9px }</style>
    <script src=js/a.js></script>
    <body><img id=j src=red.jpg><img id=w src=red.webp height=16><img id=g src=gone.png alt=''>
    <div id=b></div><div id=c>x</div><div id=d>x</div><div id=e>x</div>
    <p id=p><a href='/next?q=1#x'>next page</a></p>
    <script>console.log(typeof fromFile, document.getElementById('c').offsetHeight)</script>";

/// The kind and bytes of the file at `path`.
fn file(path: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match path {
        "/a/" => ("text/html", PAGE.as_bytes()),
        "/a/css/main.css" => (
            "text/css",
            b"@import url(deep/c.css); body { margin: 0; font-size: 10px }
              #b { height: 20px; background: url(../green.png) }",
        ),
        "/a/css/deep/c.css" => (
            "text/css",
            b"@import '../main.css'; #c { height: 30px }
              @media print { #c { height: 1px } }",
        ),
        "/a/css/more.css" => ("text/css", b"#d { height: 40px } #e { height: 50px }"),
        "/a/print.css" => ("text/css", b"#c { height: 1px !important }"),
        "/a/js/a.js" => ("text/javascript", b"function fromFile() {}"),
        "/a/red.jpg" => ("image/jpeg", include_bytes!("files/red.jpg")),
        "/a/red.webp" => ("image/webp", include_bytes!("files/red.webp")),
        "/a/green.png" => ("image/png", include_bytes!("files/green.png")),
        "/note.txt" => ("text/plain", b"<b>plain</b>"),
        _ => return None,
    })
}

fn serve() -> Url {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut read = BufReader::new(stream.try_clone().expect("a stream"));
                let mut first = String::new();
                let _ = read.read_line(&mut first);
                let mut line = String::new();
                while read.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let path = first.split(' ').nth(1).unwrap_or("/");
                let (status, kind, body) = match file(path) {
                    Some((kind, body)) => ("200 OK", kind, body),
                    None => ("404 Not Found", "text/css", &b"#c { height: 1px }"[..]),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = (&stream).write_all(&[head.as_bytes(), body].concat());
            });
        }
    });
    Url::parse(&format!("http://{at}/a/")).expect("reads")
}

fn engine() -> Engine {
    let parts = Parts {
        shaper: Arc::new(Fixed),
        beams: false,
        script: Some(prism_engine::glow()),
    };
    Engine::new(parts, [400.0, 300.0])
}

/// The size of each picture drawn, and its first pixel.
fn pictures(list: &DisplayList) -> Vec<([f32; 2], [u8; 4])> {
    let picture = |i: &prism_paint::Item| match &i.kind {
        ItemKind::Picture(p) => Some((
            [i.rect[2], i.rect[3]],
            p.picture.pixels[..4].try_into().expect("a pixel"),
        )),
        _ => None,
    };
    list.items.iter().filter_map(picture).collect()
}

#[test]
fn a_page_comes_with_its_sheets_scripts_and_pictures() {
    let (base, net, mut engine) = (serve(), Fetcher::new(), engine());
    engine.open(&net, &base).expect("opens");
    assert_eq!(engine.title().as_deref(), Some("Shop"));
    assert_eq!(engine.take_console(), ["function 30"]);
    // The page shows before its pictures come.
    assert!(pictures(&engine.frame()).is_empty());
    assert!(engine.load_pictures(&net));
    let shown = pictures(&engine.frame());
    let sizes: Vec<[f32; 2]> = shown.iter().map(|p| p.0).collect();
    // The background, the JPEG at its own size, and the WebP twice as big.
    assert_eq!(sizes, [[400.0, 20.0], [16.0, 8.0], [32.0, 16.0]]);
    assert_eq!(shown[0].1, [0, 128, 0, 255]);
    let [r, g, b, a] = shown[1].1;
    assert!(r > 190 && g < 45 && b < 45 && a == 255, "{:?}", shown[1].1);
    assert_eq!(shown[2].1, [200, 30, 30, 255]);
    // Each is asked for once, the missing one too.
    assert!(!engine.load_pictures(&net));
    engine
        .run_script(
            "const h = id => document.getElementById(id).offsetHeight; console.log(h('d'), h('e'))",
        )
        .expect("runs");
    assert_eq!(engine.take_console(), ["40 9"]);
}

#[test]
fn links_lead_on() {
    let (base, net, mut engine) = (serve(), Fetcher::new(), engine());
    engine.open(&net, &base).expect("opens");
    let y = engine.part_at("p").expect("a paragraph");
    let link = engine.click(20.0, y + 5.0, 0.0).expect("a link");
    let to = engine.resolve(&link);
    assert_eq!(to, base.join("/next?q=1#x").ok());
    assert_eq!(engine.click(300.0, y + 5.0, 0.0), None);
    // A page that is not there still shows what the server says, and one
    // that cannot be reached leaves this page open.
    engine
        .open(&net, &base.join("/note.txt").expect("reads"))
        .expect("opens");
    engine
        .run_script("console.log(document.querySelector('pre').textContent)")
        .expect("runs");
    assert_eq!(engine.take_console(), ["<b>plain</b>"]);
    let nowhere = Url::parse("http://127.0.0.1:1/").expect("reads");
    assert!(engine.open(&net, &nowhere).is_err());
    assert!(engine.url().is_some_and(|u| u.path() == "/note.txt"));
}

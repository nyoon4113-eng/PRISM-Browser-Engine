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
        "/choices" => (
            "text/html",
            b"<!DOCTYPE html><style>* { margin: 0 } select, label { display: block; width: 200px;
                height: 20px; border: 0; padding: 0 }</style>
              <form method=post enctype=multipart/form-data><select name=s><option>a<option>b</select>
              <label><input type=radio name=r value=1>one</label>
              <label><input type=radio name=r value=2>two</label></form>",
        ),
        "/form" => (
            "text/html",
            b"<!DOCTYPE html><style>body { margin: 0 } input, textarea, button { display: block;
                width: 200px; height: 20px; margin: 0; padding: 0; border: 0 }</style>
              <form action='/find?old=1#x'><input name=q style='padding-left: 9px; box-sizing: border-box' placeholder='Search here' value=servo>
              <textarea name=more>a b</textarea><input name=no disabled value=1>
              <input type=hidden name=h value='1&2'><input type=checkbox name=c checked>
              <input type=checkbox name=d><select name=s><option>one<option selected value=2>two</select>
              <button name=go value=yes>Go</button><button name=stay type=button>Stay</button></form>
              <form method=post><input name=secret type=password></form>
              <script>document.addEventListener('input', e => console.log('typed', e.target.name));
                document.addEventListener('submit', e => { console.log('submit');
                  if (window.no) e.preventDefault() })</script>",
        ),
        "/beyond" => (
            "text/html",
            b"<!DOCTYPE html><script src=/a/js/a.js></script><p id=p>made by scripts</p>
              <noscript><p>made without</p></noscript><script>var a = /x/g</script>",
        ),
        "/beyond-file" => (
            "text/html",
            b"<!DOCTYPE html><script src=/new.js></script><noscript>made without</noscript>",
        ),
        "/broken" => (
            "text/html",
            b"<!DOCTYPE html>here<script>a b</script><noscript>made without</noscript>",
        ),
        "/empty" => (
            "text/html",
            b"<!DOCTYPE html><div id=app></div><script type=module>import 'x'</script>
              <noscript>made without</noscript>",
        ),
        "/new.js" => ("text/javascript", b"class A {}"),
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
fn a_page_can_be_looked_at_before_its_scripts_run() {
    let (base, net, mut engine) = (serve(), Fetcher::new(), engine());
    let page = net.get(&base).expect("comes");
    assert!(engine.begin(&net, &page));
    // Its style is there already, and nothing ran.
    assert!(engine.frame().size[1] > 90.0);
    assert!(engine.take_console().is_empty());
    engine.finish();
    assert_eq!(engine.take_console(), ["function 30"]);
    // Without scripts there is nothing to wait for, but a page all the same.
    assert_eq!(engine.title().as_deref(), Some("Shop"));
}

#[test]
fn links_lead_on() {
    let (base, net, mut engine) = (serve(), Fetcher::new(), engine());
    engine.open(&net, &base).expect("opens");
    let y = engine.part_at("p").expect("a paragraph");
    assert_eq!(
        engine.link_at(20.0, y + 5.0, 0.0).as_deref(),
        Some("/next?q=1#x")
    );
    let press = &engine.presses(9)[0];
    let is = (press.text.as_str(), press.link.as_str(), press.sends);
    assert_eq!(is, ("next page", "/next?q=1#x", false));
    assert_eq!(engine.link_at(300.0, y + 5.0, 0.0), None);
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

#[test]
fn a_form_is_filled_in_and_sent() {
    let url = serve();
    let mut engine = engine();
    engine
        .open(&Fetcher::new(), &url.join("/form").unwrap())
        .unwrap();
    let fields = engine.fields();
    let kinds: Vec<&str> = fields.iter().map(|f| f.kind.as_str()).collect();
    assert_eq!(kinds, ["text", "textarea", "select", "password"]);
    assert_eq!(fields[2].options, ["one", "two"]);
    assert_eq!(fields[2].chosen, 1);
    let q = &fields[0];
    assert_eq!(q.rect, [0.0, 0.0, 200.0, 20.0]);
    assert_eq!(q.pad, [9.0, 0.0]);
    assert_eq!(
        (q.value.as_str(), q.hint.as_str()),
        ("servo", "Search here")
    );
    assert_eq!(fields[1].value, "a b");

    let presses = engine.presses(9);
    let words: Vec<_> = presses.iter().map(|p| (p.text.as_str(), p.sends)).collect();
    assert_eq!(words, [("Go", true), ("Stay", false)]);
    assert_eq!(engine.presses(1).len(), 1);

    engine.type_in(q.node, "jay & co");
    assert_eq!(engine.fields()[0].value, "jay & co");
    let to = engine.send_form(q.node).expect("an address");
    assert_eq!(to.path(), "/find");
    assert_eq!(to.fragment(), None);
    // Enter sends no button's name; pressing one sends its own.
    let sent = "q=jay+%26+co&more=a+b&h=1%262&c=on&s=2";
    assert_eq!(to.query(), Some(sent));
    let go = engine.run_script("console.log(document.getElementsByTagName('button')[0].offsetTop)");
    assert!(go.is_ok());
    let out = engine.take_console();
    assert_eq!(out[..2], ["typed q", "submit"]);
    let top: f32 = out[2].parse().expect("a number");
    let to = engine.click(5.0, top + 5.0, 0.0).expect("an address");
    assert!(to.ends_with(&format!("{sent}&go=yes")), "{to}");
    // The plain button does nothing.
    assert_eq!(engine.click(5.0, top + 25.0, 0.0), None);

    assert_eq!(engine.take_form(), None);

    // The words of a form that is posted go in its body, where they do not
    // show; and the page can say no.
    engine.type_in(fields[3].node, "a&b=c");
    let to = engine.send_form(fields[3].node).expect("an address");
    assert_eq!((to.path(), to.query()), ("/form", None));
    let form = engine.take_form().expect("a form");
    assert_eq!(form.kind, "application/x-www-form-urlencoded");
    assert_eq!(form.body, b"secret=a%26b%3Dc");
    assert_eq!(engine.take_form(), None);
    engine.run_script("window.no = true").unwrap();
    assert_eq!(engine.send_form(q.node), None);
}

#[test]
fn choices_are_made_and_sent_in_parts() {
    let url = serve();
    let mut engine = engine();
    engine
        .open(&Fetcher::new(), &url.join("/choices").unwrap())
        .unwrap();
    let kind = &engine.fields()[0];
    assert_eq!((kind.kind.as_str(), kind.chosen), ("select", 0));
    let node = kind.node;
    engine.choose(node, 1);
    assert_eq!(engine.fields()[0].chosen, 1);
    // The words of a label stand for the button in it.
    engine.click(100.0, 30.0, 0.0);
    engine.click(100.0, 50.0, 0.0);
    engine.send_form(node).expect("an address");
    let form = engine.take_form().expect("a form");
    let line = form.kind.split_once("boundary=").expect("a line").1;
    let part = |n: &str, v: &str| {
        format!("--{line}\r\nContent-Disposition: form-data; name=\"{n}\"\r\n\r\n{v}\r\n")
    };
    let whole = part("s", "b") + &part("r", "2") + &format!("--{line}--\r\n");
    assert_eq!(String::from_utf8(form.body).unwrap(), whole);
}

#[test]
fn a_page_beyond_the_script_engine_opens_without_scripts() {
    let url = serve();
    let mut engine = engine();
    let mut words = |page: &str| {
        engine
            .open(&Fetcher::new(), &url.join(page).unwrap())
            .unwrap();
        engine.text(1000)
    };
    assert_eq!(words("/beyond"), "made by scripts\n");
    assert_eq!(words("/beyond-file"), "made without\n");
    // A mistake is a mistake in every browser, and changes nothing.
    assert_eq!(words("/broken"), "here\n");
    // Nothing would show at all: its scripts are of a kind that never ran.
    assert_eq!(words("/empty"), "made without\n");
}

#[test]
fn words_are_found_where_they_are() {
    let mut engine = engine();
    engine.load(
        "<!DOCTYPE html><style>body { margin: 0; font: 10px/20px x } p { margin: 0 }</style>
         <p>A Blue <b>jay</b><p style='visibility: hidden'>blue jay<p>the blue\n  JAY\u{130}",
    );
    let found = engine.find("blue jay", 9);
    let tops: Vec<f32> = found.iter().map(|f| f[0][1]).collect();
    assert_eq!(tops, [5.0, 45.0]);
    // Through a box: its rectangles touch, and take in every letter.
    let first = &found[0];
    let end = first.last().map(|r| r[0] + r[2]).unwrap();
    let wide: f32 = first.iter().map(|r| r[2]).sum();
    assert_eq!(first[0][0] + wide, end);
    assert_eq!(wide / 8.0, first[0][0] / 2.0);
    assert_eq!(engine.find("jay\u{130}", 9).len(), 1);
    assert_eq!(engine.find("e", 2).len(), 2);
    assert!(engine.find("", 9).is_empty());
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pages that are programs: they fetch, load modules, make elements of
//! their own and wait for things.

#![cfg(all(feature = "js", feature = "net"))]

use prism_engine::{Engine, Parts};
use prism_layout::Fixed;
use prism_net::{Fetcher, Url};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Serves `page` at `/`, and a few files a page can ask for.
fn serve(page: &'static str) -> Url {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            std::thread::spawn(move || {
                let mut read = BufReader::new(stream.try_clone().expect("a stream"));
                let mut head = String::new();
                while read.read_line(&mut head).is_ok_and(|n| n > 2) {}
                let lower = head.to_lowercase();
                let length = lower
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length: "));
                let mut sent = vec![0; length.map_or(0, |n| n.parse().expect("a length"))];
                read.read_exact(&mut sent).expect("a body");
                let path = head.split(' ').nth(1).unwrap_or("/");
                let (kind, more, body) = match path {
                    "/" => ("text/html", "", page.to_string()),
                    "/data.json" => ("application/json", "", r#"{"n": [1, 2, 3]}"#.into()),
                    "/shared" => (
                        "text/plain",
                        "Access-Control-Allow-Origin: *\r\n",
                        "ok".into(),
                    ),
                    "/private" => ("text/plain", "", "secret".into()),
                    "/echo" => ("text/plain", "", String::from_utf8(sent).expect("text")),
                    "/a.js" => (
                        "text/javascript",
                        "",
                        "import { two } from './b.js'; export const three = two + 1;
                         export default class {}"
                            .into(),
                    ),
                    "/b.js" => ("text/javascript", "", "export const two = 2".into()),
                    _ => ("text/plain", "", String::new()),
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\n{more}Content-Length: {}\r\n\
                     Connection: close\r\n\r\n",
                    body.len()
                );
                let _ = (&stream).write_all((head + &body).as_bytes());
            });
        }
    });
    Url::parse(&format!("http://{at}/")).expect("reads")
}

/// Opens `page` and lets it run until it has printed `lines` lines.
fn run(page: &'static str, lines: usize) -> Vec<String> {
    let parts = Parts {
        shaper: Arc::new(Fixed),
        beams: false,
        script: Some(prism_engine::glow()),
    };
    let mut engine = Engine::new(parts, [400.0, 300.0]);
    engine.open(&Fetcher::new(), &serve(page)).expect("opens");
    let start = Instant::now();
    let mut out = engine.take_console();
    while out.len() < lines && start.elapsed() < Duration::from_secs(20) {
        engine.tick(start.elapsed().as_secs_f64() * 1000.0);
        engine.frame();
        out.extend(engine.take_console());
        std::thread::sleep(Duration::from_millis(2));
    }
    out
}

#[test]
fn a_page_fetches_what_it_may_read() {
    // The same server under another name is another site.
    let page = "<script>(async () => {
        const data = await (await fetch('data.json')).json();
        console.log(data.n.length);
        const sent = await fetch('/echo', { method: 'POST', body: 'hello' });
        console.log(sent.status, await sent.text());
        const other = `http://localhost:${location.port}`;
        console.log(await fetch(other + '/shared').then((r) => r.text(), (e) => e.name));
        console.log(await fetch(other + '/private').then((r) => r.text(), (e) => e.name));
        const x = new XMLHttpRequest();
        x.open('GET', '/data.json'); x.responseType = 'json';
        x.onload = () => console.log(x.status, x.response.n[2]);
        x.send();
    })()</script>";
    assert_eq!(run(page, 5), ["3", "200 hello", "ok", "TypeError", "200 3"]);
}

#[test]
fn modules_run_in_order_and_on_demand() {
    let page = r#"<script type="importmap">{"imports": {"a": "./a.js"}}</script>
        <script type=module>
            import { three } from 'a';
            console.log(three, document.readyState);
            const { two } = await import('./b.js');
            console.log(two);
        </script>
        <script>console.log('first')</script>"#;
    assert_eq!(run(page, 3), ["first", "3 interactive", "2"]);
}

#[test]
fn a_page_makes_elements_of_its_own() {
    let page = "<x-hello name=you></x-hello><script>
        customElements.define('x-hello', class extends HTMLElement {
            static observedAttributes = ['name'];
            connectedCallback() { this.textContent = `Hello ${this.getAttribute('name')}`; }
            attributeChangedCallback(n, was, now) { console.log(n, was, now); }
        });
        const e = document.querySelector('x-hello');
        console.log(e.textContent);
        new MutationObserver((all) => console.log(all.length, all[0].type))
            .observe(e, { attributes: true, childList: true });
        e.setAttribute('name', 'me'); e.append('!');
    </script>";
    assert_eq!(
        run(page, 4),
        ["name null you", "Hello you", "name you me", "2 attributes"]
    );
}

#[test]
fn bytes_are_packed_and_unpacked() {
    let page = "Bytes<script>(async () => {
        const through = async (from, by) =>
            new Uint8Array(await new Response(new Blob([from]).stream().pipeThrough(by)).arrayBuffer());
        for (const how of ['gzip', 'deflate', 'deflate-raw']) {
            const packed = await through('ab'.repeat(999), new CompressionStream(how));
            const back = await through(packed, new DecompressionStream(how));
            console.log(how, packed.length < 60, new TextDecoder().decode(back) === 'ab'.repeat(999));
        }
        console.log(await through('no', new DecompressionStream('gzip')).catch((e) => e.name));
    })()</script>";
    assert_eq!(
        run(page, 4),
        [
            "gzip true true",
            "deflate true true",
            "deflate-raw true true",
            "TypeError"
        ]
    );
}

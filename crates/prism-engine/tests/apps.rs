// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Pages that are programs: they fetch, load modules, make elements of
//! their own and wait for things.

#![cfg(all(feature = "js", feature = "net"))]

use prism_engine::{Engine, Parts};
use prism_layout::{Fixed, Shaper};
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
    run_at(&serve(page), lines)
}

fn run_at(url: &Url, lines: usize) -> Vec<String> {
    run_with(Arc::new(Fixed), url, lines)
}

fn run_with(shaper: Arc<dyn Shaper>, url: &Url, lines: usize) -> Vec<String> {
    let parts = Parts {
        shaper,
        beams: false,
        script: Some(prism_engine::glow()),
    };
    let mut engine = Engine::new(parts, [400.0, 300.0]);
    engine.open(&Fetcher::new(), url).expect("opens");
    let start = Instant::now();
    let mut out = engine.take_console();
    let net = Fetcher::new();
    while out.len() < lines && start.elapsed() < Duration::from_secs(20) {
        engine.tick(start.elapsed().as_secs_f64() * 1000.0);
        engine.frame();
        engine.load_pictures(&net);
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

/// Scripts run in the order the page gives them, whichever comes first;
/// only `async` ones run when they are here. None waits for a later one.
#[test]
fn scripts_run_in_order_as_they_come() {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let at = server.local_addr().expect("an address");
    let (ran, slow) = std::sync::mpsc::channel::<()>();
    let slow = Arc::new(std::sync::Mutex::new(slow));
    std::thread::spawn(move || {
        for stream in server.incoming().flatten() {
            let (ran, slow) = (ran.clone(), slow.clone());
            std::thread::spawn(move || {
                let mut read = BufReader::new(stream.try_clone().expect("a stream"));
                let mut head = String::new();
                while read.read_line(&mut head).is_ok_and(|n| n > 2) {}
                let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
                let (kind, body) = match &*path {
                    "/" => (
                        "text/html",
                        "<script async src=/late.js></script><script defer src=/defer.js></script>
                         <script src=/one.js></script><script>console.log('here')</script>
                         <script src=/gone.js></script><script src=/two.js></script>"
                            .to_owned(),
                    ),
                    // The last of the page's own scripts asks for this, so
                    // the slow one is sent only after all others ran.
                    "/ran" => {
                        ran.send(()).expect("someone waits");
                        ("text/plain", String::new())
                    }
                    "/late.js" => {
                        let slow = slow.lock().expect("one waits");
                        let all = slow.recv_timeout(Duration::from_secs(20)).is_ok();
                        ("text/javascript", format!("console.log('late', {all})"))
                    }
                    "/one.js" => {
                        std::thread::sleep(Duration::from_millis(150));
                        ("text/javascript", "console.log('one')".to_owned())
                    }
                    "/two.js" => ("text/javascript", "console.log('two')".to_owned()),
                    "/defer.js" => (
                        "text/javascript",
                        "console.log('defer'); fetch('/ran')".to_owned(),
                    ),
                    _ => ("", String::new()),
                };
                let status = if kind.is_empty() {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let length = body.len();
                let mut to = stream;
                let _ = write!(
                    to,
                    "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
            });
        }
    });
    let url = Url::parse(&format!("http://{at}/")).expect("a url");
    let out = run_at(&url, 5);
    assert_eq!(out, ["one", "here", "two", "defer", "late true"]);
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

#[test]
fn scripts_draw() {
    let page = "<canvas id=c width=8 height=4></canvas><script>
        const at = (x, y) => [...c.getContext('2d').getImageData(x, y, 1, 1).data].join();
        const g = c.getContext('2d');
        g.fillStyle = 'red'; g.fillRect(0, 0, 4, 4);
        g.globalAlpha = 0.5; g.fillStyle = '#00f'; g.fillRect(2, 0, 4, 4);
        console.log(at(0, 0), at(3, 0), at(5, 0), at(7, 0));
        const p = new Path2D('M0 0H4V4H0Z');
        console.log(g.isPointInPath(p, 1, 1), g.isPointInPath(p, 5, 1), g.measureText('ab').width > 0);
        const other = new OffscreenCanvas(2, 2), o = other.getContext('2d');
        o.fillStyle = 'lime'; o.fillRect(0, 0, 2, 2);
        g.globalAlpha = 1; g.setTransform(2, 0, 0, 2, 0, 0); g.drawImage(other, 0, 0);
        console.log(at(3, 3), c.toDataURL().slice(0, 22));
        c.width = 8; console.log(at(0, 0));
    </script>";
    assert_eq!(
        run(page, 4),
        [
            "255,0,0,255 127,0,128,255 0,0,255,128 0,0,0,0",
            "true false true",
            "0,255,0,255 data:image/png;base64,",
            "0,0,0,0"
        ]
    );
}

#[test]
fn workers_answer() {
    let page = "<canvas id=c width=8 height=4></canvas><script>(async () => {
        const code = `onmessage = async ({ data }) => {
            if (data.canvas) {
                const g = data.canvas.getContext('2d'); g.fillRect(0, 0, 8, 4);
                return postMessage(data.canvas.transferToImageBitmap ? 'drew' : 'no');
            }
            if (data.port) return data.port.postMessage(typeof document + ' ' + self.name);
            if (data.bytes) { data.bytes[0]++; return postMessage(data.bytes, [data.bytes.buffer]); }
            if (data === 'fail') throw new Error('oh');
            data.set.add(3); postMessage(data);
        }`;
        const w = new Worker(URL.createObjectURL(new Blob([code])), { name: 'ann' });
        const next = (on, kind) => new Promise((r) => on.addEventListener(kind, r, { once: true }));
        const ask = async (m, t) => { w.postMessage(m, t); return (await next(w, 'message')).data; };
        const o = { set: new Set([1]), when: new Date(7) }; o.me = o;
        const got = await ask(o);
        console.log(got.me === got, [...got.set], got.when.getTime(), o.set.size);
        const bytes = new Uint8Array([1, 2]);
        console.log([...await ask({ bytes }, [bytes.buffer])], bytes.length);
        const { port1, port2 } = new MessageChannel(); port1.start();
        w.postMessage({ port: port2 }, [port2]);
        console.log((await next(port1, 'message')).data);
        const canvas = c.transferControlToOffscreen();
        console.log(await ask({ canvas }, [canvas]));
        w.onerror = (e) => { e.preventDefault(); console.log(e.message); };
        w.postMessage('fail'); await next(w, 'error');
        try { w.postMessage(() => 1); } catch (e) { console.log(e.name); }
        w.terminate();
    })()</script>";
    assert_eq!(
        run(page, 6),
        [
            "true [ 1, 3 ] 7 1",
            "[ 2, 2 ] 0",
            "undefined ann",
            "drew",
            "Uncaught Error: oh",
            "DataCloneError"
        ]
    );
}

#[test]
fn workers_have_what_pages_have() {
    let page = "<script>(async () => {
        const code = `self.addEventListener('message', async ({ data }) => {
            const kept = await caches.open('a');
            await kept.put('https://x.test/1', new Response('one'));
            const again = await (await caches.match('https://x.test/1')).text();
            // Lists that came in a message, read often enough to be compiled.
            let bad = 0;
            for (let i = 0; i < 3000; i++) if (structuredClone(data).map((x) => x).length !== 3) bad++;
            postMessage([location.protocol, again, bad].join(' '));
        })`;
        const w = new Worker(URL.createObjectURL(new Blob([code])));
        w.onmessage = (e) => console.log(e.data); w.onerror = (e) => console.log(e.message);
        w.postMessage([1, [2], { three: 3 }]);
    })()</script>";
    assert_eq!(run(page, 1), ["blob: one 0"]);
}

#[test]
fn an_address_keeps_its_part() {
    let mut url = serve("<p>a</p><script>console.log({ ...location }.hash)</script>");
    url.set_fragment(Some("a/b"));
    assert_eq!(run_at(&url, 1), ["#a/b"]);
    let net = Fetcher::new();
    let page = net.visit(&url.clone().into()).expect("comes");
    assert_eq!(page.url, url);
}

/// Where a machine has no OpenGL ES there is nothing to test, unless
/// `PRISM_NEEDS_GL` says that there must be.
#[test]
#[cfg(feature = "webgl")]
fn pages_draw_with_webgl() {
    let page = "<canvas id=c width=8 height=8></canvas><script>
        const draw = (canvas, kind) => {
            const gl = canvas.getContext(kind); if (!gl) return 'none';
            const program = gl.createProgram();
            for (const [type, code] of [
                [gl.VERTEX_SHADER, 'attribute vec2 at; void main() { gl_Position = vec4(at, 0., 1.); }'],
                [gl.FRAGMENT_SHADER, 'precision mediump float; uniform sampler2D t; void main() { gl_FragColor = texture2D(t, vec2(.5)); }'],
            ]) {
                const s = gl.createShader(type); gl.shaderSource(s, code); gl.compileShader(s);
                if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) return gl.getShaderInfoLog(s);
                gl.attachShader(program, s);
            }
            gl.linkProgram(program); gl.useProgram(program);
            gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
            gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array([10, 200, 30, 255]));
            gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
            gl.bindBuffer(gl.ARRAY_BUFFER, gl.createBuffer());
            gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
            const at = gl.getAttribLocation(program, 'at');
            gl.enableVertexAttribArray(at); gl.vertexAttribPointer(at, 2, gl.FLOAT, false, 0, 0);
            gl.drawArrays(gl.TRIANGLES, 0, 3);
            const out = new Uint8Array(4); gl.readPixels(4, 4, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, out);
            return [...out, gl.getError()].join();
        };
        console.log(draw(c, 'webgl'));
        const w = new Worker(URL.createObjectURL(new Blob([
            `const draw = ${draw}; postMessage(draw(new OffscreenCanvas(8, 8), 'webgl2'))`])));
        w.onmessage = (e) => console.log(e.data); w.onerror = (e) => console.log(e.message);
        </script>";
    let out = run(page, 2);
    if out[0] != "none" || std::env::var_os("PRISM_NEEDS_GL").is_some() {
        assert_eq!(out, ["10,200,30,255,0"; 2]);
    }
}

#[test]
fn sockets_stay_open() {
    let server = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = server.local_addr().expect("an address").port();
    std::thread::spawn(move || {
        let (stream, _) = server.accept().expect("a caller");
        let mut line = tungstenite::accept(stream).expect("a socket");
        while let Ok(m) = line.read() {
            if m.is_text() || m.is_binary() {
                line.send(m).expect("still there");
            }
        }
    });
    let page = format!(
        "<script>
        const s = new WebSocket('ws://127.0.0.1:{port}/'); s.binaryType = 'arraybuffer';
        try {{ s.send('early'); }} catch (e) {{ console.log(e.name); }}
        s.onopen = () => {{ s.send('hé'); s.send(new Uint8Array([1, 2])); }};
        s.onmessage = ({{ data }}) => {{
            if (typeof data === 'string') return console.log(data);
            console.log(data.byteLength); s.close(3001, 'enough');
        }};
        s.onclose = (e) => console.log(e.code, e.reason, e.wasClean, s.readyState);
        </script>"
    );
    let out = run(page.leak(), 4);
    assert_eq!(out, ["InvalidStateError", "hé", "2", "3001 enough true 3"]);
}

#[test]
fn databases_keep_and_take_back() {
    let page = "<script>(async () => {
        const done = (r) => new Promise((y, n) => {
            r.onsuccess = () => y(r.result); r.onerror = (e) => { e.preventDefault(); n(r.error); };
        });
        const ended = (t) => new Promise((y) => { t.oncomplete = () => y('kept'); t.onabort = () => y('gone'); });
        const open = indexedDB.open('d', 2);
        open.onupgradeneeded = (e) => {
            console.log(e.oldVersion, e.newVersion);
            open.result.createObjectStore('s', { keyPath: 'id', autoIncrement: true })
                .createIndex('name', 'name', { unique: true });
        };
        const db = await done(open);
        const at = (mode) => db.transaction('s', mode).objectStore('s');
        let s = at('readwrite'); s.add({ name: 'b' }); s.add({ name: 'a', more: new Map([[1, 2]]) });
        console.log(await ended(s.transaction));
        console.log((await done(at().index('name').getAll())).map((r) => r.id + r.name));
        s = at('readwrite');
        console.log(await done(s.add({ name: 'a' })).catch((e) => e.name));
        s.delete(1); s.transaction.abort();
        console.log(await ended(s.transaction), await done(at().count()));
        const keys = []; at().openCursor(IDBKeyRange.lowerBound(1), 'prev').onsuccess = ({ target }) => {
            const c = target.result; if (c) { keys.push(c.key); c.continue(); } else console.log(keys);
        };
    })()</script>";
    assert_eq!(
        run(page, 6),
        [
            "0 2",
            "kept",
            "[ '2a', '1b' ]",
            "ConstraintError",
            "gone 2",
            "[ 2, 1 ]"
        ]
    );
}

#[test]
fn elements_are_known_by_their_ids() {
    let page = "<p id=one>1</p><p id=two>2</p><script>
        var two = 5; console.log(one.textContent, window.one === one, two, typeof three);
    </script>";
    assert_eq!(run(page, 1), ["1 true 5 undefined"]);
}

/// `files/numbers.wasm` is made from this, with a function `log` and a
/// memory `mem` among what it imports:
/// ```wat
/// (func (export "add") (param i32 i32) (result i32) ...)
/// (func (export "fib") (param i32) (result i32) ...)
/// (func (export "calls") (param i32) (result i32) ...) ;; sums log(n, 0.5)
/// (func (export "big") (param i64) (result i64) ...)   ;; three times
/// (func (export "oob") ...) (func (export "un") unreachable)
/// (func (export "grow") (result i32) ...) (func (export "same") (param externref) (result externref) ...)
/// (func (export "store") (param i32 i32) ...) (func (export "spin") (loop br 0))
/// ```
const NUMBERS: &[u8] = include_bytes!("files/numbers.wasm");

#[test]
fn web_assembly_runs() {
    let page = format!(
        "<script>(async () => {{
        const bytes = new Uint8Array({NUMBERS:?});
        const fails = (f) => {{ try {{ return f(); }} catch (e) {{ return e.name; }} }};
        const mem = new WebAssembly.Memory({{ initial: 1, maximum: 4 }});
        const env = {{ mem, g: 1, log: (a, b) => a * 2 * b, ref: (x) => x }};
        const {{ module, instance }} = await WebAssembly.instantiate(bytes, {{ env }});
        const x = instance.exports;
        console.log(x.add(2, '3'), x.fib(12), x.calls(4), x.big(5n));
        console.log(fails(x.oob), fails(x.un), fails(() => x.big(1)));
        const o = {{}}; console.log(x.same(o) === o, x.tab.get(0) === x.add);
        const all = new Uint8Array(mem.buffer); x.store(3, 7); console.log(all[3], x.grow(), all.length, mem.buffer.byteLength);
        env.log = () => {{ throw new RangeError('mine'); }};
        console.log(fails(() => new WebAssembly.Instance(module, {{ env }}).exports.calls(1)));
        console.log(fails(() => new WebAssembly.Instance(module, {{ env: {{}} }})), WebAssembly.validate(bytes.slice(0, 20)));
        const code = `onmessage = async ({{ data }}) => {{
            const env = {{ mem: new WebAssembly.Memory({{ initial: 1, maximum: 4 }}), g: 1, log() {{}}, ref() {{}} }};
            const x = (await WebAssembly.instantiate(data, {{ env }})).exports;
            postMessage(x.fib(10)); x.spin();
        }}`;
        const w = new Worker(URL.createObjectURL(new Blob([code])));
        w.onmessage = (e) => {{ console.log(e.data); w.terminate(); }}; w.postMessage(module);
        }})()</script>"
    );
    assert_eq!(
        run(page.leak(), 7),
        [
            "5 144 10 15n",
            "RuntimeError RuntimeError TypeError",
            "true true",
            "7 1 0 131072",
            "RangeError",
            "LinkError false",
            "55"
        ]
    );
}

#[test]
fn a_page_draws_with_the_font_it_brings() {
    // In this font an `a` is three times as wide as the letters are high.
    const FONT: &str = include_str!("boxes.txt");
    let page = format!(
        "<style>@font-face{{font-family:Boxes;src:url(data:font/woff2;base64,{FONT})}}
         span{{font:20px Boxes,monospace}}</style><span>aa</span><script>(async () => {{
         const span = document.querySelector('span'), wide = () => Math.round(span.offsetWidth);
         const pen = document.createElement('canvas').getContext('2d'); pen.font = '10px Mine, monospace';
         const drawn = () => Math.round(pen.measureText('a').width), was = drawn();
         await document.fonts.load('20px Boxes'); await document.fonts.ready;
         console.log(wide(), document.fonts.check('20px Boxes'));
         const bytes = Uint8Array.from(atob('{FONT}'), (c) => c.charCodeAt(0));
         const mine = new FontFace('Mine', bytes.buffer); console.log(mine.status);
         document.fonts.add(await mine.load());
         console.log(was < 10, drawn(), mine.status, document.fonts.size);
         const bad = new FontFace('Bad', new Uint8Array([1, 2, 3]).buffer);
         console.log(bad.family);
         }})()</script>"
    );
    let url = serve(page.leak());
    let shaper: Arc<dyn Shaper> = Arc::new(prism_text::TextShaper::new(Arc::new(
        prism_text::FontDb::system(),
    )));
    assert_eq!(
        run_with(shaper, &url, 4),
        ["120 true", "loaded", "true 30 loaded 1", "Bad"]
    );
}

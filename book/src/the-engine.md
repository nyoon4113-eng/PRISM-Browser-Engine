# The engine: how the parts plug in

Each stage of PRISM is its own crate, and each one makes plain data for the next: the Tiny DOM's tables, the computed styles, the laid-out boxes, the display list. The `prism-engine` crate is the hub that connects them. It owns one open page, runs the stages in order, and is the one place where the parts that can be swapped plug in.

**How it works**

1. **The stages hand over data, not calls.** HTML becomes the Tiny DOM (`prism-dom`), style writes each element's style record number into it (`prism-css`), layout turns it into boxes (`prism-layout`) and paint turns the boxes into a display list (`prism-paint`). Nothing is copied or wrapped between stages, so the engine adds no work of its own: its speed test draws the same article through the engine and through the stages called by hand, checks that both draw exactly the same items, and prints both times.

2. **Three parts plug in.** Only the parts that have, or will have, more than one version get an interface:

   - **A script engine**, through the `Script` trait: one function, `run`, that runs a script. A script engine reaches the page only through a `Window`, which can print to the console, find an element by its `id`, and give an element's border box or padding box. Nodes are plain numbers, their rows in the Tiny DOM, so the script engine never sees the DOM itself. PRISM JS plugs in this way, and so can any other engine, in a few lines.
   - **A text shaper**, through layout's `Shaper` trait: the computer's fonts (`prism-text`), or the fixed-width shaper the tests use.
   - **A renderer**, which takes the display list. The viewer hands it to the GPU stage (`prism-gpu`); a test can just read it.

3. **Style and layout run only when needed.** The engine keeps the last pass's boxes until the page or the window's size changes. When a script reads `offsetWidth` or calls `getBoundingClientRect()`, PRISM JS asks its host through Refraction, the host asks the `Window`, and the `Window` lays the page out only if something changed since the last pass. A script that reads layout thousands of times from a page it has not changed pays for one pass, and each read after it is a lookup. The Tiny DOM's change tracking says whether the page changed.

4. **Each page gets a fresh script engine.** Loading a page makes a new one, so nothing a script leaves behind reaches the next page. The page's inline scripts run in order after it is read, as if each were marked `defer`. A script that throws prints its error to the console and the rest still run. Scripts are given a limit on how much they may run and how much memory they may keep, so a page that loops forever stops instead of freezing the viewer.

5. **One question at a time changes the page.** A node in JavaScript is a small object that holds only the node's number. Reading `el.textContent`, setting `el.id` or calling `appendChild` each becomes one `Ask` to the host's `page` function, which answers it from the Tiny DOM or edits it. So the whole DOM API needs one function in the host interface and one table of properties in PRISM JS. The same node always gives the same object, so `===` works; an object that nothing refers to is freed and made again when it is needed.

6. **A page is opened by its address.** `Engine::open` fetches the page, then its style sheets and scripts together, so it waits for the slowest one and not for all of them in turn; sheets that import others take one more round for each level. The page shows as soon as these are here. Its pictures come after, and the page is drawn again with them: `<img>`s are listed from the page, and background pictures are listed by the paint stage as it meets them, so only the ones that show are fetched. The network part, `prism-net`, is small: `hyper` (HTTP/1.1 and HTTP/2) and `rustls` do the hard work, and PRISM adds asking for the files a page names while the page itself is still coming, which addresses a page may ask for (a page from the web cannot read files or the private network, not even by being sent there), limits on size and time, and finding a page's encoding.

7. **The page has no clock of its own.** The window says what was clicked (`Engine::click`) and what time it is (`Engine::tick`), and the engine says when it next has something to do. So the loader thread sleeps while a page is still, and a page driven with the same clicks and times always does the same.

8. **Light Trail still replays.** Every answer of the page goes into the Light Trail, as layout reads do, so a recorded run that reads or changes the page replays exactly without it.

**What it supports so far**

- Opening a page by its address or from its HTML, running its scripts, laying it out for a window size and building its display list.
- Finding nodes (`getElementById`, `querySelector`, `closest`), walking them, making, moving and removing them, `innerHTML`, `textContent`, attributes, `classList`, `dataset`, `style` and `getComputedStyle`. A change shows in the next frame, and in the next layout read.
- Hiding `<noscript>` when scripts run.
- Clicks, `addEventListener` and `onclick`, events a script makes, `setTimeout`, `setInterval` and `requestAnimationFrame`. After its listeners, a click opens a link, a `<details>` or ticks a checkbox, unless the page said no.
- Every layout property PRISM JS knows (`offset...`, `client...`, `scroll...`, `getBoundingClientRect()`).
- Building without PRISM JS (the `js` feature), with scripts left unrun or run by another engine.

**Pages that are programs.** `fetch` and `XMLHttpRequest` with the web's rules on what a page may read from other sites, modules and import maps, custom elements, observers, live lists, history, storage, forms and typing. The library behind these is written in JavaScript and lives in `prism-js/src/lib/page/`; what it needs from the engine it asks for by name, and `more.rs` and `web.rs` answer. A function is compiled when it is first called, since a big site calls only some of what it sends. Scripts are read into syntax trees on the threads that fetch them (`prism-js/src/ready.rs`), so the page goes on meanwhile, and a script that two pages share is read once.

**Drawing, and what runs beside the page.** Each of these is a part of its own:

- **Canvas** (`prism-canvas`, `canvas.rs`): scripts write what they draw as a list of numbers, and it is drawn all at once with `tiny-skia` when the turn ends or when they read it. Text goes through PRISM's own shaping. A canvas that shows another site's picture cannot be read.
- **WebGL** (`prism-webgl`, `glass.rs`, `webgl.js`): WebGL 1 and 2 are OpenGL ES with rules on top. On Windows the OpenGL ES is ANGLE, the part Chrome and Firefox use for this too; elsewhere it is the system's own. The library keeps the rules, a turn's calls cross to Rust as one list of numbers, and the finished picture is read back and shown like any other canvas.
- **The mouse**: a page hears the button go down, every move while it is down, and the button come up, and an element can ask for all of it (`setPointerCapture`), so one can draw on a page or pull a map. What is under the mouse is found with every box where its `transform` puts it.
- **Workers** (`worker.rs`): a thread with a PRISM JS engine of its own and the same network. It shares nothing with its page. What they say to each other is written as bytes (`prism-js/src/pack.rs`), and an `OffscreenCanvas` sends its picture back after each turn.
- **WebSocket** (`prism-net/src/socket.rs`): a thread for each, on `tungstenite`, under the same rules as every other request.
- **Databases** (`prism-net/src/base.rs`, `data.js`): Rust keeps tables of bytes in the order of their keys and can take back what a transaction did; the library makes IndexedDB of them. They last as long as the program does, like cookies.
- **WebAssembly** (`prism-js/src/wasm.rs`): compiled and run by Wasmtime. A large module is first made quickly (Winch) and made well (Cranelift) in the background, for the next time.

- **Fonts of pages** (`prism-css/src/face.rs`, `prism-text/src/web.rs`): a font is asked for when a letter needs it, before any picture, and until it is here the text shows in the next font of the list. `FontFace` and `document.fonts` work in pages and workers.
- **The mouse and the keyboard in styles**: `:hover`, `:active`, `:focus` and their kin are bits the DOM keeps for a few elements. When they change, only elements some rule asks this of are styled again.
- **Pages before they are opened** (`prism-net/src/early.rs`): `Fetcher::prepare` fetches a page somebody seems about to go to, with the files it names. It is for plain pages of sites that do not know the person, and leaves no cookie unless somebody goes there.
- **Files for the next visit** (`prism-net/src/keep.rs`, `disk.rs`): a file is kept as long as its server allows. After that PRISM asks whether it changed, and a server that says no sends nothing again. With `Fetcher::use_folder` files are also kept on disk, up to 256 MB, for the next time PRISM runs: only files any visitor gets, and none while the rules hide the person. `Fetcher::sign_out` deletes them.
- **Work done once**: style sheets that were parsed (`prism-css/src/shelf.rs`) and pictures that were decoded (`load.rs`) are shared by all pages. A sheet that comes late is added to the rules that are there, and scripts run as soon as they and those before them are here.

**What it leaves for later**

- Showing shadow trees and slots: scripts can make them, but they are not drawn yet.
- Service workers, memory shared between workers, and server-sent events.
- A sandbox. Until then, pages run in the same program as the window.
- Showing a page while it is still arriving.
- Styling and laying out only what changed. Today a change means a whole new pass, as the viewer always did.
- One Beam Router shared by every stage. With beams on, styling and layout each keep their own.

**How we check it**

- **The engine tests.** A page goes through every stage; scripts find elements and read the right sizes; a thousand layout reads cost one pass; a new window size lays the page out again and the same size does not; failing scripts report and the rest run; every page gets a fresh script engine; and a second, tiny script engine plugs in the same way PRISM JS does.
- **The speed test** (`cargo bench -p prism-engine --bench frame`). The same article is opened and laid out again at a new width, through the engine and through the stages called by hand, taking turns. Both must draw exactly the same items. It also times thousands of layout reads from a script and the page's own scripts.

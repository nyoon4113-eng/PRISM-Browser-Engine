# Appendix B: Build plan

> These are earlier working notes. Where they differ from the main chapters, the main chapters and the PRISM JS design chapter are newer.

PRISM is built in six stages, each one a working program before the next begins, with every line of code justified and measured. The core target is under 40,000 lines for a browser that renders real pages, before JavaScript.

### Lean code rules

Short code is the goal, but never at the cost of clear code: a line that saves space but hides a bug costs more later. These rules keep PRISM small without making it cryptic.

1. **No dead code.** Every function is called and every dependency is used. Tools check this on every build.
2. **Write it once.** Repeated logic becomes one shared function. Copy-paste is treated as a bug.
3. **Tables, not code walls.** Hundreds of CSS properties, HTML tags and JS instructions are described once in data tables, and the code is generated from them.
4. **Generic over duplicate.** One beam type and one router serve every stage, instead of a scheduler per stage.
5. **Borrow the boring parts.** Proven libraries handle networking, images and font files, so PRISM's own lines go to what makes it special.
6. **Features are switches.** Optional parts compile only when turned on, so the default build carries nothing it does not use.
7. **Every crate has a line budget.** Going over means simplifying before adding.
8. **Delete when replaced.** When a better version lands, the old one is removed in the same change.

**Tools that enforce it**

| Tool | What it checks |
| --- | --- |
| `clippy` | Wasteful or overly complex code patterns |
| `cargo-machete` | Dependencies that are never used |
| `cargo-bloat` | Which functions and libraries make the binary large |
| `tokei` | Line counts per crate, compared with each budget |
| `cargo-llvm-cov` | Code that no test ever runs, often a sign it is not needed |
| Size check in CI | The build fails if the binary grows past its budget |

### Stage 1: the core

Stage 1 builds PRISM's brain: the scheduler every other part uses, the page store, and a window that shows beams running live. Target: about 5,000 lines in total.

#### Beam Router (`prism-beam`, \~1,500 lines)

- **Beam type:** one small struct holding kind, priority, dependencies, cost estimate, deadline and a function to run.
- **Scheduler:** a work-stealing pool with one thread per core and four priority queues (visible now, visible soon, background, junk). Built on `crossbeam` deques rather than a full framework, to keep it lean.
- **Router:** checks skip, delay, merge, CPU, GPU in that order. Cost estimates start as fixed guesses and are corrected from measured times.
- **Windows:** visible beams on P-cores; background beams set to EcoQoS so Windows puts them on E-cores.
- **Gate:** styling 10,000 test nodes runs faster as beams than in one thread, and jobs under the overhead threshold are merged, not split.

#### Tiny DOM (`prism-dom`, \~1,500 lines)

- Nodes are 32-bit ids. Parent, first child and next sibling live in parallel arrays.
- Separate column arrays per stage: tag and attributes, style, layout box, paint data.
- Interned strings: each tag, class and repeated text stored once.
- One memory arena per page, freed in a single step when the page closes.
- **Gate:** a saved Wikipedia article uses less memory than the same page in a pointer-based tree, measured.

#### Change tracking (inside `prism-dom`, \~600 lines)

- One dirty bit per stage per node, plus a list of dirty nodes so only changed nodes are visited.
- Input fingerprints on cached results, so the router can skip unchanged work.
- **Gate:** changing one word re-runs work only for that node and its affected boxes.

#### Beam Visualizer (`prism-viz`, \~1,400 lines)

- A window showing one lane per core, with each beam drawn as a coloured bar: colour by stage, length by time.
- Counters for skipped, delayed, merged and failed beams, plus frame time.
- Drawn with the same GPU code PRISM uses later, so no extra UI library.
- **Gate:** the 10,000-node test shows every core busy, and skipped beams appear on a second run.

**Stage 1 deliverable:** a Windows `.exe` that runs the test and shows the cores lighting up.

### Stage 2: the pipeline

Stage 2 turns saved HTML and CSS into pixels in a Windows window, with every stage running as beams. Target: about 23,000 lines.

#### HTML reader (`prism-html`, \~600 lines now, own reader later)

- Start: `html5ever` parses, and a thin layer writes straight into the Tiny DOM with no in-between tree.
- Later (Stage 6): PRISM's own SIMD reader replaces it, about 6,000 lines.
- **Gate:** the html5lib tree-construction tests pass through our layer.

#### CSS and style (`prism-css`, \~6,000 lines)

- `cssparser` splits CSS text into tokens; everything after that is PRISM's own.
- Every CSS property is one row in a data table (name, inherited or not, initial value, value type). A build script generates the parsing and storage code from it, so adding a property is one line.
- Selector matching right to left with a Bloom filter of ancestors, the trick Firefox's Stylo uses to reject most rules instantly.
- Style sharing: siblings with the same classes reuse one computed style record.
- Styles computed level by level, every node in a level as beams.
- **Gate:** Web Platform Tests pass for each property we support.

#### Layered layout (`prism-layout`, \~8,000 lines)

- Order of work: block and inline first, then flexbox, positioned boxes, tables, grid.
- Two passes per level: sizes bottom-up, positions top-down, every box in a level as beams. Stacking uses a parallel running total.
- Floats and other order-dependent cases run in order at first; guess-and-fix comes in Stage 6.
- **Gate:** Web Platform Tests for supported layout modes, and test pages match Chrome screenshots.

#### Text and fonts (`prism-text`, \~3,500 lines)

- `skrifa` reads font files, `rustybuzz` shapes text, `unicode-linebreak` and `unicode-bidi` handle line breaks and right-to-left scripts.
- Font fallback uses the font list Windows already has, through DirectWrite.
- One GPU glyph atlas shared by every tab; each glyph drawn once.
- Paragraphs shaped and broken into lines as separate beams.
- **Gate:** a test page mixing English, Korean, Arabic and emoji renders correctly.

#### Paint (`prism-paint`, \~2,000 lines)

- Builds a display list: plain drawing commands per box.
- Splits the screen into tiles and repaints only tiles touched by a change.
- **Gate:** scrolling a static page repaints no tiles.

#### GPU, compositing and scrolling (`prism-gpu`, \~3,000 lines)

- `wgpu` talks to the GPU through DirectX 12; `vello` draws vector shapes and text.
- A compositor thread stitches tiles and handles scrolling and CSS animations, so they stay smooth even when the page is busy.
- Falls back to Windows' software renderer (WARP) when no usable GPU is found.
- **Gate:** a saved Wikipedia article renders correctly and scrolls at 60 fps on the reference laptop.

**Stage 2 deliverable:** a Windows `.exe` that opens saved pages and draws them with PRISM's own engine.

### Stage 3: the real web

Stage 3 connects PRISM to live websites: it downloads pages, shows images and video, takes typing and clicks, and remembers logins. Target: about 10,000 lines, most of the heavy lifting done by proven libraries.

#### Networking (`prism-net`, \~2,000 lines)

- `hyper` for HTTP/1.1 and HTTP/2, `quinn` with `h3` for HTTP/3, `rustls` for secure connections.
- PRISM's own layer: a disk cache, resource memory (start downloading last visit's files right away), junk-beam priorities so real content downloads first.
- Streams HTML into the reader as it arrives instead of waiting for the whole file.
- **Gate:** 50 popular sites load their HTML, CSS and images; repeat visits start downloads before the HTML arrives.

#### Images and media (`prism-media`, \~1,500 lines)

- `zune-jpeg`, `png`, `gif` and `image-webp` for pictures, `dav1d` for AVIF, `resvg` for SVG icons.
- Images decoded at the size they are displayed, on background beams, and only when close to the screen.
- Video and audio through Windows Media Foundation, which uses the laptop's hardware decoder to save battery.
- **Gate:** an image-heavy page uses less image memory than Chrome on the same page; a YouTube-style video file plays smoothly.

#### Input and forms (`prism-input`, \~4,500 lines)

- Mouse, keyboard and touch events mapped to the right element using the layout boxes.
- Text fields with cursor, selection, copy and paste, undo.
- Korean and other language typing through Windows' Text Services Framework.
- Buttons, checkboxes, dropdowns and other form controls drawn by PRISM.
- **Gate:** typing Korean into a search box works, and a login form can be filled and submitted.

#### Storage (`prism-store`, \~1,500 lines)

- Cookies with modern rules (SameSite, per-site partitioning), plus localStorage.
- Saved in SQLite through `rusqlite`; IndexedDB comes later.
- Each site's data kept separate; one action clears a site.
- **Gate:** logging into a site survives closing and reopening PRISM.

**Stage 3 deliverable:** PRISM loads and displays live websites, without JavaScript yet.

### Stage 4: PRISM JS

Stage 4 is the largest stage: PRISM's own JavaScript engine, built in light levels and climbing the speed ladder one rung at a time. Target: about 70,000 lines, the biggest part being JavaScript's built-in library.

#### JS plug and interim engine (`prism-js`, \~800 lines)

- One narrow interface: run script, call function, read and change the Tiny DOM, memory limits, pause and resume.
- QuickJS runs behind it first, so Web APIs and real sites can be built while PRISM JS grows.
- **Gate:** simple interactive pages work through the plug.

#### Engine factory (`prism-jsgen`, \~3,000 lines plus instruction table)

- Each bytecode instruction is described once, in a table with its plain Rust behaviour.
- The factory generates both Glow (the interpreter) and Ray (the copy-and-patch compiler) from that table, Deegen-style, so the two never disagree.
- **Gate:** adding one instruction updates both levels with no hand-written code in either.

#### Glow: parser, bytecode and interpreter (\~10,000 lines)

- Parsing with `oxc_parser`, a very fast open-source Rust JavaScript parser, so our lines go to execution.
- Compact register bytecode; values packed with NaN-boxing; lazy compilation of each function on first call.
- **Gate:** passes a growing share of test262; beats Boa (rung 1), then QuickJS (rung 2).

#### Objects, memory and garbage collection (\~9,000 lines)

- Hidden classes (shapes) and inline caches for fast property access.
- Compact 32-bit pointers inside each heap.
- Generational garbage collector: a quick nursery for young objects, background marking for old ones, cleanup during idle time.
- Built-ins shared read-only across tabs.
- **Gate:** a new tab's JavaScript memory stays under budget; no visible pauses on test pages.

#### Built-in library (\~25,000 lines)

- Array, String, Object, Map, Set, Promise, JSON, Math and the rest, written in Rust.
- Borrowed: `regress` for regular expressions, `temporal_rs` for dates, ICU4X for languages and formatting.
- **Gate:** test262 pass rate above 90% for the built-ins we ship.

#### Ray: copy-and-patch compiler (generated, \~2,000 lines of glue)

- Machine-code templates stamped out and patched; fast enough to compile every function Echo marks as used, across all cores, while the page loads.
- **Gate:** beats V8 with its JIT turned off (rung 3).

#### Echo and Afterglow (\~3,500 lines)

- **Echo** saves which functions ran and the types they saw; the next visit compiles them at once.
- **Afterglow** snapshots the page's JavaScript state after startup and restores it on the next visit; open connections are redone.
- **Gate:** repeat visits to five real sites run JavaScript faster than Chrome (rung 4).

#### Laser: tracing compiler (\~10,000 lines)

- Records the exact path through hot loops and compiles it, specialized to the types seen, with a safe exit when a guess is wrong.
- **Gate:** beats V8 on startup and memory (rung 5), then closes in on V8's peak speed (rung 6).

#### Spectrum: parallel JavaScript (\~4,000 lines)

- Independent pieces run on other cores, with every read and write tracked; a collision rolls back and re-runs in order.
- Turns itself off on code where guesses keep failing.
- **Gate:** the result always matches one-at-a-time running; parallel-friendly test pages run faster.

#### Web APIs for JavaScript (`prism-webapi`, \~12,000 lines)

- The DOM API, events, timers, fetch, then canvas and workers, built in the order real sites use them.
- Generated from the official WebIDL interface files where possible, instead of hand-writing each binding.
- **Gate:** the top 50 sites' scripts run without missing-feature errors.

**Stage 4 deliverable:** interactive websites running on PRISM JS.

### Stage 5: safety and shell

Stage 5 makes PRISM safe to use on the open web and puts it inside Blue Jay. Target: about 6,000 lines. Some safety work starts earlier: Rust's rules and fuzz testing run from Stage 1.

#### Security (`prism-sandbox`, \~2,500 lines)

- Split into three processes: browser (trusted), one content process per site (sandboxed), GPU.
- Content processes run in a Windows AppContainer with no file, network or registry access of their own; they ask the browser process through a small message channel.
- Site isolation, same-origin policy, CORS, Content Security Policy, HTTPS by default and certificate warnings.
- Safe downloads with Windows SmartScreen, and permission prompts owned by the browser process.
- Fuzz testing with `cargo-fuzz` on every reader and the JS plug, running continuously.
- **Gate:** a test page cannot read another site's data or touch the file system; fuzzers run for a set period with no crashes.

#### Accessibility (`prism-a11y`, \~1,500 lines)

- An accessibility tree built from the Tiny DOM: roles, names, states.
- Passed to Windows screen readers through `AccessKit`.
- Keyboard navigation and high-contrast mode.
- **Gate:** Windows Narrator reads a test page and its form controls correctly.

#### Blue Jay integration (\~2,000 lines)

- Blue Jay's tabs, history, bookmarks, downloads and settings drive PRISM through one embedding interface.
- Auto-updates for security fixes.
- **Gate:** Blue Jay browses the top 50 sites on PRISM with no other engine underneath.

**Stage 5 deliverable:** Blue Jay running on its own engine.

### Stage 6: signature features

Stage 6 adds PRISM's special speed and memory tricks one at a time, and each stays only if it beats the version without it on the benchmark pages. Several simpler ones (right-size images, lazy loading, download priorities, quarantine of third-party scripts) are already built into Stages 3 and 4.

They are added in order of expected real-world impact:

| Feature | How it is built | Kept only if |
| --- | --- | --- |
| Junk beams last | Blocklist plus visibility check; junk beams routed to the lowest queue on E-cores | Ad-heavy pages show content sooner |
| Focus Rendering and pre-read cache | Save parsed Tiny DOM and last layout per site; show it at once, then fix only differences | Repeat visits draw faster than Chrome |
| Prediction | Fling landing point from scroll physics; swipe-ahead; hover starts loading after a short pause | Clicks and scroll stops feel instant without wasted downloads |
| Guess-and-fix layout + AI size guesser | Guess box sizes from last visit or a tiny model; lay out in parallel; fix wrong guesses | Complex pages lay out faster, with identical results |
| Automatic firewalls | Detect boxes whose size cannot change their neighbours | More layout runs in parallel safely |
| Stamp layout | Lay out one repeated card, reuse its shape | Feed and search pages lay out faster |
| Hot and cold zones | Count changes per region; freeze cold regions as textures | Live pages update with less work |
| Frozen tabs and conveyor belt | Snapshot idle tabs; recycle boxes and GPU memory of items scrolled away | Memory stays flat with many tabs and long feeds |
| Duplicate killer and cross-tab sharing | Fingerprint files and stylesheets; share them across tabs | Ten tabs of one site use far less than ten times the memory |
| Compressed cold memory | Compress untouched data in place | Memory drops with no visible slowdown |
| Own HTML and CSS readers | SIMD scanning, zero copying, parallel chunks | Faster than html5ever and cssparser, same test results |
| Layered layout on the GPU | Run layout levels as GPU compute for very large pages | Huge pages lay out faster than on CPU |
| Frame generation, dynamic resolution, diet mode | In-between frames and lower resolution only during fast motion; simpler effects on weak hardware | Scrolling stays at 60 fps on the reference laptop with no visible artifacts |
| Beam dimmer | Fewer workers on battery or when hot | Battery life improves with no visible slowdown |

**Overall budget:** about 45,000 lines for Stages 1 to 3 and 5, about 70,000 for PRISM JS, plus whatever Stage 6 keeps. For scale, Chromium has tens of millions of lines.

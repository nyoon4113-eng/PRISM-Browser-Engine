# Appendix A: Engine core design

> These are earlier working notes. Where they differ from the main chapters, the main chapters and the PRISM JS design chapter are newer.

PRISM's core is one small Rust engine built around a single idea: skip work first, then split what is left into beams. Everything below serves that rule and a hard size budget.

### Goals and size budget

The budget is a set of targets the core must meet on the reference machine, an 8 GB HP laptop running Windows. A feature that breaks the budget does not ship until it fits.

| Target | Budget |
| --- | --- |
| Engine binary, without JS engine | under 10 MB |
| Engine binary, with interim JS engine | under 15 MB |
| Memory for one simple open page | under 30 MB |
| Memory for a frozen background tab | under 2 MB |
| Local page, launch to first pixels | under 200 ms |
| Scrolling | 60 fps on the reference laptop |

**Six design rules from the PRISM philosophy**

1. **Skip first, split second.** The cheapest beam is the one never run. Cache, delay and drop before parallelizing.
2. **Every stage is beams.** Parse, style, layout, paint and composite are all built from small tasks the router can schedule.
3. **Measure or delete.** A feature stays only if a benchmark shows it helps.
4. **Share, never copy.** Data is written once and read by many beams. Copies need a reason.
5. **Small interfaces, swappable parts.** Each part talks through a narrow interface so it can be replaced.
6. **Correct, then fast.** Servo's first parallel layout put speed before correctness and broke on floats. PRISM does the opposite.

### Process model

PRISM splits trust across three kinds of process: the browser process holds every permission, each site's content process holds none, and the GPU process only draws.

![process model · 3 kinds of process](images/fig-12.png)

Content processes ask the browser process for network, files and prompts through a small message interface, and send display lists to the GPU process. A lighter option for early prototypes runs everything in one process, split into three before any public build.

### Beam core

A beam is a small, self-contained unit of work with a priority, a list of what it waits on, and a cost estimate. The Beam Router decides where every beam goes; it is the heart of PRISM.

**What a beam carries**

| Field | Meaning |
| --- | --- |
| Kind | Which stage it belongs to: parse, style, layout, paint, decode, script |
| Priority | Visible-now, visible-soon, background, junk |
| Waits on | Beams that must finish first |
| Cost estimate | Predicted time, learned from past runs of this kind |
| Deadline | The frame it must be ready for, if any |
| Input / output | Read-only views of shared data in, one result out |

**The five routing decisions**, checked in this order:

1. **Skip.** The result is already cached and its inputs have not changed.
2. **Delay.** The work is off-screen or junk; park it in the background queue.
3. **Merge.** The beam is too small to be worth scheduling alone; join it to a neighbour.
4. **CPU.** Logic-heavy work goes to a worker thread.
5. **GPU.** Large batches of uniform work go to the GPU queue.

**Scheduler**

- One work-stealing thread pool, sized to the core count. Idle cores take work from busy ones.
- Four priority queues matching the priority field. Visible-now always runs first.
- On Windows hybrid chips, visible work runs on P-cores; background and junk beams run on E-cores using EcoQoS.
- A beam dimmer lowers the worker count on battery or when the chip is hot.

**Split and merge rule**

- Split a beam only if its cost estimate is several times the scheduling overhead. The exact factor is set by benchmark.
- Cost estimates start as fixed guesses and are corrected from measured run times, so routing tunes itself to each machine.
- Deadline beams: if a beam misses its frame, its rough result is shown and it finishes next frame.

### Tiny DOM and memory model

The page lives in packed arrays indexed by number, not as millions of separate objects linked by pointers. This data-oriented layout, borrowed from game engines, is the biggest single lever on both speed and RAM.

**Tiny DOM**

- Each element is a 32-bit **node id**. Parent, first child and next sibling are stored as ids in parallel arrays.
- Each stage keeps its own column: tag and attributes, computed style, layout box, paint data. A layout beam reads only the layout columns, so the CPU cache holds only what it needs.
- Nodes in the same tree level are stored together, which makes layer-by-layer layout a straight walk through memory.

**Memory rules**

| Technique | What it saves |
| --- | --- |
| String interning | Tag names, class names and repeated text stored once, referenced by a small number |
| Shared computed styles | Elements with identical styles point to one style record |
| Arenas per page | One allocation block per page; closing the page frees it in a single step |
| Copy-on-write sharing | Stylesheets, fonts and images shared across tabs; copied only if changed |
| Duplicate killer | Identical files fingerprinted and kept once |
| Right-size images | Decoded at displayed size, not full resolution |
| Compressed cold memory | Untouched data compressed in place, expanded on demand |
| Frozen tabs | Idle tabs reduced to a snapshot plus minimal state |

**Threading rule.** Beams read shared data freely and write only to their own output slot. Rust's ownership rules check this at compile time, so there are no data races and almost no locks.

### Pipeline

A page passes through five stages, and each stage hands its work to the Beam Router as many small beams instead of running as one long job.

![rendering pipeline · 5 stages, 1 router](images/fig-07.png)

Layered layout is PRISM's most original stage and its hardest. On repeat visits, page memory and Focus Rendering can skip whole stages and show the saved result while only the changed parts run again.

### Change tracking

When something on a page changes, PRISM redoes only the work that change touches. This is what keeps updates fast after the first render.

- **Dirty flags per stage.** Each node has one bit per stage: style dirty, layout dirty, paint dirty. A change sets only the bits it affects; a colour change never marks layout.
- **Dirty list, not tree walk.** Changed nodes go on a list, so the engine visits only them, not every ancestor. This follows the idea behind the University of Utah's Spineless Traversal research.
- **Firewalls stop the spread.** A box that cannot affect its neighbours (fixed size, contained) stops a layout change from spreading past it.
- **Hot and cold zones.** The engine counts how often each region changes. Cold regions are frozen as finished GPU textures. Hot regions get their own small beams.
- **Damage rectangles.** Only screen tiles that overlap a change are repainted and recombined.
- **Result cache with input keys.** Each cached beam result stores a fingerprint of its inputs. Same inputs means the router skips it.

### JS plug and PRISM JS

JavaScript connects through one narrow interface, the JS plug, so the engine behind it can change without touching the core. PRISM starts with QuickJS behind the plug and replaces it with its own engine, PRISM JS, once that engine is faster.

**The JS plug** exposes five things:

1. Run a script and return its result.
2. Call a function the page registered (event handlers, timers).
3. Read and change the Tiny DOM through node ids.
4. Report memory use and accept a memory limit.
5. Pause, freeze and resume (for frozen tabs and deep sleep).

**Interim engine**

| Engine | Why or why not |
| --- | --- |
| QuickJS | Chosen for now: small, starts fast, about 6x faster than Boa on the V8 benchmark suite |
| Boa | Pure Rust and spec-accurate, but last of 8 engines on that benchmark |
| V8 | Fastest, but very large and ties PRISM to Chromium code |

**PRISM JS roadmap**, using ideas learned from V8:

1. **Interpreter.** A register-based bytecode machine with NaN-boxed values.
2. **Hidden classes and inline caches.** Objects of the same shape share a layout; repeated property lookups take a shortcut.
3. **Garbage collector.** Generational, with work split into small slices so pages do not stutter.
4. **Baseline JIT.** Hot functions compiled to machine code with Cranelift.

**PRISM twists on JS**

- Script quarantine: third-party scripts run in a separate JS context on a low-priority E-core.
- Script loading and parsing run as background beams, off the page's main thread.
- No JIT by default at first. Fewer attack paths, and a selling point for safety.

### Security model

PRISM assumes every page is hostile and stacks several independent defences, so one failure does not expose the computer.

| Layer | Defence |
| --- | --- |
| Language | Rust removes most memory-safety bugs; `unsafe` code is kept to a few small, reviewed modules |
| Sandbox | Content processes run in a Windows AppContainer with almost no permissions: no file, registry or network access of their own |
| Site isolation | Pages from different sites never share a content process, which guards against Spectre-style attacks |
| Web rules | Same-origin policy, HTTPS by default, certificate checks with rustls |
| JavaScript | No JIT by default; memory limits per JS context; third-party scripts quarantined |
| Testing | Fuzz testing with cargo-fuzz on the parsers, style engine and JS plug, run continuously |

The browser process is the only trusted part. It owns the network, files, downloads and permission prompts, and content processes must ask it for each of these through a small message interface.

Early PRISM builds are for testing, not for banking or passwords, until the security layers have been tested for a long time.

### Crate layout and interfaces

The code is split into small Rust crates, each with one job and one public interface. A crate can be rewritten or swapped without touching the others.

| Crate | Job | Built on |
| --- | --- | --- |
| `prism-beam` | Beam type, router, scheduler, cost model | Own code; rayon-style work stealing |
| `prism-dom` | Tiny DOM, node ids, string interning, arenas | Own code |
| `prism-html` | HTML parsing into the Tiny DOM | html5ever at first, own parser later |
| `prism-css` | CSS parsing, selector matching, computed styles | cssparser for tokens, own matching |
| `prism-layout` | Layered beam layout, guess-and-fix, firewalls | Own code; Taffy as a reference |
| `prism-paint` | Display list, tiles, damage rectangles | Own code |
| `prism-gpu` | GPU drawing and compositing | wgpu, Vello |
| `prism-js` | The JS plug and its engines | QuickJS first, PRISM JS later |
| `prism-net` | Fetching, cache, resource memory | Rust HTTP libraries, rustls |
| `prism-shell` | Window, tabs, browser process | winit on Windows |

**Interface rules**

- Crates pass node ids and read-only views, never raw pointers.
- Every stage takes a list of dirty nodes in and returns results plus new dirty flags.
- Nothing above `prism-beam` creates threads; all parallel work goes through the router.
- Every crate ships its own benchmark, so each part can be measured alone.

### Benchmarks and build order

Every part is built small, measured alone, then joined to the rest only if it passes its gate. Comparisons run against Blitz and Servo on the same pages and the same laptop.

**What is measured**

| Measure | How |
| --- | --- |
| Time to first pixels | Launch to first frame on a fixed set of saved pages |
| Frame time while scrolling | 99th-percentile frame time over a scripted scroll |
| Memory | Peak and steady memory per page, and per frozen tab |
| Binary size | Release build, stripped |
| Router overhead | Time spent scheduling compared with time spent working |
| Correctness | Web Platform Tests pass rate for the features built |

**Build order**

1. **Beam Router.** Gate: on 10,000 nodes, parallel style beats serial, and tiny jobs are merged instead of split.
2. **Tiny DOM and HTML parsing.** Gate: a saved Wikipedia article loads into the Tiny DOM with less memory than a pointer-based tree.
3. **CSS and computed styles.** Gate: correct styles on the test pages, with shared style records.
4. **Layered layout, CPU.** Gate: blocks and text laid out correctly; faster than box-by-box on large pages.
5. **Paint and GPU compositing.** Gate: the Wikipedia article renders in a Windows window within budget.
6. **Change tracking.** Gate: a small change repaints only its tiles.
7. **JS plug with QuickJS.** Gate: simple interactive pages work.
8. **Signature features**, one at a time: stamp layout, hot and cold zones, Focus Rendering, guess-and-fix, GPU layout. Each stays only if it beats the version without it.

**Open decisions**

- Three processes from day one, or one process during early prototypes and split later.
- Whether PRISM becomes the engine inside Blue Jay.
- The first real website PRISM should render.

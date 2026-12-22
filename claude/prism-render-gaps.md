# PRISM render gaps: ten real pages against Chrome

Step 1 of "PRISM page rendering: finish real pages", measured on 2026-12-15
from main after PR #9. This is the benchmark every later module is held to:
no page's score may go down, and the pages a module targets should go up.

## How it is measured

- **Pages.** Ten real pages, saved with their stylesheets inlined and their
  scripts removed (`bench/pages`, sources in `bench/pages/README.md`). No
  network: images and web fonts are missing in both browsers.
- **Pictures.** `prism-viewer --headless` and headless Chrome 158 draw each
  page at 1280x800 on the same GitHub Linux machine (PRISM on Mesa's
  software Vulkan, Chrome with its software renderer).
- **Content match** (the page's score): of the 8x8 squares that clearly show
  something in either browser, the share that look the same in both. Blank
  areas don't count, so an empty page scores 0; text a pixel or two off
  still counts; a block in the wrong place doesn't. Pixel and square match
  over the whole picture are shown beside it but flatter PRISM, because most
  of a page is background.
- **Speed.** Time to the first full frame from the page's bytes, the middle
  of 5 runs after a warm-up. PRISM: parse, style, layout, paint and GPU
  raster. Chrome: from `responseEnd` to two animation frames after load,
  with its 60 Hz frame clock turned off so it is not waiting for a tick.
- **The 1-10 score:** 10 x (0.6 x average content match + 0.4 x speed
  share), where the speed share is Chrome's time over PRISM's (geometric
  mean over the pages), capped at 1.
- **Run it:** `cargo build --release -p prism-viewer` then
  `node bench/render/bench.mjs`. The `render` job in CI does this on every
  pull request and fails if a page's match drops by more than half a point
  or the speed share falls below three quarters of
  `bench/render/baseline.json`.

## Scores

**Update, 2026-12-22 (all drawing work together in main):** average content
match 93.7%, speed share 2.82x, score 9.6 / 10. bbc-news 92.1, books-shop
97.8, github 99.2, hacker-news 99.5, lobsters 100, mdn 68.1, python-org 99.2,
rust-blog 100, rust-book 96.6, wikipedia 83.7. MDN is held back by its
declarative shadow roots, which PRISM does not read yet. The table below is
where the work started.

| Page | Content match | Pixel match | PRISM ms | Chrome ms | Chrome / PRISM |
|---|--:|--:|--:|--:|--:|
| bbc-news | 14.2% | 94.9% | 49.3 | 85.2 | 1.73x |
| books-shop | 51.5% | 95.1% | 30.8 | 63.9 | 2.08x |
| github | 0.0% | 86.8% | 87.4 | 142.7 | 1.63x |
| hacker-news | 10.5% | 88.5% | 33.5 | 40.8 | 1.22x |
| lobsters | 5.0% | 90.0% | 27.2 | 42.0 | 1.55x |
| mdn | 0.7% | 92.0% | 29.3 | 71.1 | 2.42x |
| python-org | 31.7% | 43.6% | 43.9 | 59.6 | 1.36x |
| rust-blog | 26.8% | 31.2% | 38.9 | 61.2 | 1.57x |
| rust-book | 3.2% | 96.9% | 19.2 | 38.6 | 2.01x |
| wikipedia | 7.0% | 84.6% | 64.9 | 108.4 | 1.67x |

**Average content match 15.1%. Speed share 1.69x. Score 4.9 / 10.**

All ten pages now draw. Two of them (GitHub, MDN) crashed PRISM before this
step: a word broken by `overflow-wrap: anywhere` at the end of a line split
the line one item too late. That is fixed, with a test, and a long word now
breaks over as many lines as it needs.

### Read the speed with care

PRISM reaches its first frame 1.2x to 2.4x sooner than Chrome on every page,
but it is also drawing much less: no rounded corners, shadows, gradients,
generated content or form controls, and many rules dropped (below). Some of
the lead will shrink as those arrive. On a shared CI machine one page's time
moves by up to half from run to run. Earlier runs, before Chrome's frame
clock was turned off, gave a speed share of 1.9x to 2.2x; the 1.69x here is
the fairer number.

Where the time goes (ms, same run):

| Page | parse | style | layout | paint | raster | Chrome style | Chrome layout | Chrome all tasks |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| bbc-news | 1.5 | 4.7 | 7.2 | 0.3 | 35.7 | 7.5 | 24.9 | 81.6 |
| github | 3.6 | 45.8 | 3.7 | 0.2 | 33.6 | 46.3 | 7.7 | 151.6 |
| wikipedia | 3.9 | 14.3 | 14.3 | 0.9 | 31.3 | 23.1 | 23.6 | 102.8 |
| rust-book | 0.2 | 1.9 | 0.3 | 0.0 | 16.7 | 3.3 | 1.2 | 15.7 |

- **Raster is PRISM's biggest stage on nine of the ten pages**, from half
  to nine-tenths of its time, and about 17 ms even for the near-empty Rust
  book. This is vello on software Vulkan, and much of it looks like a fixed
  cost per frame. It is the first speed target.
- **Style** is PRISM's second cost and the only stage level with Chrome's:
  on GitHub (2.8 MB, 2,900 elements) both take about 46 ms, more than
  PRISM's raster.
- Parse, layout and display-list building are already well under Chrome's.

## Gaps, grouped by the module that fixes them

Counts are how often each thing appears in the ten saved pages (bbc, books,
github, hn, lobsters, mdn, python, rust-blog, rust-book, wikipedia).

### CSS: values and selectors (prism-css)

The biggest gap. Most modern pages hold their colours, widths and fonts in
custom properties, so one missing feature changes the whole page.

- **Custom properties and `var()`**: 22,609 on GitHub, 1,436 MDN, 538
  Wikipedia, 213 Lobsters, 138 Rust book. Without them the Rust book is
  left-aligned instead of centred (`max-width: var(--content-max-width)`),
  its heading is blue, and Wikipedia's and MDN's colours and widths are
  wrong.
- **`::before` / `::after`**: 743 on the books shop, 1,160 GitHub, 1,181
  python.org, 159 Wikipedia. Icons, separators and clearfixes are missing.
- **`:is()`, `:where()`, `:has()`**: 1,224 / 106 on GitHub, 281 MDN. Rules
  using them are dropped.
- **`@supports`**: 119 MDN, 70 Wikipedia, 37 GitHub. Everything inside is
  dropped, which is often the modern layout.
- **Menus Chrome hides are shown**: the BBC navigation drawer covers the
  left of the page. Likely one of the dropped rules above; not yet traced.
- **GitHub draws almost nothing** (only "Sign in"). Not yet traced; it has
  the most of every item above.

### CSS visuals (prism-paint, prism-gpu): step 2

- `border-radius` (1,104 GitHub, 148 books, 103 python, 67 rust-blog),
  `box-shadow` (361 GitHub, 98 python, 60 books), linear and radial
  gradients (266 python, 158 GitHub, 48 books), `opacity`, `transition`
  (draw the start state; 246 GitHub, 54 python).
- Python.org's dark header bands and the Rust blog's dark "Posts" band are
  backgrounds PRISM doesn't draw; together they cost those two pages most of
  their score.

### HTML reader (prism-dom): step 4

- **Named character references**: `&equiv;` shows literally on python.org's
  menu button. Others in the pages: `&copy;`, `&hellip;`, `&larr;`, `&rarr;`,
  `&rsquo;`, `&trade;`.
- **Presentational attributes and quirks mode**: Hacker News has no doctype
  and is laid out with `<table width bgcolor>` and `<center>`. PRISM centres
  every story (Chrome's quirks mode resets `text-align` in tables) and draws
  no orange bar.

### Images and SVG (prism-image): step 3

- `<img>`: 42 BBC, 25 Lobsters, 20 books, 13 Wikipedia. Missing in both
  browsers today because the pages were saved without network; they need
  saving with their images to measure this module.
- **Inline `<svg>`**: 184 GitHub, 36 Wikipedia, 35 BBC, 16 Rust book. Chrome
  draws them (the BBC logo, GitHub's icons); PRISM draws nothing.

### Forms and input: step 7

- Inputs and buttons are empty boxes with no text, placeholder or native
  look: the Wikipedia and python.org search boxes, GitHub's buttons, the
  books shop's "Add to basket" (drawn as a solid bar with no label).

### Text and fonts (prism-text)

- PRISM's default sans-serif is Noto Sans; Chrome on the same machine picks
  a narrower face, so lines break in different places. Web fonts
  (`@font-face`: 45 rust-blog, 35 BBC, 13 MDN) are missing in both.

### Layout (prism-layout)

- Lobsters stacks its story lines (flex items wrapping onto their own
  lines) and the BBC grid places stories in different columns. Re-check
  after `var()`, since both use it for sizes.

## Suggested order

1. CSS values and selectors (`var()`, `::before`/`::after`, `:is`/`:where`,
   `@supports`) inside the CSS-visuals module, since step 1 shows they
   matter most; then rounded corners, shadows, gradients, opacity.
2. A speed pass on raster, on its own branch.
3. Then images, HTML conformance, networking, JS binding and forms, in the
   order of the plan.

## Not found

The plan names `claude/prism-concepts.md`, `claude/prism-stage2-merged-dec14.md`
and `claude/prism-test-results-dec10.md`. None of them is in the repository
(on any branch) or in the project's files, so this step worked from the
README roadmap and the code.

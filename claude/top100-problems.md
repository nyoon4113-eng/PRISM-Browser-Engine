# What the top-100 check found wrong in PRISM

Every problem the top-100 rebuild (branch `top100-fixes`, PR #47) found and fixed, so that other
pages do not hit the same ones, and the problems still open. Each entry says what PRISM did wrong,
which pages showed it, where the fix is, and what to watch for. The step numbers (10c, 10d, ...)
point to the longer rows in `prism-correctness-log.md`. Add an entry here with every new fix.

The check: Chrome (headless, 1280 by 800, JavaScript off, on CI's Ubuntu fonts) and PRISM lay out
the same saved page; an element agrees when its top and height are within 2px, and a page matches
when 90% of its elements agree.

## Are the fixes general?

Each fix is a CSS feature or a rule of how Chrome lays out, written from the CSS specs and checked on Chrome itself (small probe pages run in Chrome on CI), not tuned to a page. None looks at a site's name, class or URL. The Chrome layout checker, which compares PRISM with Chrome on 10,000 random generated pages that have nothing to do with the 100 sites, is the guard: it was 8,024 on main, and it has only gone up on this branch (8,340 since step 10bp). A fix that raises the top-100 count but lowers the checker is called out here and in the log.

Four entries are closer to copying Chrome than to following a spec, and are marked so: 10ca (which lines `text-wrap: balance` and `pretty` even out; CSS leaves that to the browser, so the rules come from Chrome's lines for 400 random paragraphs), 10bc (a scrolling grid item gives nothing to a min-content size) 10bd (`cursive` and `fantasy` in the serif font, a choice of Chrome on Ubuntu) and 10co (where plain English text may break around punctuation).

## CSS that PRISM did not read

When PRISM cannot read a value it drops the whole declaration, and an earlier rule's value wins.
This was the biggest single cause. **Watch for:** any function, keyword or property name a page
uses that `properties.txt` or `values.rs` does not know. A dropped `padding`, `width` or `display`
moves everything after it.

| Problem | Pages | Fix |
|---|---|---|
| `:has()` selectors were thrown away (10g) | Vimeo, Gravatar, MTS | `prism-css/src/selector.rs` |
| 3D transform functions (`translate3d`, `rotateX`, `matrix3d`...) dropped the whole `transform` (10h) | Blogspot | read flat, `prism-css/src/anim.rs` |
| `translate`, `rotate`, `scale` properties were unknown (10j) | Google, googlesyndication | `properties.txt`, `anim.rs`, `prism-paint/src/list.rs` |
| `dvh`, `svh`, `lvh` and their forms were unknown (10l) | Snapchat | `prism-css/src/values.rs` |
| `-webkit-flex`, `-webkit-inline-flex` and the `-webkit-` flex names (10p) | Opera | `properties.txt`, `values.rs` |
| `font` shorthand with a variant or stretch (`normal normal 400 1rem/1.5`) (10t) | Europa | `prism-css/src/shorthand.rs` |
| `min()`, `max()`, `clamp()` in lengths (10v), inside each other (10aj), inside `calc()` with mixed units (10as) | 63 of 100 pages; Netflix, Snapchat, Baidu, Triplink, Amazon Video | `values.rs` (`Math`, `compute_sum`), `prism-layout/src/style.rs` |
| `-webkit-box` and `-webkit-line-clamp` (10y, 10ad) | 52 pages; Telekom, bit.ly | `properties.txt`, `prism-layout/src/inline.rs` |
| `column-count`, `column-width`, `columns` (10z), and lines in columns (10au) | Europa, MTS, Wikipedia | `prism-layout/src/block.rs`, `inline.rs` |
| `revert` (10ab) | Weather.com | `prism-css/src/cascade.rs` |
| `content-visibility: auto` and `contain-intrinsic-size` (10af) | Gandi (36 pages use it) | `prism-layout/src/layout.rs`, `lib.rs` |
| `env()` (10ag) | Twitter, X, Intuit (27 pages) | `prism-css/src/vars.rs` |
| `@property` initial values, so Tailwind 4 borders had no style (10ah) | Twitter, X, Cloudflare, Shopify, workers.dev | `sheet.rs`, `cascade.rs` |
| Nested rules (CSS Nesting, `&`) (10ai) | Fastly, Dropbox, Sentry, bit.ly, Forter | `prism-css/src/sheet.rs`, `lexer.rs` |
| `color-mix()`, which dropped whole `border` declarations (10al) | bit.ly, every Tailwind 4 page | `prism-css/src/color.rs` |
| `margin-inline`, `padding-inline`, `inset-inline` and the rest (10am) | Azure, OpenAI, Office 365, F5, Nginx, Windows, BBC (67 pages) | `properties.txt` |
| `list-style` shorthand (10an) | 88 pages | `shorthand.rs` |
| Container queries `@container` (10s) and container units `cqw`, `cqi`... (10ar) | YouTube (35 pages use `@container`), Ubuntu, Centinel | `cascade.rs`, `media.rs`, `styler.rs`, `prism-layout/src/lib.rs` |
| `calc()` angles in transforms, a negative times `clamp()` (10at) | Triplink | `anim.rs`, `values.rs` |
| A bracketed count such as `(5 - 1) * 24px` in a `calc()` that also holds `max()` (10ay) | Amazon Video, Amazon | `values.rs` (`inner_terms`) |
| Grid lines could not be a `calc()` (`grid-row-start: calc(11 + var(--rows))`) (10ba) | SharePoint | `prism-css/src/grid.rs` (`line`), `values.rs` (`calc_integer`) |
| `all: unset` (10aw) | Roku (16 pages use `all:`) | `prism-css/src/sheet.rs` |
| `text-box`, `text-box-trim` and `text-box-edge` were unknown (10bo) | Fastly, GitHub, Sentry (13 pages) | `properties.txt`, `shorthand.rs`, `prism-layout/src/inline.rs` (`trims`, `text_edges`) |
| `round()`, `mod()`, `rem()` and the `lh` unit (10bt) | CNN, Apple (10 pages use `round()`, 25 `lh`) | `prism-css/src/values.rs` (`strategy`, `Math::fold`), `style.rs` (`line_height_px`) |
| `:nth-child(1 of .link)`: a list after `of` (10bv) | CNN (5 pages use it) | `prism-css/src/selector.rs` (`Pseudo::NthOf`) |
| `ch` and `ex` were half an em whatever the font, and `lh` guessed at a normal line (10bw) | GitHub, Shopify, Centinel (37 pages use `ch`) | `prism-css/src/values.rs` (`Fonts`), `prism-layout/src/text.rs` (`ShaperFonts`) |
| `border-block` and `border-inline` were unread (10bx) | stripe, github | `prism-css/src/shorthand.rs` (`Split::Sides`), `prism-css/properties.txt` |
| `contain` was unread, and a flex item with no baseline did not line up by its bottom edge (10by) | github (24 of the pages use it) | `prism-layout/src/{style,tree,layout,flex}.rs`, `prism-paint/src/list.rs` |
| `text-wrap` was unread, so it could not undo a parent's `white-space: nowrap` (10bz) | shopify, mozilla (48 of the pages use it) | `prism-css/src/shorthand.rs` (`white_space`), `prism-css/properties.txt` |
| `clip-path` was unread, so `@supports (clip-path: ...)` was false (10cb, 10ch) | mozilla (72 of the pages use it) | `prism-css/src/shapes.rs`, `prism-paint/src/list.rs` (`clip_path`). Only `inset()`, `rect()` and `xywh()` clip so far, with square corners |
| `calc()` in the `rotate` and `scale` properties (10ce) | shopify | `prism-css/src/anim.rs` |
| `perspective()` had no effect (10cf) | shopify | `prism-css/src/anim.rs` (`transform`). Boxes turned about x or y are still drawn flat |

## Cascade

| Problem | Pages | Fix |
|---|---|---|
| Size attributes (`width=`, `height=`) beat rules inside `@layer`, so Tailwind 4 utilities lost (10q) | F5, Windows, publicnode | `prism-css/src/cascade.rs` |
| `var(--a, fallback)` was dropped when `--a` was itself broken; `light-dark()` was not read (10cl) | MDN's picture | `prism-css/src/vars.rs`, `color.rs` |
| Tables in pages without a doctype took the page's font size (10cm) | Hacker News' picture | `prism-css/src/hints.rs` |

**Watch for:** any framework that puts its rules in `@layer` (Tailwind 4 does).

## Layout

| Problem | Pages | Fix |
|---|---|---|
| Percentage heights inside anonymous blocks resolved to 0 (10d) | Apple | `prism-layout/src/block.rs`, `layout.rs` |
| `word-break` and `overflow-wrap` broke `nowrap` and `pre` text (10k) | ipify, Office | `prism-layout/src/style.rs` |
| A closed `<details>`' contents got no boxes; Chrome lays them out with no height (10m) | BBC, Cloudflare, Creative Commons, Gravatar | `prism-layout/src/tree.rs` |
| An inline's empty first piece made its rectangle start a line too high (10o) | Samsung, Microsoft, pki.goog | `inline.rs` |
| `aspect-ratio` was ignored when a percentage height could not resolve (10r) | Dropbox, Discord, Windows | `layout.rs` |
| Margins of blocks inside inline boxes did not collapse (10u) | doubleclick, google-analytics, Samsung, amazonaws | `inline.rs` |
| `0%` became plain 0 and stopped acting as a percentage (10aa) | bit.ly (`flex: 1` in a column) | `prism-layout/src/style.rs` |
| A replaced flex item's base size took its `max-width` (10ac) | two WPT flexbox files | `prism-layout/src/flex.rs` |
| Text fields did not stretch in grid areas (10ae) | Gandi | `prism-layout/src/grid.rs` |
| `position: sticky` was placed where the flow put it, not against the window at the top (10ak) | Baidu, Tumblr | `prism-layout/src/place.rs` |
| A line holding a float that left no room kept text beside it at zero width (10ap) | NIST | `inline.rs` |
| Anonymous boxes copied their parent's `aspect-ratio` (10aq) | Android | `prism-layout/src/style.rs` (`BoxStyle::anonymous`) |
| Percentage padding was read as its pixels alone when an `aspect-ratio` box worked out its height (10at) | Triplink | `layout.rs` (`used_height`) |
| The body's `overflow` clipped the body and stopped its margins collapsing; browsers give it to the window (10ax) | Wikipedia | `prism-layout/src/tree.rs` |
| A `<wbr>` was an empty box, not a place to break a line (10az) | T-Online, Ubuntu, hCaptcha | `tree.rs` |
| An absolute block after text or a button was placed in the line, not below it (10bb) | NIST | `inline.rs` (static position), `prism-css/src/style.rs` (`was_inline`) |
| A grid item with `overflow: hidden` gave its whole content's min-content width to the grid's min-content size; Chrome gives it none (10bc, Chrome's behavior) | T-Online's slider | `prism-layout/src/grid.rs` (`size_tracks`) |
| `grid-template-columns: subgrid` was not read; items of a subgrid stacked in one column (10bf) | workers.dev (23 pages use `subgrid`) | `prism-css/src/grid.rs`, `prism-layout/src/grid.rs` (`subgrid`) |
| `-webkit-line-clamp` counted only the box's own lines, not those of blocks inside it (10bg) | Unity (`<div class="line-clamp-4"><div><p>`) | `prism-layout/src/block.rs` (`cut_lines`) |
| A long last word, moved to a line of its own, was not broken by `overflow-wrap`; nor was a word ending in a kept newline (10bh) | T-Online, NIST, Guardian | `prism-layout/src/inline.rs` (`finish`) |
| `overflow-wrap: anywhere` and `word-break: break-word` did not make the min-content width one letter wide (10bh) | Telekom, Shopify | `inline.rs` (`intrinsic`), `style.rs` (`break_min`) |
| `content-visibility: auto` boxes were shown only within half a window of the window; Chrome looks one and a half windows past it (10bj) | Telekom (20 pages use it) | `prism-layout/src/lib.rs` (`near_window`) |
| A word that did not fit beside a float at the start of its line stayed there; Chrome starts the line below the float (10bk; replaces 10ap) | Discord, Apache, b-cdn, Windows, flickr, Zoom, Office, Ubuntu, Guardian: the icon of every broken picture is such a float | `inline.rs` (`finish`) |
| `clear` on a float was ignored (10bk) | Wikipedia | `prism-layout/src/block.rs` (`Floats::place`) |
| Text 1/64px wider than its line did not fit; Chrome allows its smallest unit (10bk) | nginx.org | `inline.rs` (`FIT`) |
| `grid-template-rows: subgrid` was read but laid out as rows of its own; a subgrid's own gap was ignored (10bl) | Telekom, hCaptcha, Stripe, Shopify, publicnode (16 pages use it) | `prism-layout/src/grid.rs` (`subgrid_asks`, `taken`) |
| `repeat(auto-fit, minmax(0, 1fr))` made one column; and the gaps of collapsed tracks still took room (10bl) | Telekom, YouTube | `prism-layout/src/grid.rs` (`auto_repeat`, `size_tracks`) |
| Flexible grid tracks took their items' widths into the grid's min-content size; they take nothing (10bp) | amazonaws; 277 of the 10,000 random pages | `prism-layout/src/grid.rs` (`size_tracks`) |
| A size container (`container-type`) was as wide as its content; its content must count for nothing (10bp) | amazonaws, Sentry | `prism-layout/src/layout.rs` (`size_container`) |
| Text with `line-height: 0` was taken for an empty line, with no baseline (10br) | Ubuntu, Amazon Video | `prism-layout/src/inline.rs` (`finish`) |
| Kerning between a space and the next word was lost, so Arial text with " A", " T" or " Y" ran up to 0.055em wide at each (10bu) | Apple; any page in Arial or Helvetica | `prism-text/src/shape.rs` (`space_kern`) |
| `text-wrap: balance` and `pretty` filled lines as usual (10ca) | cloudflare, shopify, ubuntu | `prism-layout/src/inline.rs` (`even_lines`) |
| A subgrid's items did not count toward its parent's columns (10cd) | mozilla | `prism-layout/src/grid.rs` (`col_asks`) |
| A closed `<details>` was as wide as its hidden part (10cn) | MDN's picture | `prism-layout/src/tree.rs`, `layout.rs` |
| Lines broke around `/`, `?` and `-` in other places than Chrome's (10co) | MDN's picture | `prism-text/src/shape.rs` (`ascii_breaks`) |
| Tables with `margin: 0 auto`, and blocks in `<center>` or `align=center`, stayed at the left (10cp) | Hacker News' picture | `prism-layout/src/block.rs` (`size_children`), `prism-css/src/ua.css` |

**Watch for:** anonymous boxes (made for loose text or for blocks inside inlines) copying a style
they should not; margins that should collapse through a box that PRISM treats as a new formatting
context; percentages of sizes that are not known.

## Images, form fields and other replaced elements

| Problem | Pages | Fix |
|---|---|---|
| Form fields were pictures with a fixed size, so `width: 100%` made them tall (10c) | Google, Bing, Yandex, flickr, doi.org | `prism-css/src/ua.css`, `prism-layout/src/tree.rs` |
| A video or frame with nothing loaded kept a 2:1 ratio; Chrome gives it none (10w) | Zoom | `tree.rs`, `layout.rs` |
| An `<svg>` with a `viewBox` and no size had no ratio (10x) | Intuit | `tree.rs`, `flex.rs` |
| An unloaded image with `alt=""` and an `auto` side took 150px; Chrome makes it 20px (10av) | bit.ly, Intuit, SharePoint | `tree.rs` (`unloaded_image`) |
| `max-width: 100%` let an unloaded image shrink its container, as a loaded one does; Chrome keeps its set width, no side shorter than the 20px icon, and the icon's bottom as its baseline (10bi, Chrome's behavior) | wordpress.org, duckdns | `tree.rs` (`UNLOADED`), `layout.rs` |
| `<input type=image>` was a text field 20 letters wide, not a picture with a label (10bm) | duckdns | `prism-layout/src/tree.rs` (`unloaded_image`), `prism-css/src/ua.css` |
| An image in a `<picture>` took its size from its own attributes, not from the `<source>` in use (10cc) | mozilla, cnn | `prism-css/src/hints.rs` (`picture_source`) |
| `<img>` pictures were never painted, and `object-fit` was not read (10cs) | live pages | `prism-paint/src/pictures.rs` (`image`) |
| Boxes layout adds around text repeated their parent's opacity, transform and background (10cq) | live pages | `prism-paint/src/list.rs` (`wraps`) |
| Gradients and pictures behind the body did not cover the page (10cr) | live pages | `prism-paint/src/list.rs` (`canvas_layers`) |

**Watch for:** Chrome loaded few images in the saved pages, so an image's size usually comes from
CSS or the unloaded-image rules, not its file.

## Fonts (CI's Ubuntu)

| Problem | Fix |
|---|---|
| `system-ui` is Noto Sans in Chrome on Ubuntu (10i) | `prism-text/src/unix.rs` |
| Monospace is DejaVu Sans Mono, and Arial, Helvetica, Times, Courier fall back to Liberation (10n) | `prism-text/src/fonts.rs` |
| `cursive` and `fantasy` are the serif font in Chrome on Ubuntu (10bd, Chrome's choice) | `prism-text/src/unix.rs` |
| Spaces and digits stayed in the letters' font; Chrome takes them from the first listed font that has them, an emoji font too (10be) | `prism-text/src/shape.rs` |

A probe page laid out in Chrome on CI checked 59 family names one by one: PRISM picks Chrome's font for each. `@font-face` rules with `src: local(Arial)` (the size-adjusted "Fallback" faces many pages have) do not load in CI's Chrome, so PRISM's ignoring them agrees.

This machine lacks Noto Sans, so local counts run lower than CI (68 locally, 73 to 74 on CI). Count on CI.

## How Chrome measures, which the check had to copy

| Problem | Fix |
|---|---|
| Chrome's rectangles move with `transform`; PRISM gave layout boxes (10e) | `prism-paint/src/lib.rs` (`client_rect`) |
| Shapes inside an `<svg>` have rectangles in Chrome; PRISM gave none (10f) | `prism-layout/src/svg.rs` (`shape_rect`) |
| Shapes inside an `<svg>` ignored CSS: `transform`, `translate`, `rotate`, `scale`, `transform-box` and `display: none` (10bq) | `prism-layout/src/svg.rs` (`Ctx::transform`, `hidden`), `tree.rs` (`shapes`) |
| Chrome loads the pictures a page holds as `data:` URLs; the check gave PRISM no sizes for them (10bs) | `bench/tier1/src/pictures.rs` |
| Chrome was measured before it had given up on a page's blocked web fonts, so Snapchat matched in some runs only (10ci) | `bench/chrome/boxes.mjs` |
| Chrome said it had no mouse, so `@media (hover: hover)` and `(pointer: fine)` rules were off; PRISM says it has one (10cj) | `bench/chrome/boxes.mjs` |
| Chrome kept 15px for scrollbars it never drew, where a page asks for `scrollbar-gutter: stable`; PRISM's scrollbars take no room (10ck) | `bench/chrome/boxes.mjs` |

## Limits to keep in mind

- **Style memory:** an inherited or common longhand costs about 0.33% style memory (one 24-byte value
  in each of about 205 style records). A rare one that is not inherited costs next to nothing when
  its row in `properties.txt` comes after `grid-template-columns` (10bn). The branch is 12% under
  main's baseline since then.
- **Tried and dropped** (each lost more pages than it gained): sizing unloaded images from their
  `width` and `height` attributes; clipping alt boxes; making `pointer` and `hover` media queries say `none`
  (helps Tumblr and Opera, but contradicts the test `media_queries_test_the_window`; Nathan's call).

## Still wrong

| Problem | Pages | Note |
|---|---|---|
| `data:` images, which Chrome loads and the check gives PRISM no size for | Apple, Amazon | not a layout fault |
| A `position: fixed` list with `height: 100%` is 60px in Chrome, 800px in PRISM | Amazon Video | open |
| `grid-row` spans with `:nth-child` placement | SharePoint | open |
| Line heights of the page's own web fonts | amazonaws, Fastly | fonts |
| Right-to-left pages get inline sides the wrong way round | | inline sides are read as left and right |
| `zoom` with a number, a language picker and the hero | WordPress.com | 42% |
| `@font-face` with `local()`, `size-adjust` and `ascent-override` | Forter | 52%; the styler reads no `@font-face` |

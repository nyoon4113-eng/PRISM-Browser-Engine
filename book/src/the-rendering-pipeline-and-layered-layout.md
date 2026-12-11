# The rendering pipeline and layered layout

The pipeline is the assembly line that turns a page's code into pixels; in PRISM, every station on it is made of beams.

![rendering pipeline · 5 stages, 1 router](images/fig-07.png)

*rendering pipeline · 5 stages, 1 router*

**The five stations**

1. **Parse.** The HTML text is read and turned into the Tiny DOM. On a repeat visit, the pre-read cache loads the finished structure instead, skipping this station.
2. **Style.** Every element's colours, fonts and sizes are worked out from the CSS. Every element in a level is styled at once, and identical elements share one style record.
3. **Layout.** Every box gets its size and position on the page. This is PRISM's most original station (below).
4. **Paint.** The screen is cut into tiles; each tile's drawing commands are one beam, and only tiles that changed are redrawn.
5. **Composite.** The GPU stitches the tiles into the final frame and scrolls it smoothly, even while scripts are busy.

### Layered layout: why browsers do it one box at a time, and how PRISM does a whole level

In normal browsers, layout runs box by box: a box cannot be placed until the box before it is finished, so one core does it all. PRISM works one level of the page at a time instead, and every box in a level is handled at the same moment.

![layered layout · two passes, one level at a time](images/fig-08.png)

*layered layout · two passes, one level at a time*

- **Pass 1, going up:** the smallest boxes measure themselves first, all at once; then their parents add them up, all at once; and so on up to the page.
- **Pass 2, going down:** the page tells every section where it goes, all at once; each section tells its children, all at once.
- **Stacking in parallel:** where boxes sit one after another, positions are a running total, which can be computed in parallel using the same prefix-sum trick GPU renderers use.
- **Guess-and-fix for hard cases:** floating images and similar cases break the clean order. PRISM guesses their size (from the last visit or a tiny model), lays out in parallel, then fixes any wrong guess. These were the cases that broke Servo's first parallel layout, so they run in order until guess-and-fix proves itself.
- **CPU or GPU:** ordinary pages run layout on CPU cores; very large pages can run it on the GPU.

**Evidence:** a UC Berkeley team built a level-by-level parallel layout engine that rendered sites like Wikipedia ([Meyerovich and Bodík, 2010](https://archives.iw3c2.org/www2010/_lmeyerov/projects/pbrowser/pubfiles/playout.pdf)); it never shipped in a browser.

**What I will use:** `html5ever` for reading HTML at first, `cssparser` for splitting CSS text, `skrifa` and `rustybuzz` for fonts and text shaping, `wgpu` and `vello` for the GPU. Styling, layout, paint and compositing are PRISM's own code. **Size:** about 23,000 lines. **Done when** a saved Wikipedia article renders correctly and scrolls at 60 frames per second on the reference laptop.

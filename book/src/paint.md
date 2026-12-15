# Paint: from boxes to a display list

Layout says where every box and every glyph goes; paint says what to draw there and in what order. The `prism-paint` crate does not make pixels. It makes a display list, a flat list of filled rectangles, borders and runs of glyphs in page coordinates, and cuts the page into tiles so the GPU stage draws each part of the page once and keeps it.

**How it works**

1. **Painting order.** CSS draws a page in layers (CSS 2.1 appendix E). Inside each stacking context: its own background, then child contexts with a negative `z-index`, then the backgrounds of blocks, then floats, then what is in lines (text and inline boxes), then positioned boxes and contexts at `z-index: 0`, then contexts above 0. A box makes a stacking context when it is positioned with a `z-index`, is a flex or grid item with one, is `position: fixed`, or has `opacity` below 1. Floats, inline-blocks and positioned boxes with `z-index: auto` are painted whole, as if they made one, but real stacking contexts inside them join the parent's.

2. **Groups.** Some items are drawn together: everything inside a box with `overflow` other than `visible` is clipped to its padding box, a box with `opacity` is drawn as one see-through layer, and a `position: fixed` box stays put while the page scrolls. Each of these makes a group, and every item says which group it is in. The GPU stage turns groups into layers.

3. **Text.** Each fragment of a line becomes one glyph run per font, with each glyph placed on the baseline from the shaper's advances and offsets. Underlines, overlines and lines through come from the text's own box and the inline boxes around it, but not from past an inline-block or a float, as CSS says.

4. **Colors.** Colors written in other color spaces (`lab()`, `lch()`, `oklab()`, `oklch()`, `color(display-p3 ...)` and the rest) become sRGB here, with the formulas of CSS Color 4. Colors outside what sRGB can show are clamped.

5. **Tiles.** The page is cut into 256-pixel squares. Each tile lists the items that touch it and keeps a fingerprint of them: where they are, their colors, their glyphs and their groups. When the page changes, a new display list is built (it takes well under a millisecond for a long article) and only tiles whose fingerprint changed are marked to paint again. Scrolling changes no fingerprint, so it paints only tiles it has never painted. Fixed boxes are not in the tiles; they are drawn over them every frame. Each item is fingerprinted and placed on the tiles on its own, so the items are a job the Beam Router runs in whichever of its four ways is fastest for the page: one thread, SIMD, beams, or SIMD in beams. The results go into packed columns, one number per item, and each beam writes only its own run of items, so cores never write the same memory. The tile numbers are worked out eight items at a time from columns of the items' rectangles, which the compiler turns into SIMD instructions. The lists of items per tile are packed into one array as well, so building them makes no small allocations.

**What it supports so far**

- Background colors, borders (widths, colors and styles for the GPU to draw), text and its decorations, `visibility`, `opacity`, `overflow` clipping, `z-index` and the CSS painting order, and the canvas taking the root's or the body's background.
- The `background` shorthand, for its color.

**What it leaves for later**

- Background images and gradients, `border-radius`, `box-shadow`, `outline`, `transform` and filters.
- Images (`<img>`): their boxes are laid out, but nothing is drawn in them yet.
- Clipping of absolutely positioned boxes by the boxes they escape, and inline boxes raised by `position: relative`; both are drawn in the flow's place.

**How we check it**

- **The paint gate.** A long page is scrolled down in uneven steps and back up: every tile is painted exactly once. Painting the same page again changes no tile, and changing one block's color repaints only the two rows of tiles it covers.
- **Unit tests** cover the painting order, color spaces, text placement and decorations, borders on inline boxes broken across lines, clipping, see-through and fixed groups, and hidden boxes.
- **A benchmark** paints a saved Wikipedia article, prints how long the display list and tiles take (the tiles without the router, and in each of the router's four ways), scrolls the whole article down and back up, and fails if any tile is painted twice.

**Done when** the paint gate passes and the article scrolls without repainting.

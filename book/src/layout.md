# Layout: where every box goes

Layout is the third station of the pipeline. Style has given every element its look; layout works out its place: how wide and tall each box is and where it sits on the page. Paint reads those boxes next. This chapter explains how the `prism-layout` crate does it.

Layout looks like a job that must go in order: a paragraph's height depends on its width, its width depends on its parent, and the parent's height depends on all its children. PRISM splits it into passes that each go one way through the tree, so that every level of a pass can run at once, as beams.

**How it works**

1. **A box tree.** Layout first builds its own tree from the Tiny DOM: one box per element, minus `display: none`, plus the boxes CSS adds without an element, like the anonymous block that wraps loose text next to a `<div>`, a table's missing rows and cells, and a list item's marker. Each box knows its kind (block, inline, flex, grid, table, row, cell and so on) and a few flags: does it start its own formatting context, is it floated, is it positioned. Boxes with the same style share one style record.

2. **Pass 1, bottom-up: how wide could it be?** Every box works out its narrowest width (the longest word, the widest image) and its widest width (everything on one line). A parent's answer comes from its children's, so this pass goes from the deepest level up. Flex items, grid tracks and table columns are all sized from these two numbers.

3. **Pass 2, top-down: how wide is it?** Starting at the window, each box gives its children their widths: a block fills its parent, a float or an inline-block shrinks to fit, a flex container shares its line among its items, a grid sizes its columns, a table its columns. A parent's choice only needs its own width, so this pass goes from the top level down.

4. **Pass 3, bottom-up: how tall is it, and where are the children?** With widths known, each box lays out its children: a block stacks them and collapses their margins, a paragraph breaks its text into lines and lines up the pieces, a flex container places its lines and aligns its items, a grid sizes its rows, a table its rows. Every child's position is kept relative to its parent, so this pass also goes from the deepest level up.

5. **Pass 4, top-down, on one thread: where is it on the page?** A short walk adds up the relative positions into page positions, applies `position: relative`, and places absolutely positioned boxes in their containing blocks, where their own layout runs. This pass is cheap, so it stays on one thread.

6. **Levels as beams.** In passes 1 to 3 every box of a level can be laid out at the same moment, because it only reads its children (going up) or its parent (going down). So each level is split into beams and handed to the Beam Router, just as style does. Below the top few levels, a subtree that holds a small share of the page goes out whole, in one job, and a beam lays it out from top to bottom without waiting for other levels. Each job writes its results into its own small overlay; when a level is done, the overlays are merged. One thread and beams give exactly the same boxes, and a test checks that.

7. **Floats, the one non-local part.** A float shortens the lines of every block beside it, down the page. The levels do not know about floats; the root of each formatting context that holds floats walks its flow in order afterwards, placing floats and laying out again only the blocks that touch them. Most pages have few floats, so this costs little.

8. **Text without fonts yet.** Line breaking needs to know how wide each piece of text is. Until `prism-text` arrives, a simple stand-in measures every character as a square one em wide, like the Ahem test font the Web Platform Tests use. Layout only talks to it through a `Shaper` interface, so the real shaper drops in without changing layout.

**What it supports so far**

- **Block layout:** widths, heights, `min-` and `max-` sizes, `box-sizing`, auto margins, margin collapsing (through empty boxes too), floats and `clear`, and formatting contexts that avoid floats.
- **Inline layout:** white-space collapsing and `white-space`, line breaking (with `overflow-wrap` and `word-break`), `text-align` including `justify`, `text-indent`, `vertical-align`, inline-blocks, images, `<br>`, list markers, letter and word spacing, `text-transform`, and right-to-left lines.
- **Flexbox:** rows and columns, reversed, wrapping, `order`, grow and shrink with the spec's freeze loop, `min-width: auto`, gaps, `justify-content`, `align-items`, `align-self`, `align-content`, auto margins and baselines.
- **Grid:** fixed, percentage, `fr`, `auto`, `min-content`, `max-content`, `fit-content()` and `minmax()` tracks; `repeat()` with `auto-fill` and `auto-fit`; named lines; placement by number, name and span; auto-placement, sparse and dense; gaps; and alignment of tracks and items.
- **Tables:** automatic and fixed layout, `colspan` and `rowspan`, captions, `border-spacing`, collapsed borders (approximated), and cell vertical alignment.
- **Positioning:** relative, absolute and fixed, with the CSS 2 rules for widths, heights and auto margins, and static positions inside flex and grid containers.

**What it leaves for later**

- Vertical writing modes, masonry, subgrid, multi-column layout, `aspect-ratio`, `contain` and the `stretch` size keyword.
- Floats are placed exactly on one thread and approximately when a float's formatting context is split across beams; flex baselines of items without text are synthesized from the bottom.
- Table captions sit inside the table box, and collapsed borders split each border in half instead of picking the winning one.
- Real fonts arrive with `prism-text`; until then text is measured as Ahem squares.

**How we check it**

- **Unit tests** cover blocks, margin collapsing, line breaking, inline-blocks, flex rows and columns, grid tracks, table columns, floats, positioning, and that beams match one thread.
- **Web Platform Tests.** Thousands of layout tests call `checkLayout()`, which compares each element's size and position with the numbers written on it, as Chrome lays it out. A runner reads those numbers and checks them against PRISM, for the normal-flow, flexbox, grid, tables, positioning, sizing and alignment folders. Tests that need script to change the page first, or a feature in the list above, are skipped and counted. CI fails if a folder drops below its floor.
- **A benchmark** lays out a saved Wikipedia article on one thread and with beams, prints both times, and checks that every box lands in the same place.

**Done when** the supported layout modes pass their Web Platform Tests above their floors, and a saved Wikipedia article lays out the same way on one thread and with beams. Comparing whole pages with Chrome screenshots comes with paint, once PRISM can draw them.

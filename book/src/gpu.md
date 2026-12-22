# GPU: from a display list to the screen

Paint gives a display list and a page cut into tiles. The `prism-gpu` crate turns them into pixels. It draws each tile once with [vello](https://github.com/linebender/vello), a GPU renderer for shapes and text, keeps the drawn tiles in a texture on the GPU, and puts the screen together from them every frame on its own thread. The `prism-viewer` program wraps this in a window: it opens a saved page, and the page scrolls with the keys and the mouse wheel.

**How it works**

1. **Finding a GPU.** PRISM asks [wgpu](https://wgpu.rs) for a graphics card. On Windows it uses DX12; elsewhere it takes what the system offers (Vulkan, Metal). With no card, it falls back to a software GPU: WARP on Windows, llvmpipe on Linux. Setting `PRISM_GPU=software` forces the fallback, which is how the tests run on machines without a card. On WARP, vello's first stages (the ones that sort shapes into tiles) crash, so there they run on the processor and only the final drawing runs on the GPU. That choice lives in `platform.rs`, with the other differences between systems.

2. **Drawing tiles.** For each tile the display list says needs painting, the items that touch it are turned into vello shapes: rectangles for backgrounds, glyph outlines from the same font files the shaper used, and four trapezoids for a box's borders so each side keeps its own color. Double, groove, ridge, inset and outset borders are bands of the side, listed in a table; dotted and dashed ones are dashed lines clipped to their side. Groups from paint become vello layers: a clip, an opacity, or both. Several tiles are drawn in one pass into a scratch texture, then copied into their places.

3. **The processor lane.** A software GPU is itself a program on the processor, and pretending to be a GPU costs it on every pixel. So on a software GPU tiles can be drawn by [vello_cpu](https://crates.io/crates/vello_cpu) instead: each tile is a beam, the cores take tiles one at a time, each with its own copy of the painter, and the pixels are copied into the atlas. The painter does not know which lane it draws for: both take the same shapes, paints and layers. Which lane is used is not guessed. As Calibrate does, the renderer times each lane once, the first times tiles are drawn, and keeps the faster; on a real graphics card the GPU lane is always used. `PRISM_LANE=cpu` or `PRISM_LANE=gpu` picks one.

4. **The atlas.** Drawn tiles live in one array texture on the GPU, with room for about two screens of tiles. When it is full, the tile used longest ago is dropped, and paint is told to draw it again if it comes back into view.

5. **Putting the screen together.** Each frame copies the tiles in view from the atlas to the screen, one textured square per tile, at whole-pixel positions so text stays sharp. Boxes with `position: fixed` are drawn into a layer the size of the window and laid on top. When no tile needs drawing, the next row below the window is drawn ahead, so scrolling down rarely waits.

6. **The compositor thread.** The window sends messages: show this display list, scroll by this much, resize. The compositor thread glides the scroll position toward where it should be and draws a frame for each screen refresh while there is something to do, then sleeps until the next message. A new page or a resize is styled and laid out on a third thread, so the window never stops answering.

**What it supports so far**

- Everything paint puts in a display list: backgrounds, all border styles, text in every script the shaper handles, opacity, clipping and fixed boxes.
- A Windows program, `prism-viewer.exe`, built in CI. Open a saved `.html` file with it, or drop one on its window. Arrows, Page Up and Page Down, Space, Home and End, and the mouse wheel scroll; F5 loads the file again.

**What it leaves for later**

- Images, which paint does not list yet.
- A glyph atlas: vello draws text from its outlines every time a tile is drawn, which is fine because tiles are drawn once.
- Fixed boxes are always drawn above the page, even when CSS puts something over them.
- Comparing screenshots with Chrome's. The benchmark saves its screenshots so they can be looked at.

**How we check it**

- **The GPU gate.** The scroll benchmark draws a saved Wikipedia article in a 1280 by 800 window and scrolls it down and back up, 25 pixels a frame. It prints how long the first frame takes and how long frames take when they only copy tiles and when they also draw new ones, and saves screenshots of the top and the middle of the page. It fails if the first frame is blank.
- **Unit tests** draw small pages on a software GPU and read the pixels back: boxes land where layout put them, scrolling moves by whole pixels and draws each tile once, see-through and clipped boxes blend as they should, fixed boxes stay put, each border side keeps its color, text is drawn with the fonts it was shaped with, and a change redraws only the tiles it touches.

**Done when** the article scrolls without a frame over 16.7 ms (60 frames a second) on a GPU, and the Windows program opens and draws saved pages.

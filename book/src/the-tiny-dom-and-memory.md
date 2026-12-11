# The Tiny DOM and memory

The Tiny DOM is how PRISM stores a page in memory: packed into tight tables instead of millions of separate objects, a trick borrowed from game engines.

**Why it matters.** A CPU reads memory in chunks. When the data it needs sits side by side, one read brings in many useful values. When data is scattered, the CPU waits on memory again and again. Usual engines store every element of a page as a separate object linked by pointers, so the CPU jumps around.

![page storage · usual engines vs PRISM's Tiny DOM](images/fig-06.png)

*page storage · usual engines vs PRISM's Tiny DOM*

**How I will build it**

1. **Every element is a number.** Elements get 32-bit ids instead of pointers, and parent, child and sibling links are stored as ids.
2. **One column per stage.** Tag and attributes, computed style, layout box and paint data each live in their own column. The layout stage reads only the layout column, so the CPU's cache holds only what it needs.
3. **Words stored once.** Tag names, class names and repeated text are kept once and referred to by a small number.
4. **Shared styles.** Elements with identical styles point to one style record.
5. **One memory block per page.** Closing a page frees everything in a single step.
6. **Safe sharing.** Beams read shared data freely and write only to their own output; Rust checks this when the code is compiled, so there are no data races.

**Lighter everywhere else, too**

- **Frozen tabs:** an idle tab shrinks to a snapshot that uses almost no memory and thaws instantly.
- **Conveyor belt:** memory for items scrolled far away is reused for the items coming in.
- **Right-size images:** a large photo shown small is decoded at the small size.
- **Duplicate killer:** identical files across tabs are stored once.

**What I will use:** plain Rust, no outside libraries. **Size:** about 2,100 lines with change tracking. **Done when** a saved Wikipedia article takes less memory than the same page stored the usual way, measured.

# PRISM JS design: split the beam

This chapter is the newest design for PRISM JS. Where it differs from the chapter before it, this one wins.

## The idea

Most JavaScript on the web runs in short bursts: a click, a scroll, a page load. Big engines are built for long-running code, and they spend the first moments of every page warming up. I want PRISM JS to be fast from the very first run, small enough to teach from, and correct at every step.

## Three levels, each feeding the next

| Level | What it does |
|---|---|
| **Glow** | A small interpreter for cold code, and for sites where no compiled code is allowed |
| **Ray blocks** | Code is cut into small blocks. Each block is compiled the first time it runs, and keeps a separate version for each set of types it sees |
| **Focus** | The optimizer for very hot code. It takes linked blocks, which already know their types, and rebuilds them as one fast piece |

Ray blocks use a proven idea called **lazy basic block versioning**, first built for JavaScript in the Higgs research engine and later shipped in Ruby's YJIT. There is no separate profiler: a block that sees numbers gets a number version, and a block that later sees strings gets a second version beside the first. A wrong guess just adds a version instead of throwing work away.

Blocks are made by **copy-and-patch**: pre-built pieces of machine code are copied and filled in. Both Glow and Ray are generated from one instruction table, so the whole engine is described once.

## Calls without heavy inlining

Big engines copy small functions into their callers (inlining) so the optimizer can see both at once. PRISM does this more lightly:

- **Stitching.** Only the hot blocks of a called function are linked into the caller's chain. Cold parts stay where they are, so code grows much less.
- **Type passing.** Types flow into and out of functions without copying any code.
- **Featherweight calls.** Arguments travel in registers, and there is no stack-frame setup, so a call costs very little.
- **Full inlining only for tiny functions**, such as getters and one-line helpers.

## Focus

Focus handles the code that runs millions of times. It removes temporary objects that never escape (escape analysis), keeps numbers as raw numbers, and assigns registers. It uses **Cranelift**, a Rust code generator made by the Bytecode Alliance, to turn the result into machine code. Writing our own would take years and gain very little, so PRISM spends that effort where it is unique.

If a Focus guess turns out wrong, PRISM falls back to Ray blocks, not all the way to the interpreter, so the slowdown is small. Each block also has a version limit; after that it uses one general version instead of growing forever.

## The light map

While translating, PRISM labels every piece of code:

- **Pure:** touches nothing outside itself.
- **Reads:** looks at the page or shared data without changing it.
- **Writes:** changes the page or shared data.

Pure and read-only pieces with no links between them can run at the same time on different cores. Pieces that write run in order, as JavaScript's rules require. Pure number loops can also become SIMD instructions that handle 8 to 16 numbers in one step.

## Stub, don't delete

Research found that about 70% of the functions on a typical page never run. PRISM never translates them up front:

1. **Definitely dead** code, such as code after a `return`, is removed.
2. **Probably dead** functions become tiny stubs. If one is ever called, the real function is translated on the spot.
3. **Learned dead** functions, which Echo saw never run on past visits, are not even scanned next time.

Nothing is truly deleted, so no site breaks.

## Memory

- **Shape tables:** objects of the same shape are stored together in columns, like the Tiny DOM. This is still research, so it will be measured before it is relied on.
- **Flash memory:** each event gets its own scratch memory, wiped in one step when the event ends.

## Never wrong, only faster

Every level must give exactly the same result as Glow. PRISM checks this with:

- **Differential testing:** the same code runs on Glow, Ray and Focus, and any difference is a bug.
- **Fuzzilli**, a fuzzer built to find bugs in JavaScript compilers.
- **test262**, the official JavaScript test suite, in CI.
- **Repeatable runs**, so every bug can be replayed.

## Where PRISM aims to beat Chrome

| Area | How | Chance |
|---|---|---|
| First visit | Library pack, lazy parsing, Ray blocks fast from the first run | Good |
| Repeat visit | Echo and Afterglow | Good |
| Memory | Shape tables, flash memory, compact bytecode | Good |
| Real apps | Event beams on several cores, compiling on efficiency cores | Possible |
| Peak speed on heavy code | Focus with stitching and type passing | Hardest, years of work |

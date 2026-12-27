# PRISM JS, the light engine

PRISM JS is PRISM's own JavaScript engine: it prepares code before it runs and splits the work across cores, where Chrome's V8 watches code run first and then optimizes it.

**What a JavaScript engine does.** JavaScript is the code that makes pages react: menus opening, buttons liking a post, a feed loading more. The engine reads that code and runs it. It is the largest and hardest part of any browser.

![PRISM JS · how a page's scripts are prepared and run](images/fig-09.png)

*PRISM JS · how a page's scripts are prepared and run*

**The parts, named after light**

| Part | What it does | Evidence it can work |
| --- | --- | --- |
| **Glow** | Compact bytecode for code that runs rarely; starts instantly | Meta's [Hermes](https://github.com/facebook/hermes) is built around compact, ahead-of-time bytecode |
| **Ray** | Stamps out machine code from ready-made templates (copy-and-patch), fast enough to compile every needed function at once on every core | A copy-and-patch WebAssembly compiler made code 4.9x to 6.5x faster than Chrome's baseline compiler ([Xu and Kjolstad, 2021](https://arxiv.org/abs/2011.13127)) |
| **Laser** | Follows the exact path through the hottest loops and compiles it for top speed | The tracing approach behind LuaJIT |
| **Echo** | Remembers which functions ran last visit and their types, so they compile at once | Compiling the right functions early sped up 17 of 20 popular pages in V8's experiment ([V8 blog](https://v8.dev/blog/explicit-compile-hints)) |
| **Afterglow** | Saves the page's JavaScript state and restores it next visit | Node.js snapshots roughly halve its startup time ([Igalia](https://www.slideshare.net/igalia/startup-snapshot-in-nodejs)) |
| **Spectrum** | Runs independent pieces on other cores and rolls back if they collide | Research systems ran popular web apps 2x to 8x faster on eight cores ([Martinsen and Grahn](https://hgr.cse.bth.se/Papers/mcc2011_crc_tls.pdf)) |

**The speed ladder.** PRISM JS starts with QuickJS behind a plug so real sites work early, then climbs past each rival in turn. The first three rungs, on a standard benchmark:

![boa-dev/data benchmark results, as reported by issoh.co.jp, July 2026](images/fig-10.png)

*boa-dev/data benchmark results, as reported by issoh.co.jp, July 2026*

After rung 3 come the bigger goals: beating V8 on repeat visits (Echo and Afterglow), then on startup and memory, and finally V8's peak speed (Laser).

**How I will build it**

1. **The plug first.** One narrow interface between the engine and the page, with QuickJS behind it at the start.
2. **An engine factory.** Each instruction is described once, and both Glow and Ray are generated from that description, the method shown by Deegen ([Xu and Kjolstad, 2024](https://arxiv.org/abs/2411.11469)).
3. **Borrow the plumbing.** The `oxc` parser reads JavaScript; `regress` handles the regular expressions that PRISM's own Spark (`spark.rs`) does not; `temporal_rs` and ICU4X handle dates and languages. Parts of the standard library are written in JavaScript itself, as Firefox and Safari do.
4. **Climb in order:** Glow, then memory and garbage collection, then Ray, Echo and Afterglow, then Laser, then Spectrum.
5. **Let tests check the work.** About 50,000 official test262 tests, scripts compared against V8 automatically, and Google's open-source Fuzzilli tool generating random programs to find crashes.

**Size:** about 70,000 lines, most of it JavaScript's built-in library. **Honest projection:** Spectrum might make parallel-friendly JavaScript about 1.5x to 2x faster than today's Chrome on an eight-core PC, with little change on typical pages; this is an estimate to test.

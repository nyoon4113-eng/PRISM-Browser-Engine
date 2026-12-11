# Goals

PRISM has three goals, and every design choice in this article serves at least one of them.

![PRISM's goals · 3 pillars on one foundation](images/fig-03.png)

*PRISM's goals · 3 pillars on one foundation*

**Fast.** A modern laptop has 4 to 16 CPU cores and a GPU, yet a browser arranges each page on one core. PRISM puts all of them to work. It also remembers each site, so the second visit skips work the first visit already did.

**Light.** Big engines carry tens of millions of lines of code. PRISM aims for a small, readable engine and low memory use, so it runs well on an ordinary 8 GB laptop with many tabs open.

**Open and teachable.** PRISM is not a copy of Chrome, Firefox or Safari, and it is written to be read. It borrows proven open-source parts for routine jobs like secure connections and image decoding, but the engine's design and its new ideas are its own, explained so others can learn from them and improve them.

**The foundation** under all three: Rust, a language that prevents most memory bugs; benchmarks that decide what stays; and a rule that every feature must be correct before it is made fast.

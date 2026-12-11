# Targets

Each goal becomes a number PRISM must hit on the reference machine, an 8 GB HP laptop running Windows. A feature that breaks a target does not ship until it fits.

| Target | Number | How it is checked | Checked from |
| --- | --- | --- | --- |
| Engine size, without JavaScript | under 10 MB | Release build, measured on every change | Stage 2 |
| Engine size, with JavaScript | under 15 MB | Release build | Stage 4 |
| Memory for one simple page | under 30 MB | Steady memory on a saved test page | Stage 2 |
| Memory for a frozen background tab | under 2 MB | Memory after a tab is frozen | Stage 6 |
| Saved page, launch to first pixels | under 200 ms | Timed from start to first frame | Stage 2 |
| Scrolling | 60 frames per second | Slowest frames in a scripted scroll | Stage 2 |
| PRISM's own code before JavaScript | under 40,000 lines | Line counter in every build | Stages 1 to 3 |
| Repeat visits | faster than Chrome | Same pages, same laptop, second visit | Stage 6 |
| JavaScript speed | beat Boa, then QuickJS, then V8 with its JIT off, then V8 | Standard JavaScript benchmarks | Stage 4 onward |

Every number is a target set before any code exists. Each will be measured, and any target that proves wrong will be adjusted openly, not quietly.

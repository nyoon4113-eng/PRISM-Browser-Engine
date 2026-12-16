# Tier 1 stage timer

`prism-tier1` runs PRISM's Tier 1 stages (HTML reader, style, layout,
text, display list, tiles) on one saved page, on one thread. CI uses it
for the speed and memory gates of the ratchet (see `bench/ratchet` and
`bench/baseline.txt`):

- `cargo run --release -p prism-tier1 -- bench/tier1/wikipedia-web-browser.html`
  prints each stage's time and the memory its result keeps.
- `bench/tier1/count.sh target/release/prism-tier1 bench/tier1/wikipedia-web-browser.html`
  counts each stage's CPU instructions exactly with callgrind
  (`apt install valgrind`). These counts are what the speed gate checks,
  because they barely change between runs, while times on a shared CI
  machine can jump by 10% or more.

## The saved page

`wikipedia-web-browser.html` is the English Wikipedia article "Web
browser" (https://en.wikipedia.org/wiki/Web_browser), saved unchanged on
2026-12-15. Its stylesheets are links to Wikipedia's servers, so PRISM
and Chrome both lay it out with their default styles only. The text is
CC BY-SA 4.0, Wikipedia contributors. It is kept only as test input,
the way browser engines keep saved pages for testing; it is not part of
PRISM's MPL-2.0 code. It is kept fixed so the numbers stay comparable
from one commit to the next.

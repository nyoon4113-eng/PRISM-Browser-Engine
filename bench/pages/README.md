# Saved pages for the render benchmark

These ten pages were saved on 2026-12-15 by `bench/render/capture.mjs` so the
render benchmark runs with no network. The script removed every script and
inlined each stylesheet into a `<style>` element; nothing else was changed.
Images are not saved, so both PRISM and Chrome draw them as missing.

| File | Saved from | Content license |
|---|---|---|
| `bbc-news.html` | https://www.bbc.com/news | BBC, all rights reserved |
| `books-shop.html` | https://books.toscrape.com/ | Demo site made for scraping practice |
| `github.html` | https://github.com/rust-lang/rust | GitHub page chrome; repository text MIT/Apache-2.0 |
| `hacker-news.html` | https://news.ycombinator.com/ | Y Combinator, all rights reserved |
| `lobsters.html` | https://lobste.rs/ | Lobsters, BSD-3-Clause site code |
| `mdn.html` | https://developer.mozilla.org/en-US/docs/Web/HTML/Reference/Elements/div | CC-BY-SA 2.5, Mozilla Contributors |
| `python-org.html` | https://www.python.org/ | Python Software Foundation |
| `rust-blog.html` | https://blog.rust-lang.org/ | MIT/Apache-2.0 |
| `rust-book.html` | https://doc.rust-lang.org/book/ch01-00-getting-started.html | MIT/Apache-2.0 |
| `wikipedia.html` | https://en.wikipedia.org/wiki/Web_browser | CC BY-SA 4.0, Wikipedia contributors |

They are kept here only as test input for measuring PRISM, in the same way
browser engines keep saved pages for testing. They are not part of PRISM's
MPL-2.0 code. To refresh them, run `node bench/render/capture.mjs` on a machine
with network access and Chrome.

# PRISM

**One beam becomes thousands. Thousands work as one.**

PRISM is an open-source, educational browser engine written in Rust for Windows. It helps students, hobbyists and developers understand how browsers work, and invites them to help build one.

The web needs more than one or two engines. PRISM is an independent engine: no ads, no search deals, no tracking, and decisions made in public.

> **Status:** PRISM opens live web pages: it fetches, reads, styles, lays out and draws them, follows links, and sends search forms. It matches Chrome's layout on 94 of the 100 saved test pages. Its JavaScript engine can read and change the page and answer clicks and timers, but it knows only part of the language, so sites built mostly from scripts do not work yet. There are no cookies, logins or sandbox yet.

## What makes PRISM different

- **Beam Router:** every job is split into small "beams" and routed to the right place: skipped, delayed, merged, run on a CPU core or sent to the GPU.
- **Tiny DOM:** the page is stored as compact, data-oriented tables, so the engine stays small and fast.
- **Layered layout:** the page is laid out one tree level at a time, with each level done in parallel.
- **PRISM JS:** our own JavaScript engine, designed to be small enough to teach from.
  - **Glow** is a compact interpreter.
  - **Ray** compiles small blocks of code that learn their own types.
  - **Focus** optimizes only the hottest code.
- **Lean by rule:** every crate has a line budget, and size is checked in CI.

## Who PRISM helps

- **Students:** learn Rust, browser architecture, rendering engines and open-source development.
- **Teachers:** real-world browser examples, diagrams and classroom projects.
- **Developers:** an easy-to-read codebase, beginner-friendly issues and room to experiment.

## The PRISM Book

The full design, with diagrams, is in **The PRISM Book**: https://nyoon4113-eng.github.io/PRISM-Browser-Engine/ (source in [`book/`](book/)).

## Build

```
cargo build
cargo test
```

## Open a page

```
cargo run --release -p prism-viewer -- example.com
```

Press Ctrl+L and type an address, click links to follow them, and press Backspace to go back. You can also drop a saved page on the window.

## Roadmap

1. Core: Beam Router and Beam Visualizer
2. Pipeline: parse, style, layout, paint, composite (with Calibrate)
3. Real web: networking, images, fonts, forms
4. PRISM JS and Refraction (fast WebAssembly)
5. Safety and shell: sandboxing, accessibility, an embedding API and a demo browser
6. Signature features

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md). Every change goes through a pull request and a review.

## License

PRISM is licensed under the [Mozilla Public License 2.0](LICENSE).

The name "PRISM" and its logo are not covered by the license; see [TRADEMARKS.md](TRADEMARKS.md).

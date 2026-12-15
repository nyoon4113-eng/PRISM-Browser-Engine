# PRISM Tier 1 correctness log

One line per step: what changed, the scores before and after, and speed.
Numbers come from the CI ratchet (bench/ratchet) unless a line says otherwise.

| date | branch | step | result |
|---|---|---|---|
| 2026-12-15 | correct-ratchet | 1. CI ratchet | Baseline from CI: html5lib 367 of 1,973; CSS WPT 2,926 of 3,448; layout 3,133 of 5,381; Chrome pages 7 of 7; Wikipedia 15,058 px (Chrome 12,644 px). Sabotage: a score drop of 1, html instructions +3.2% and text memory +5.3% each fail the run. |
| 2026-12-15 | correct-html | 2. Data quick wins | All 2,231 named character references (perfect hash), Windows-1252 for codes 128 to 159, and comments, doctypes, SVG/MathML and templates kept in side tables. html5lib 367 to 1,030 of 1,973. HTML instructions +2.1%, memory +0.2%. |
| 2026-12-15 | correct-html | 3. Spec HTML reader | New tokenizer and tree builder that follow the WHATWG rules. html5lib 1,030 to 1,967 of 1,973 (99.7%); the 6 left need scripts to run. html5ever checker: 19,992 of 20,000 pages agree, the other 8 are where html5ever is older than the spec; 500,000 pages on 5 seeds show no other difference. HTML instructions 30.39M to 28.26M (-7.0%, measured locally), memory +0.2%. Sabotage: dropping `b` from the formatting rule gives 60 checker differences and html5lib 1,912. |
| 2026-12-15 | correct-layout | 4a. Layout checker vs Chrome | New crate bench/layout-check: 10,000 random pages of block, flex, grid, table and positioned boxes (seed 2026), laid out by PRISM and by Chrome in CI and compared box by box (1px). Sabotage: corrupting every 7th page of rects drops agreement from 100% to 85.8%. |
| 2026-12-15 | correct-layout | 4b. Grid areas and percentage heights | Percentage heights of grid items resolve against the grid area; new grid-template-areas, grid-area, grid-template, grid and place-* in prism-css, with area line names in layout. css-grid 1,061 to 1,577 of 2,379 (44.6% to 66.3%); layout total 3,132 to 3,648; CSS WPT 2,926 to 2,955. Instructions within 0.05% per stage, style memory +0.75%. |

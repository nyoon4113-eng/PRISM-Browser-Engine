# PRISM Tier 1 correctness log

One line per step: what changed, the scores before and after, and speed.
Numbers come from the CI ratchet (bench/ratchet) unless a line says otherwise.

| date | branch | step | result |
|---|---|---|---|
| 2026-12-15 | correct-ratchet | 1. CI ratchet | Baseline from CI: html5lib 367 of 1,973; CSS WPT 2,926 of 3,448; layout 3,133 of 5,381; Chrome pages 7 of 7; Wikipedia 15,058 px (Chrome 12,644 px). Sabotage: a score drop of 1, html instructions +3.2% and text memory +5.3% each fail the run. |

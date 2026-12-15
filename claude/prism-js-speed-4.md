# PRISM JS speed pass 4 (Dec 15)

Branch `prism-js-speed-4`, stacked on `prism-js-speed-3`.
Asked for: make fib faster (the redesign was approved), then make everything a bit
faster. Direct calls stay off while a Light Trail records.

## Result

fib went from 2x behind V8 JIT to ahead of it, through a new tier called Focus.
loops and strings are level with V8 JIT, and props is about 14% behind V8's median
time (but inside V8's own spread). Overall PRISM scores 9.9 against V8 JIT's 9.7.

## Timings

Whole process, best of 7 fresh processes, median of 6 such runs, in ms.
V8 times are `node file.js` and `node --jitless file.js` minus the best time of an
empty script. Score: the fastest gets 10, minus 2 per doubling.

| Script  | PRISM before | PRISM now | V8 JIT | V8 jitless | PRISM score | V8 JIT score | jitless score |
|---------|-------------:|----------:|-------:|-----------:|------------:|-------------:|--------------:|
| fib     |         20.6 |       8.8 |   11.6 |       80.5 |        10.0 |          9.2 |           3.6 |
| loops   |         12.1 |      12.2 |   13.6 |      273.8 |        10.0 |          9.7 |           1.0 |
| props   |         10.6 |       9.7 |    8.5 |      130.4 |         9.6 |         10.0 |           2.1 |
| strings |         40.9 |      38.0 |   39.2 |       42.0 |        10.0 |          9.9 |           9.7 |
| overall (geometric mean) | | | | | **9.9** | **9.7** | **2.95** |

"Before" is the speed-3 tip, where the overall scores were PRISM 9.19, V8 JIT 10.0,
jitless 2.85.

Spread over the 6 runs: PRISM fib 8.7–9.2, loops 11.7–14.1, props 9.6–9.8,
strings 36.2–39.5; V8 JIT fib 10.0–13.4, loops 11.6–17.8, props 8.3–13.7,
strings 35.8–48.4. V8 is noisy because node's start-up time is subtracted.

Callgrind instructions (speed-3 tip → now):

| Input                  | Before | After |
|------------------------|-------:|------:|
| fib(25)                |  21.2M |  6.6M |
| loops, 100 outer turns |  18.2M | 16.3M |
| props, 200 rounds      |  15.5M | 14.5M |
| strings                |   312M |  276M |

Light Trail recording (`--trail FILE`) against a normal run: fib 9.1 → 98.8 ms,
loops 12.0 → 12.2, props 9.5 → 9.9, strings 36.5 → 39.2. Replay matched for all
four. fib is still slow while recording because Focus and direct calls are both off
then, as the rules require.

## Kept

- Focus, a new tier for number-only functions (fib25 −69% instructions, 20.6 → 8.8 ms).
  Doubles live on the machine stack, arguments and the result travel in xmm
  registers, self calls are plain `call` instructions, and other Focus functions are
  called by address. Any surprise (a non-number, too deep, out of fuel, a changed
  global) gives up and lets Glow redo the call exactly, so output, fuel and stack
  depth match Glow. It only runs when no trail is recording.
- Cheaper loop turns in register loops: the fuel check moved onto the backward jump
  itself, with one undo on exit (loops100 −10.8% instructions).
- Whole-number indexes in register loops: an index written only by whole-number
  steps is checked once at loop entry, and array reads skip the per-read fraction
  check (props200 −5.2%).
- String joins skip `to_primitive` when neither side is an object (strings −8.8%).
- `indexOf` filters 16 places at a time on the first two code units of the needle
  (strings −3.1%).

## Reverted

- `indexOf` with 64-place blocks instead of 16: slower than 16.

## Sabotage checks caught

- Focus, 14 of 14: call fuel, depth budget, loop fuel, `for(;;)` fuel, changed
  global function, `<` condition, `>` operand order, `++` step, number constants,
  argument check, stack room, fuel on give-up, warm-up gate, trail gate.
- Loop turns, 3 of 3: fuel decrement, undo on exit, wrong subtract.
- Whole-number indexes, 2 of 2: entry check, which writes count as whole.
  Not caught: treating `Inc` with a different source as whole. No code that reaches
  a register loop makes that instruction today (it only follows `Plus`, which
  register loops reject), so it cannot change output.
- Strings, 3 of 3: primitive skip, block search, last place. A fourth sabotage
  (block end off by one) only made the search hang, so it was not counted.

New tests: `tests/focus.rs` (Focus against Glow on output, fuel, depth, changed
globals and trails), a short-loop fuel test, non-whole index cases and
`whole_number_indexes_stay_exact` in `tests/ray.rs`, and an `indexOf` line at block
edges in the corpus.

## Checks for every commit

`cargo fmt --all`, clippy on Linux, `cargo test`, fuzz with 20,000 programs and
test262 (3,369 passed, the floor) all passed locally. Windows clippy and the full
workspace tests run in GitHub CI.

## Size

prism-js grew from 10,569 to 11,159 lines. Almost all of it is Focus (about 520
lines), which more than halved fib.

## What to try next

- Light Trail: allow Focus and direct calls while recording by logging calls in
  the trail. Needs a rule change.
- props: it is the only script still behind V8 JIT's median. The array read in its
  inner loop still reloads the elements pointer each turn.
- Short strings stored inline in the value instead of on the heap (the garbage
  collector is 8% of strings).

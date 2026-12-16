# PRISM JS speed pass 5: props (Dec 16)

Branch `prism-js-speed-5`, stacked on `prism-js-speed-4`.
Asked for: make props better. It was about 14% behind V8 JIT after pass 4.
Direct calls stay off while a Light Trail records.

## Result

props went from 9.7 to 7.9 ms and is now ahead of V8 JIT's median. PRISM is the
fastest of the three on all four scripts in this run, and no script got slower.

## Timings

Whole process, best of 7 fresh processes, median of 6 such runs, in ms.
V8 times are `node file.js` and `node --jitless file.js` minus the best time of an
empty script. Score: the fastest gets 10, minus 2 per doubling.

| Script  | PRISM before | PRISM now | V8 JIT | V8 jitless | PRISM score | V8 JIT score | jitless score |
|---------|-------------:|----------:|-------:|-----------:|------------:|-------------:|--------------:|
| fib     |          8.8 |       8.8 |   10.6 |       77.6 |        10.0 |          9.5 |           3.7 |
| loops   |         12.2 |      11.8 |   11.9 |      269.1 |        10.0 |         10.0 |           1.0 |
| props   |          9.7 |       7.9 |    9.6 |      130.3 |        10.0 |          9.5 |           1.9 |
| strings |         38.0 |      37.9 |   38.5 |       41.5 |        10.0 |         10.0 |           9.7 |
| overall (geometric mean) | | | | | **10.0** | **9.71** | **2.86** |

"Before" is the speed-4 tip (PRISM 9.9, V8 JIT 9.7 overall in that run).

Spread over the 6 runs: PRISM props 7.8–8.1; V8 JIT props 5.3–10.3, loops 8.9–14.7,
fib 7.5–12.9, strings 35.6–40.5. V8's numbers are noisy because node's start-up
time is subtracted, so props being ahead of V8's median is not certain on every
run. PRISM's own times include its whole process start (about 1.4 ms for an empty
script), which V8's do not.

Callgrind instructions (speed-4 tip → now):

| Input                  | Before | After |
|------------------------|-------:|------:|
| fib(25)                |   6.6M |  6.6M |
| loops, 100 outer turns |  16.3M | 15.3M |
| props, 200 rounds      |  14.5M | 13.2M |
| strings                |   276M |  276M |

## Kept

- A loop turn takes its fuel and jumps back with one conditional jump instead of
  two jumps (loops −6.1% instructions, props −1.4%).
- No NaN fix on a property write whose number was read from memory or made from
  one by adding or taking away a finite constant: neither can make a NaN in the
  processor's form (props −2.8% instructions, 9.6 → 8.6 ms).
- Number fields go straight between memory and xmm registers: the field is
  checked in memory (`cmp r8, [field]`) and loaded with `movsd`, and a plain
  number is stored with `movsd` (props −5.7% instructions, 8.4 → 7.7 ms).

## Not kept

- Skipping the frame writes of the array length and of the element read each turn
  (they are needed only when the loop leaves to Glow). A rough version that just
  dropped them was at most 2% faster, under the 3% bar, so the real version was
  not built.

## Sabotage checks

- Loop turn, 1 of 2 caught: the wrong jump condition. Not caught: never jumping
  back, which only sends every turn to Glow; output stays the same and only speed
  drops.
- Plain numbers, 8 of 8 caught: finite constant check, multiply and divide,
  adding two plain numbers, a value read back from a write, copies, landings,
  increments, and always skipping the fix. The rule for `IncJmpLt` cannot be
  broken in a way a test can see: it only adds 1 after a `<` test passed, so the
  number was never NaN.
- Direct field loads and stores, 5 of 5 caught: no number check, a check that lets
  `undefined` through (a new test case), wrong field on load, wrong field on store,
  and plain stores used for any number.

New tests: `register_loops_store_one_nan_after_plain_math` and a field that becomes
`undefined` in `register_loops_over_properties_stay_exact` (both in `tests/ray.rs`).

## Checks for every commit

`cargo fmt --all`, clippy on Linux, `cargo test`, fuzz with 20,000 programs and
test262 (3,369 passed, the floor) all passed locally. Windows clippy and the full
workspace tests run in GitHub CI.

## Size

prism-js grew from 11,159 to 11,204 lines.

## What to try next

- Keep whole-number loop indexes in a general register instead of an xmm register,
  so array reads skip the double-to-integer conversion.
- Load number array elements straight into xmm registers, as fields now are.
- Light Trail: allow Focus and direct calls while recording. Needs a rule change.

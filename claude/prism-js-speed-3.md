# PRISM JS speed pass 3 (Dec 15)

Branch `prism-js-speed-3`, made from `prism-js-merged` (ed4c94d).
Goal: PRISM JS within 10% of V8 JIT on every benchmark script (score 9.7+).

## Result

The pass stopped on the redesign rule. props, loops and strings are now close to
V8 JIT, but fib is still about twice as slow. Closing that gap needs a cheaper
calling convention (no frame records, arguments and return in registers) or a new
tier, and both are redesigns that need approval.

## Timings

Whole process, best of 7 fresh processes, median of 6 such runs, in ms.
V8 times are `node file.js` and `node --jitless file.js` minus the best time of an
empty script. Score: the fastest gets 10, minus 2 per doubling.

| Script  | PRISM | V8 JIT | V8 jitless | PRISM score | V8 JIT score | jitless score |
|---------|------:|-------:|-----------:|------------:|-------------:|--------------:|
| fib     |  20.6 |    9.5 |       79.1 |         7.8 |         10.0 |           3.9 |
| loops   |  12.1 |   11.3 |      271.9 |         9.8 |         10.0 |           0.8 |
| props   |  10.6 |    8.8 |      134.3 |         9.5 |         10.0 |           2.1 |
| strings |  40.9 |   39.3 |       42.3 |         9.9 |         10.0 |           9.8 |
| overall (geometric mean) | | | | **9.19** | **10.0** | **2.85** |

At ed4c94d the overall scores were PRISM 8.52, V8 JIT 9.79, jitless 3.19
(fib 20.1, loops 12.3, props 27.5, strings 57.9 ms for PRISM).

V8's numbers are noisy because node's start-up time is subtracted. Over the 6 runs
they ranged: fib 8.4–12.9, loops 9.5–14.5, props 6.7–19.0, strings 37.5–43.4 ms.
So loops and strings are within the noise of V8, and props is close to it.

Callgrind instructions (ed4c94d → now):

| Input          | Before | After |
|----------------|-------:|------:|
| fib(25)        |  27.8M | 21.2M |
| loops, 100 outer turns | 18.2M | 18.2M |
| props, 200 rounds | 47.8M | 15.5M |
| strings        |   514M |  312M |

Light Trail recording (`--trail`) against a normal run: fib 20.2 → 97.6 ms,
loops 11.9 → 12.4, props 10.6 → 10.9, strings 39.0 → 40.0. Three of four are
within 10%. fib is slow because direct calls are off while recording, as the rules
require, so it cannot get within 10% without changing that rule.

## Kept

- Register loops over property reads, writes and array reads (props 27.5 → 13.3 ms).
- Early settle of a function's colors once all its code has run (props200 −40%, fib25 −20% instructions).
- Call path trims: known numbers carried into forward-only landings, return value in a register, fuel spent in place (fib25 −3.8%).
- Strings: short joins built on the stack, whole numbers printed without allocation, faster `indexOf`, no teardown at exit (−39% instructions, 58.5 → 39.4 ms).
- props loop tightening: length kept in a register, object reloads skipped, direct exits, hole check folded into the object check, a written field kept for the next read (−12.6% instructions, −8% time).
- CI fix: test helper for Ray runs, Mesa and fonts installed on the Linux runner.

## Reverted

- A flat warm-up of 1,000 instead of 10,000: props got slower because the inline caches were still empty when Ray compiled.
- Skipping NaN canonicalisation after adding or subtracting a finite constant: fib25 only −2.3%, under the 3% bar.
- Full lazy frames were not built: the best case measured was −13.6% instructions and −8% time on fib, far short of the gap, for a lot of extra code.

## Sabotage checks caught

- Register loops over properties, 12 of 12: slot offset, NaN canonical on store, NaN canonical on flush, missing flush write-back, shape check removed, hole check, bounds check, slots not reset at a landing, number check on load, live-in check, not-an-array check, slot filter on write.
- Early settle, 2 of 2: always false, always true.
- Call path trims, 4 of 4: fuel refund, return register store, forward landing, backward landing.
- Strings, 5 of 5: minus sign, fraction check, joined length, `indexOf` tail compare, empty `indexOf`.
- props tightening, 8 of 9: length register kept, length not stored, redo pc, landing after an element read, hole check always skipped, kept field off, kept field on another object, kept field not cleared.
- Not caught: always skipping the object reload. It cannot change output, because the tag check then fails and Glow redoes the step; only speed drops.

## Checks for every commit

`cargo fmt --all`, clippy on Linux, `cargo test`, fuzz with 20,000 programs and
test262 (3,369 passed, the floor) all passed locally. Windows clippy and the full
workspace tests ran in GitHub CI, because the Windows target and crates.io cannot
be reached from the build machine.

## Size

prism-js grew from about 10,150 to 10,569 lines. Most of it is the register loops
over properties, which more than halved props.

## What to try next

- fib: a register calling convention for small known callees (no frame record, arguments and return in xmm registers). Needs approval.
- Light Trail: allow direct calls while recording by logging them in the trail. Needs a rule change.
- Lazy frames together with an out-of-line slow call path.
- The NaN-skip trim combined with other small trims, measured as one idea.
- Short strings stored inline in the value instead of on the heap.
- An integer index register in loops that read arrays.

The plan docs named in the request (`claude/prism-js-ray-layer2-dec14.md`,
`claude/prism-js-plan-dec14.md`, `claude/prism-js-speed-dec14.md`) were not in the
repository, so this pass worked from `book/src/ray-blocks.md`.

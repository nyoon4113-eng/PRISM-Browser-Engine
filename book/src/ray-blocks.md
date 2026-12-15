# Ray blocks: the second light level

Glow reads one instruction at a time. Each one costs a few dozen CPU
instructions just to be read and dispatched. Ray blocks remove that cost
for hot loops by turning their bytecode into real x86-64 machine code.

## When Ray starts

Every function first runs in Glow while Rainbow typing watches it. After
10,000 calls and loop turns its colors have settled. The next time Glow
reaches the top of a loop in that function, it builds Ray code for the
whole function, once.

Ray only offers a loop if it knows every instruction in it. Today that is
moves, constants, `+ - * /`, `++`, `--`, jumps and number comparisons, so
number loops qualify. A loop that reads properties stays in Glow for now.

## How Ray stays exactly right

Ray code works on Glow's own registers. Values are still NaN-boxed, so a
register holds a number when its bits are below the first tag. Before
every piece of math, Ray checks that its inputs are numbers. If one is
not, Ray leaves at that instruction *before changing anything* and tells
Glow where to continue. Glow then runs that instruction the slow way.

Ray also spends one unit of fuel per loop turn, exactly like Glow. So a
script that runs out of time stops at the same place, and a Light Trail
replays the same with or without Ray.

This is the same idea as V8's Sparkplug (one quick pass from bytecode to
machine code) with a little of Maglev (betting on the types that were
seen), and Glow plays the part of V8's interpreter for anything Ray does
not know.

## How much faster

On the `loops` benchmark (10 million turns of `total += i * 10000 + j`),
Glow takes about 150 ms and Ray about 42 ms. The CPU runs 3.6 times fewer
instructions.

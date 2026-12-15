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
moves, constants, `+ - * /`, `++`, `--`, jumps, number comparisons, and
property reads and writes (`p.x`, `p.x = v`, `arr[i]`, `arr.length`).

Property access checks the same inline cache Glow uses, but in machine
code. The heap keeps a small table with a fixed layout: for every object,
its shape and where its property values are (V8 keeps the same two facts
at fixed places in every object). Ray code reads the object's entry,
compares the shape with the one the cache remembers, and then reads or
writes the value directly: about a dozen CPU instructions. If the shape
is different, a small Rust helper tries the full cache, and if that
misses too, Glow does the whole lookup and fills the cache.

The same table also gives every array's elements and length, so
`arr[i]` and `arr.length` are read by Ray code directly, and globals a
function has already found are read straight from the global object.

## Calls

A function Ray knows completely (with no `try`) can also start in Ray.
When Ray code calls such a function, it sets up the new frame exactly as
Glow does (the same fuel, Light Trail events, stack trace and limits) and
jumps straight into the callee's Ray code. If the callee meets something
Ray does not know, Glow finishes that one call. A throw travels back out
through the Ray calls to whichever Glow frame catches it.

Ray code keeps pointers into the registers, so the registers are set
aside once, for the deepest allowed stack, and never move. The frames
are set aside once too, with a fixed layout.

Each call site also remembers the last function it called, like V8's
call inline caches. The next call to the same function is made by Ray
code alone: one compare checks the cache, then the machine code checks
fuel, memory and depth, writes the frame and registers itself, and
jumps into the callee's Ray code. Anything unusual (a different
function, a Light Trail recording calls, no fuel left) takes the careful
path through Rust instead, which also fills the cache.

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
instructions. On the `properties` benchmark (reading and writing fields of
1,000 objects, 2,000 times), Glow takes about 138 ms and Ray about 36 ms.
On `fib(30)` (1.3 million calls), Glow takes about 101 ms and Ray about
29 ms, because Ray makes the calls itself.

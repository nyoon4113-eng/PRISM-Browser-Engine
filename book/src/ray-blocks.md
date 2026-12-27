# Ray blocks: the second light level

Glow reads one instruction at a time. Each one costs a few dozen CPU
instructions just to be read and dispatched. Ray blocks remove that cost
for hot loops by turning their bytecode into real x86-64 machine code.

Ray runs on x86-64 Windows and Linux. Both use the same machine code:
Ray code always passes values the System V way (Linux's convention), and
Rust calls into it and back out through `extern "sysv64"` functions, so
on Windows the compiler saves the registers Windows expects to keep. Only
getting runnable memory differs: `mmap` on Linux, `VirtualAlloc` on
Windows. On other systems Glow runs everything.

## When Ray starts

Every function first runs in Glow while Rainbow typing watches it. After
1,000 calls and loop turns its colors have settled. A function settles
sooner, after any multiple of 100, once every instruction in it that
records colors has run at least once: everything it does has been seen,
so waiting longer would only keep it in the slower Glow. The next time Glow
reaches the top of a loop in that function, it builds Ray code for the
whole function, once.

Ray knows every instruction. Moves, constants, arithmetic, jumps,
comparisons, calls, and property reads and writes (`p.x`, `p.x = v`,
`arr[i]`, `arr.length`) have machine code of their own. The others call the
Rust function that Glow would run, which still saves reading and choosing
the instruction.

Property access checks the same inline cache Glow uses, but in machine
code. The heap keeps a small table with a fixed layout: for every object,
its shape and where its property values are (V8 keeps the same two facts
at fixed places in every object). Ray code reads the object's entry,
compares the shape with the one the cache remembers, and then reads or
writes the value directly: about a dozen CPU instructions. If the shape
is different, a small Rust helper tries the full cache, and if that
misses too, the whole lookup runs and fills the cache. The cache also
remembers properties that come from a prototype, getters, properties that a
constructor adds one after the other, and names that nobody has. Where one
instruction sees many shapes, a table that all of them share answers
instead.

The same table gives every array's elements and length, so
`arr[i]` and `arr.length` are read by Ray code directly, and globals a
function has already found are read straight from the global object.

## Calls

Any function that has settled can also start in Ray, one with a `try` too.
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

## What Ray remembers

Glow checks every value every time it uses one. Ray is allowed to remember,
the way V8's Maglev compiler does, as long as it forgets at the right moments:

- **Checked numbers.** Once a register has been checked and holds a number,
  Ray reads it again without checking, until an instruction writes to that
  register or a jump can land (code from somewhere else may arrive with
  anything in it). Number constants are written straight into the machine
  code.
- **Checked shapes.** When the same object is read several times in a row
  (`p.x`, `p.y`, `p.hits`), only the first read checks its shape. If that
  check fails, Ray hands the rest back to Glow instead of calling a helper,
  so after it the shape is certain. Calls, helpers and landing jumps make Ray
  forget.

## Register loops

A loop of plain number math (only `+ - * /`, moves, number constants and
compares) is compiled with its variables in the processor's xmm registers
instead of memory. Every way into the loop loads and checks them once; inside,
`total += x` is a single `addsd` instruction with no checks. Every way out
(the end of the loop, a `break`, running out of fuel) first writes them back,
so Glow always finds memory exactly as it would have left it. The fuel counter
lives in a register too. This is what V8's optimizing compilers call register
allocation, kept to the simplest case.

Register loops may also read and write object fields and array elements,
as long as the inline caches already know where each field lives. A register
read as an object stays in memory; every other register lives in an xmm
register. An object's shape is checked once per straight stretch of code,
and its values pointer then stays in a register, so `p.x + p.y` checks the
shape once and reads two slots. The array the loop walks is checked once on
the way in: its elements pointer and length stay in registers, so
`points.length` costs nothing and `points[i]` is a bounds check and one
load. Anything unexpected (another shape, a hole, an index that is not a
whole number, a field that is not a number) leaves to Glow at that
instruction, after writing every register back.

A few small habits keep the loop short. A value just stored to memory is
still in a processor register, so the next instruction uses it from there.
`const p = points[i]` skips its own hole check when `p.x` comes right after:
a hole is no object, so the shape check catches it and sends Glow back to the
element read. A field written and then read again in the same stretch
(`p.hits += 1; ... - p.hits`) is read from a spare register, not memory.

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
1,000 objects, 2,000 times), Glow takes about 138 ms and Ray about 10.5 ms
(about 28 ms before property loops became register loops).
On `fib(30)` (1.3 million calls), Glow takes about 101 ms and Ray about
29 ms, because Ray makes the calls itself.

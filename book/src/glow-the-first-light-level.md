# Glow, the first light level

Glow is the first part of PRISM JS that runs real code. It is a small interpreter that lives in the `prism-js` crate. It starts at once, runs code that has never run before, and is the whole engine when no compiled code is allowed. Glow also sets the right answer: every later light level (Ray blocks, Focus) must give exactly the same result as Glow.

This chapter walks through how Glow turns a script into results, how it records type colors, and how its Light Trail makes every run repeatable.

## From text to bytecode

A script goes through three steps before it runs:

1. **The lexer** cuts the text into tokens: numbers, names, strings, `{`, `+=` and so on. It keeps the line and column of each token, so errors can point at the right place.
2. **The parser** builds a small tree (the AST) from the tokens. A mistake such as `let = 5` stops here with a `SyntaxError` and its line and column.
3. **The compiler** walks the tree and writes **bytecode**: a list of small instructions, one function at a time. Each function gets its own constant pool for numbers, names and inner functions.

Glow's bytecode uses **registers**, not a stack. A register is a numbered slot in the function's frame, written `r0`, `r1` and so on. `Add r1, r1, r2` means "add r1 and r2 and put the answer in r1". Register code needs fewer instructions than stack code, and each instruction says exactly where its inputs and output live. That makes it easier for students to read, and easier for Ray blocks to compile later.

## One table describes every instruction

Every instruction is written down **once**, in one table in `ops.rs`. Here is the row for `Add`:

```rust
/// `dst = a + b` (numbers add, strings join).
Add(dst: reg, a: reg, b: reg, f: fb) Two { arith!(vm, st, dst, a, b, f, |x, y| Value::num(x + y), add_slow) }
```

The row gives the name, the operands and their kinds, how many type colors the instruction records (`Two`, one for each side), and what it does. A macro reads the table and builds three things from it:

- the list of opcodes,
- the description the compiler and disassembler use, and
- Glow's main loop, which reads one opcode, decodes its operands and runs its body.

Nothing about `Add` is written anywhere else. When Ray blocks arrive, they will be generated from the same table, so Glow and Ray cannot disagree about what `Add` means.

## Values in 64 bits

Every JavaScript value in Glow fits in 64 bits. A number is stored as a normal 64-bit float. Everything else hides inside the float's "not a number" space: when the top bits form a special pattern, the rest of the bits hold a tag (boolean, null, undefined, string, object) and a payload. This trick is called **NaN-boxing**. It means a register is always 8 bytes, and checking "is this a number?" is one comparison.

Objects, arrays, strings and closures live in a **heap**, an arena of cells. A simple mark-and-sweep collector frees cells that nothing can reach anymore. Objects use **shapes**: objects that got the same properties in the same order share one shape, and the shape tells where each property sits. Two points `{x, y}` share a shape, so the engine knows `x` is in place 0 for both.

## Rainbow typing: the colors of a run

JavaScript does not say what type a value has, but a running program soon shows it. Every instruction that can see different types (math, comparisons, property access, calls) has a small **feedback slot**. When the instruction runs, Glow adds the **colors** it saw to the slot:

| Color | Meaning |
|---|---|
| `int` | a small whole number (fits in 32 bits) |
| `num` | any other number |
| `str` | a string |
| `bool` | `true` or `false` |
| `nullish` | `null` or `undefined` |
| `obj` | an object (with its shape) |
| `arr` | an array |
| `fn` | a function |

Each color is one bit, so a slot's colors fit in one byte per value. Glow only does extra work when a slot sees a color for the first time, so the common case is one bit test. Your program can read the colors through `Engine::slot_feedback`.

Here is a small script:

```js
function count(n) {
  let total = 0;
  for (let i = 0; i < n; i++) total += i;
  return total;
}
console.log(count(10), count(2.5));
```

Running it with `cargo run -p prism-js -- --bytecode count.js` prints `45 3` and then the bytecode with the colors each instruction saw:

```text
function count (id 1, line 1): 1 params, 3 registers
     0  LoadInt       r1, 0
     3  LoadInt       r2, 0
     6  Jmp           -> 22
    11  Add           r1, r1, r2            ; int, int
    17  Inc           r2, r2                ; int
    22  JmpLt         r2, r0, -> 11         ; int, int|num
    31  Ret           r1
    33  LoadUndef     r2
    35  Ret           r2
```

How to read it:

- The first column is the byte offset of the instruction. Jumps point at these offsets.
- `n` is in `r0`, `total` in `r1` and `i` in `r2`.
- The loop test is at the bottom (offset 22), so each round runs one jump fewer.
- `Add` only ever saw two small whole numbers: `int, int`.
- `JmpLt` compares `i` with `n` and jumps back when `i < n`. Comparing and jumping in one instruction saves a register and a trip round the main loop. The first call passed `10` (an `int`) and the second passed `2.5` (a `num`), so the right side shows both colors: `int|num`.

This is the information Ray blocks will use. A block for `JmpLt` that has only seen `int, int` can be compiled as one machine compare. When `2.5` shows up, Ray adds a second version for `int, num` beside the first, instead of throwing the first away.

Recording colors is not free. On the benchmark scripts, Glow with colors on is roughly 10% to 20% slower than with colors off (almost nothing on string work). That price is measured on every change, and it is the cost Ray blocks will pay back.

## Light Trail: runs you can replay

Glow has no hidden clocks. `Math.random` uses a seed, and nothing depends on the time of day. So the same script with the same seed always does exactly the same thing. **Light Trail** uses this to record a compact story of a run:

| Event | When it is recorded |
|---|---|
| Enter | a function starts (with its light level and lane) |
| Leave | a function returns or throws |
| Colors | a feedback slot sees a new color |
| Step | an instruction is about to run (full mode only) |

There are three settings:

- **Off:** nothing is recorded. The only cost is one branch.
- **Summary:** functions entered and left, and new colors.
- **Full:** everything in summary, plus every instruction.

Events are written as small variable-length numbers, so a trail stays short. The script above gives a summary trail of 58 bytes.

```text
cargo run -p prism-js -- --trail count.trail count.js
cargo run -p prism-js -- --replay count.trail count.js
replay matches: same output and the same 58 trail bytes
```

Replaying runs the script again with the saved seed and checks two things: the output is the same, and the new trail is the same byte for byte. PRISM's tests do this for 100,000 random programs. Later, the visualizer will let students scrub through a trail like a video, watching functions start and end and colors appear.

## The Refraction hook

Some JavaScript reads layout: `el.offsetHeight`, `el.getBoundingClientRect()` and similar. Glow sends every one of these through a single function in the host interface:

```rust
fn refract(&mut self, node: NodeId, q: Layout) -> Rect;
```

It gets the node and the question, and nothing else. Today the tests answer it with a fake host. Later, PRISM will answer it by laying out only the boxes the answer depends on. (This hook is not the same thing as Refraction, the WebAssembly fast lane, described later in the book. The two names should be told apart before the hook grows up.)

## How Glow stays fast

An interpreter spends most of its time in its main loop, so Glow keeps each trip round it short:

- **The bytecode is checked once.** When a function is compiled, `ops::check` walks its code and proves that every register is inside the frame, every jump lands on the start of an instruction, and the code cannot run off its end. After that, Glow reads instructions and registers without bounds checks. These are the only `unsafe` reads in the loop, and each one says in a comment why the check makes it sound.
- **Compare and jump are one instruction.** `if (a < b)` and loop tests compile to `JmpLt`, `JmpNotLe` and their friends, not a compare followed by a jump.
- **Property and global lookups are cached.** Each `GetProp` and `SetProp` remembers the last shape it saw and where the property sat in it. When the next object has the same shape, Glow reads the property straight from that place. Globals get the same shortcut. This is an **inline cache**. It never changes an answer: when the shape is different, Glow takes the slow path and looks the property up properly.
- **Slow paths are kept out of the way.** Rare work, such as turning an object into a number, lives in separate functions, so the common case stays small.

The benchmark compares Glow with Boa, QuickJS and V8. V8 runs twice: with `--jitless`, which uses only its Ignition interpreter and is the fair match for Glow, and with its compilers on. Glow beats Boa. Against V8 without its JIT, Glow is ahead on string work and takes roughly twice as long on calls, loops and property access, so there is still room to grow. V8 with its JIT is several times faster on calls, loops and property access, as expected: an interpreter cannot match compiled machine code there. That gap is the job of Ray blocks and Focus.

## What Glow leaves out for now

This first part covers a core subset of JavaScript: variables with block scope, operators, loops, functions and closures, objects and arrays, template strings, and `try`/`catch`/`finally`. Classes, `async`, generators, regular expressions and modules all come in later parts.

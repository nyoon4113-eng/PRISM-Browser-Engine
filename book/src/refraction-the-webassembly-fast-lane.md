# Refraction, the WebAssembly fast lane

Refraction gives WebAssembly, the web's second code format, its own fast lane, reusing the same compiling machinery as Ray.

**What WebAssembly is.** Besides JavaScript, browsers run WebAssembly: compact, pre-compiled code made from languages like C++ and Rust. The web's heaviest apps use it: games, photo and video editors, design tools, 3D maps. Because it already arrives typed and structured, it can be compiled much faster and more safely than JavaScript.

![Refraction · the WebAssembly lane](images/fig-11.png)

*Refraction · the WebAssembly lane*

**How I will build it**

1. **Read and check.** The open-source `wasmparser` library reads each module and confirms it is valid and safe to run.
2. **Stamp machine code at once.** Every function is a beam, and Ray's copy-and-patch templates turn all of them into machine code across every core in moments. In research, a copy-and-patch WebAssembly compiler produced code 4.9x to 6.5x faster than Liftoff, Chrome's own baseline compiler ([Xu and Kjolstad, 2021](https://arxiv.org/abs/2011.13127)).
3. **Boost the hot loops.** Laser, or the open-source Cranelift code generator used by the Wasmtime engine, recompiles the hottest code for top speed.
4. **Same sandbox.** WebAssembly runs in the same locked-down content process as JavaScript, with the same memory limits.

**Why it is worth it:** most of the machinery already exists in Ray, so Refraction adds big speed for the heaviest web apps for little extra code.

**What I will use:** `wasmparser`, Ray's templates, optionally Cranelift. **Size:** about 3,000 lines, built in Stage 4 alongside Ray. **Done when** standard WebAssembly test modules pass and compile faster than with a basic interpreter, measured.

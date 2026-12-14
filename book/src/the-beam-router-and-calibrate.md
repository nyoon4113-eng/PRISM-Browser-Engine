# The Beam Router and Calibrate

The Beam Router is PRISM's brain: every piece of work in the engine passes through it, and it decides where that work runs, or whether it runs at all.

**What a beam is.** A beam is one small job, such as styling 200 elements or drawing one square of the screen. Each beam carries a label saying what stage it belongs to, how urgent it is, which other beams must finish first, and how long it is expected to take.

**How the router decides.** For every beam, it asks five questions in order, cheapest answer first:

![Beam Router · five choices, cheapest first](images/fig-04.png)

*Beam Router · five choices, cheapest first*

The order matters. Skipping costs nothing, so it is checked first. Splitting a job that is too small wastes more time on coordination than it saves, so tiny beams are merged. Only real, worthwhile work reaches a core or the GPU.

**How I will build it**

1. **One thread per core.** A work-stealing pool: when a core runs out of work, it takes waiting beams from a busier core, so no core sits idle.
2. **Four queues by urgency:** visible now, visible soon, background, junk. Visible work always goes first.
3. **Windows-aware.** Work you are waiting for runs on fast P-cores; background work is marked with Windows' EcoQoS setting so Windows places it on power-saving E-cores.
4. **Learns costs.** Each beam kind starts with a guessed cost; real run times correct the guess, so routing improves with use.

**What I will use:** Rust, the `crossbeam` library for the work-stealing queues, and Windows' thread priority and power APIs. **Size:** about 1,500 lines. **Done when** styling 10,000 test elements runs faster as beams than on one thread, and tiny jobs are merged instead of split.

### Four ways to run a job

Splitting work across cores only pays when the job is big enough to cover the cost of waking the cores and waiting for the last one. So for each job (one level of the page being styled, or one layout pass) the router picks one of four ways to run it:

| Way | What happens | Good for |
| --- | --- | --- |
| One thread | The job runs right where it was asked for | Small jobs, and work that does not split well |
| SIMD | One thread, working on several numbers per instruction | Work done the same way on many numbers packed side by side |
| Beams | The job is split across every core | Big jobs |
| SIMD in beams | Split across cores, each using SIMD | Big jobs of packed numbers |

The router times every job it runs and keeps, for each kind of job and each way, a straight line: time = a fixed cost + a cost per item. The fixed cost of beams is the price of waking the cores; the cost per item is the work. To pick, it reads the expected time off each line for the job's size and takes the smallest. Until a way has been timed, its time is a guess from the others, and the first jobs big enough to matter take turns running each way twice: the first run of a way is a warm-up (cold caches, sleeping threads) and only the second is kept, so the guesses are soon replaced by timings. Every 32nd job tries the runner-up when it was close or has not been timed twice yet, so a way that got faster is noticed. A job of one item always runs on one thread, and the subtrees of a layout pass that runs as beams always run as beams, so the pass's own timing stays fair.

Newer timings count more than older ones, so the lines follow the machine as it changes: plugged in or not, hot or cool, other programs busy or not.

### Calibrate: PRISM tunes itself to your laptop

Every laptop is different, so fixed settings that are fast on one machine are slow on another. Calibrate measures the laptop PRISM runs on and adjusts the router to match it.

![Calibrate loop · runs while plugged in and idle](images/fig-05.png)

*Calibrate loop · runs while plugged in and idle*

1. **Waits** until the laptop is plugged in and idle, and stops the moment you touch the mouse or keyboard.
2. **Runs** a fixed set of saved test pages. No internet and no browsing history are used.
3. **Times** every kind of beam on P-cores, E-cores and the GPU.
4. **Adjusts** split sizes, merge sizes, the point where the GPU beats the CPU, and how much memory guessing may use.
5. **Keeps only real gains:** if the new settings are not faster, they are rolled back. Settings live in one small local file.
6. **Times each way to run each job:** every kind of job runs on one thread, as beams, and (where it has a SIMD form) with SIMD, and the router's timings are saved in a second small file. Each time Calibrate runs it adds to them, newer timings counting more, and every new style or layout engine starts from them, so it picks the right way from its first job instead of trying each way first.

**What I will use:** the router's cost model, Windows' power and idle-time APIs, and the Beam Visualizer to show before and after. **Size:** about 800 lines, built at the end of Stage 2.

# What PRISM is

Every browser has an engine: the part that reads a website's code and turns it into the picture on your screen. Almost every browser in the world uses one of three engines, built by Google, Mozilla and Apple. PRISM is a fourth, built from a different idea.

**The idea comes from light.** A prism takes one beam of white light and splits it into many colours, each travelling its own path. PRISM does the same with a web page:

1. **One page enters.** Its HTML, CSS and scripts arrive from the internet.
2. **It splits into beams.** Every job (reading the HTML, working out styles, placing boxes, drawing, running scripts) is cut into small tasks called beams.
3. **Beams run in parallel.** Each beam goes to the place it fits best: a fast core, a power-saving core, or the GPU.
4. **One result comes out.** The finished pieces recombine into the page you see.

![the PRISM idea · split, run, recombine](images/fig-01.png)

*the PRISM idea · split, run, recombine*

Today's engines do most of this work in one long line on a single core, forget most of what they learned when you close a tab, and are far too large for any one person to read. I am designing PRISM to use the whole computer, to remember, and to stay small enough that a student can read it from start to finish.

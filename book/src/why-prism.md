# Why I'm building PRISM

I'm building PRISM because the web now runs on very few engines, and almost nobody can see inside them.

**The web has fewer engines than ever.** Mozilla counts five major browser engines in 2013 and only three left in 2026: Apple's WebKit, Google's Blink and Mozilla's Gecko ([Mozilla](https://blog.mozilla.org/netpolicy/2026/03/23/competition-innovation-and-the-future-of-the-web/)). One analysis estimates that about 79% of the world's page views are drawn by Google's Chromium engine, because Edge, Opera, Samsung Internet and Brave are all built on it ([Review42](https://resources.review42.com/browser-usage-statistics/)).

**One engine sets the rules.** When one engine is that common, whatever it ships tends to become the standard, whether other browser makers agree or not ([Flavio Copes](https://flaviocopes.com/ladybird/)). Even Firefox, the main independent engine, is funded largely by search royalties from Google. And in September 2025 a federal court ruled that Google would not have to sell Chrome ([NPR](https://www.npr.org/2025/09/02/nx-s1-5478625/google-chrome-doj-antitrust-ruling)), so the engine landscape is not about to change on its own.

**"But Chromium is open source too."** It is, and that matters. But open is not the same as understandable:

- **Too big to learn from.** Chromium has tens of millions of lines of code; even its own engineers each specialise in one corner.
- **Steered by one company.** Its direction is set mainly by Google, whose business is advertising.
- **Not built to teach.** There is no path for a beginner to follow from the first line to a working page.

**What I want PRISM to be instead: the browser engine you can actually understand.**

- **Small:** under 40,000 lines before JavaScript, so one person can read the whole engine.
- **Explained:** every part comes with a plain-English explanation and a diagram next to its code.
- **Step by step:** each build stage is tagged in the code history, so a learner can start at Stage 1 and build forward.
- **Visible:** the Beam Visualizer shows a web page being built, live, on every core.
- **Real:** not a toy. A working engine that renders real pages and is measured against Chrome.

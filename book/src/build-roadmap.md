# Build roadmap

PRISM is built in six stages, and each stage must be a working Windows program that passes its tests before the next one starts.

![build roadmap · 6 stages](images/fig-13.png)

*build roadmap · 6 stages*

**How each stage is built**

- **Lean code.** No dead code, no copy-paste, data tables instead of walls of code, and a line budget per part enforced by tools on every build.
- **Cloud builds.** Code is written and compiled in the cloud and delivered as a single Windows `.exe` at each milestone, so the 8 GB laptop only has to run it.
- **Gates.** Each part has a test it must pass, from Web Platform Tests to the top 50 websites, before it counts as done.
- **Measured against Chrome.** Every speed or memory claim is measured on the same pages and the same laptop.

The part-by-part plan, with each library, gate and line budget, is in the [PRISM build plan](https://claude.ai/artifact/Q3vcstkQcdUvgvRxXLX46U).

# Risks and honest expectations

The biggest risk is compatibility, not speed: websites are tested on Chrome, and every small difference shows up as a broken page.

| Risk | Why it matters | How PRISM handles it |
| --- | --- | --- |
| Website compatibility | Sites assume Chrome's behaviour | Web Platform Tests and the top 50 sites as gates at every stage |
| Time | A full engine takes years; Ladybird needed four to reach its first alpha in November 2026 ([Phoronix](https://phoronix.com/news/Ladybird-Browser-Alpha)) | Six stages, each one a working program |
| Ideas that do not pay off | Parallel layout or Spectrum may be slower on real pages | Every feature must beat the version without it, or it is cut |
| Memory used by guessing | Earlier parallel-JavaScript research was held back by memory overhead | Memory caps, shallow guesses, saving only changed values, switching off where guesses fail |
| Security | A new browser has not yet been tested by attackers | Rust, sandboxing, site isolation, continuous fuzzing |
| Video DRM | Streaming services choose which browsers they accept | PlayReady through Windows, confirmed licence terms, direct contact with services |
| Small team | New web features arrive later than in Chrome | Build what real sites use most, first |

Every speed figure in this article is a target or a projection to test, never a promise.

# Speed and memory features

The fastest work is work that never happens, so most of PRISM's special features are ways to skip, remember or predict, rather than to compute faster.

The evidence for skipping is strong: on the median web page, 70% of JavaScript functions are never used ([Muzeel, 2021](https://arxiv.org/abs/2106.08948)). Each feature below is built in Stage 6 or earlier and kept only if it beats the version without it on the same pages and laptop.

| Group | Feature | What it does | What it saves |
| --- | --- | --- | --- |
| Skip | Junk beams last | Ads, trackers and invisible elements run last, or not at all | Time to show real content |
| Skip | Lazy by default | Images, video and frames far off-screen load only when you scroll near | Downloads and memory |
| Skip | Script quarantine | Third-party scripts run in their own corner on an E-core and cannot freeze the page | Page freezes |
| Remember | Page memory and pre-read cache | A site visited before is drawn from its saved structure, then only differences are fixed | Repeat-visit load time |
| Remember | Stamp layout | One repeated card (a video tile, a search result) is laid out once and its shape reused | Layout time on feeds |
| Remember | Hot and cold zones | Parts of the page that never change are frozen as finished images | Work on live pages |
| Predict | Prediction | Prepares where a fling scroll will land, the next item on swipe pages, and links you hover | Waiting after a click or scroll |
| Predict | Big things first | Big blocks appear first, detail fills in, like a photo coming into focus | Time to a usable screen |
| Light | Frozen tabs and conveyor belt | Idle tabs become snapshots; memory of items scrolled away is reused | Memory with many tabs |
| Light | Beam dimmer and diet mode | Fewer cores on battery or when hot; heavy effects simplified on weak hardware | Battery and heat |
| Smooth | Frame generation | Extra in-between frames during fast scrolling only | Stutter on weak laptops |

The full list of 24 ideas, with notes on each, lives in the PRISM concept notes in this project.

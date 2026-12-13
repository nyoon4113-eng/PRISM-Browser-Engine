# Style: from CSS to every element's look

Style is the second station of the pipeline. It reads the page's CSS and works out, for every element, the final value of every property: its color, its font size, its margins and so on. Layout and paint read those values later. This chapter explains how the `prism-css` crate does it.

A browser has to answer one question millions of times: *which CSS rules apply to this element, and what do they add up to?* A page can have thousands of rules and thousands of elements, so the answer has to be fast. PRISM uses the same tricks as Firefox's style engine, Stylo, and adds its own: every level of the page is styled at once, as beams.

**How it works**

1. **Tokens first.** The `cssparser` crate cuts CSS text into tokens: words, numbers, `{`, `:` and so on. Everything after that is PRISM's own code.

2. **One table row per property.** Every property PRISM knows is one line in `properties.txt`: its name, whether children inherit it, its starting value and its value type. For example:

   ```text
   font-size   | yes | medium  | font-size
   margin-top  | no  | 0       | length percent auto
   ```

   A build script turns the table into Rust code: a list of properties, a lookup by name, and a way to read each value. Adding a property is one new line. Shorthands like `margin` and `border` are rows too, and say which properties they set.

3. **Values.** Each value type knows how to read itself (`2em`, `50%`, `calc(10px + 1em)`, `rgb(0 128 0)`), how to work out its *computed* value (`2em` becomes `32px`), and how to write itself back as CSS text. The same code serves style sheets, `style=""` attributes and the test runner.

4. **Selectors, read right to left.** A selector like `nav ul > li.item` is stored backwards: first `li.item`, then `ul`, then `nav`. To test an element, PRISM checks the element itself first. Most rules fail right there, before PRISM looks at any parent. Rules are also kept in buckets by their last id, class or tag, so an element only looks at rules that could match it.

5. **A Bloom filter of ancestors.** For `nav ul > li`, PRISM must ask "is there a `nav` above me?" Walking up the tree for every rule would be slow. Instead, each element carries a tiny filter (256 bits) that remembers the tags, ids and classes of all its ancestors. If the filter says "no `nav` here", the rule is thrown out at once. This works for sibling rules too: in `nav li + li`, the filter still checks for `nav`. The filter can say "maybe" by mistake, but never "no" by mistake, so a "maybe" still gets a real check.

6. **The cascade.** When several rules set the same property, the winner is decided in this order: where the rule comes from (the built-in user-agent sheet, the page's sheets, the `style=""` attribute), whether it says `!important`, how specific its selector is (ids beat classes, classes beat tags), and last, which came later. PRISM sorts the matching rules once and lets later ones overwrite earlier ones.

7. **Inheritance and computing.** Properties like `color` and `font-size` pass from parent to child; others like `margin` start fresh. Each element starts from its parent's style, overwrites what the cascade picked, and turns every value into its computed form. `font-size` and `color` are worked out first, because `em` and `currentcolor` in other properties need them.

8. **Style sharing.** Many elements end up with exactly the same style: think of the 200 `<li>` in a list. Before doing the work, an element looks at recent siblings and cousins. If one has the same parent, tag and attributes, and the few rules that look at neighbours (like `:first-child`) give the same answers, the element reuses its style. Cousins further apart can share too: each element remembers its parent's record and the list of rules that matched. If another element has the same parent record, the same rules and no `style=""`, its style is the same, so PRISM reuses it without computing anything. Records that are equal are also stored once, however they were made.

9. **A style column, not style objects.** The Tiny DOM has a style column: one number per node. The number points to a shared style record. Text nodes point to their element's record. Ten thousand elements that look alike cost ten thousand small numbers and one record.

10. **Level by level, as beams.** Parents must be styled before their children, because children inherit from them. So PRISM styles the page one level at a time: the root, then all its children, then all theirs. Every element in a level can be styled at the same moment, so each level is split into beams and handed to the Beam Router, which spreads them over the CPU cores. Small levels are not worth splitting; the router says so, and they run on one thread. Waiting for each level to finish costs time, though, so when the whole page is styled, only its top few levels go this way. Below them, each subtree that holds a small share of the page is handed out whole, all in one last job, and a beam styles it from top to bottom with no waiting. Each core also keeps its own cache of computed styles for the whole pass, so cousins on the same core skip work without any locks. Idle threads stay awake for a moment before they sleep, because the next job usually comes within microseconds, and waking a sleeping thread takes much longer.

11. **Only restyle what changed.** When a script changes a class, the Tiny DOM marks that node STYLE. The next restyle visits only marked nodes. If a node's new style changes a value its children inherit, the children are restyled too; if not, PRISM stops there. If the page has rules like `.open li` or `h1 + p`, a change can also reach descendants or later siblings. PRISM then looks up the rules that test the changed class on an ancestor or a sibling, and restyles only the elements below (or after) that fit the last part of those rules: an `li` for `.open li`, not every element in the subtree. Firefox's Stylo does the same.

12. **Reading the page's CSS.** `<style>` elements and `style=""` attributes are read straight from the Tiny DOM. `@media` rules are checked against the window size. Linked style sheets (`<link rel=stylesheet>`) come in Stage 3, together with networking.

**What it supports so far**

The properties block and inline layout need: `display`, `position`, `width`, `height` and their `min-` and `max-`, `margin`, `padding`, `border` (width, style and color), `box-sizing`, `color`, `background-color`, `font-family`, `font-size`, `font-weight`, `font-style`, `line-height` and the `font` shorthand, `text-align`, `white-space`, `visibility` and `overflow`.

The properties the other layout modes need: floats and `clear`; `top`, `right`, `bottom`, `left` and `z-index`; `vertical-align`, `text-indent`, letter and word spacing, `text-transform` and the line-breaking properties; list styles; `opacity` and text decoration; the table properties (`border-collapse`, `border-spacing`, `table-layout`, `caption-side`); everything flexbox needs (`flex` and its parts, `order`, the `justify-` and `align-` properties, `gap`); and the grid properties, from `grid-template-columns` to `grid-row` and `grid-column`.

Selectors: type, class, id, `*`, attributes, the descendant, child and sibling combinators, `:first-child`, `:last-child`, `:nth-child()` and friends, `:not()`, `:root`, `:empty` and `:link`.

**What it leaves for later**

- Pseudo-elements like `::before`, and states like `:hover`, never match yet; they need layout and input.
- `ex` and `ch` units count as half an em until PRISM has fonts.
- Percent margins and padding stay percentages; layout turns them into pixels.
- Style records are never freed while a page is open.

**How we check it**

- **Unit tests** cover the property table, values, selectors, specificity, the cascade, inheritance, sharing, and restyling only what changed.
- **Web Platform Tests**, the shared test suite of all browser makers, include a `parsing` folder for each CSS property. A small runner reads those tests and runs them against PRISM. It fails if any supported property passes less than half of its checks.
- **A benchmark** styles a saved Wikipedia article on one thread and with beams, and prints both times and how many elements shared a style. Then it changes 20 elements' classes and prints how many nodes the restyle touched.
- **A comparison with Stylo**, Firefox's style engine, styles the same Wikipedia article with both engines and prints the times side by side. It lives in `bench/stylo-compare`, outside the PRISM crates, and runs in CI.

**Done when** every supported property passes most of its Web Platform Tests, a saved Wikipedia article is styled the same way on one thread and with beams, and changing 20 classes restyles only those elements and the children whose inherited values changed.

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The box tree: the boxes layout places, built from the Tiny DOM and
//! its styles. Most elements make one box; `display: none` makes none,
//! `display: contents` hands its children to its parent, and layout adds
//! anonymous boxes where CSS needs them: blocks around text next to
//! blocks, rows and cells around stray table parts, list markers.

use crate::style::{Align, BoxStyle, Display, Position, Size};
use prism_css::{Styler, kw};
use prism_dom::{Dom, NodeId, NodeKind};
use std::ops::Range;
use std::sync::Arc;

/// No box.
pub const NONE: u32 = u32::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A block container: its children are all blocks, or all in lines.
    Block,
    /// An inline box, like `<span>`, whose content flows in lines.
    Inline,
    Text,
    /// `<br>`.
    Break,
    Flex,
    Grid,
    Table,
    RowGroup,
    Row,
    Cell,
    Caption,
    /// An image or other element drawn from outside the page.
    Replaced,
    /// A list item's bullet or number, outside its text.
    Marker,
    /// The outer box of an element with vertical writing inside horizontal
    /// text; its only child holds the content, turned (see
    /// [`crate::vertical`]).
    Ortho,
}

// Box flags.
/// Positioned absolutely or fixed.
pub const ABS: u16 = 1;
pub const FLOAT: u16 = 2;
/// Starts a block formatting context: floats inside stay inside.
pub const BFC: u16 = 4;
/// A block container whose children sit in lines.
pub const IFC: u16 = 8;
/// A block formatting context root with floats in its flow.
pub const FLOATS: u16 = 16;
/// Has floats somewhere below it in the same formatting context.
pub const FLOATY: u16 = 32;
/// A block-level box inside an inline box: it takes a line of its own.
pub const BLOCK_IN_INLINE: u16 = 64;
/// A text field, button or list of choices: its baseline is that of the
/// text inside it, not its bottom edge.
pub const FIELD: u16 = 128;
/// A check box or radio button: its baseline is its border's bottom, so
/// its bottom margin hangs below the line's baseline.
pub const CHECK: u16 = 256;
/// A text field, text area, button field or list of choices: its natural
/// size is in letters and lines of its own font, and it has no aspect
/// ratio. [`BoxData::natural`] holds how many letters wide and how many
/// lines tall it is: letters of its text when negative (a button field),
/// and -1 lines for a list of choices.
pub const TEXT_SIZED: u16 = 512;
/// Laid out but not drawn: the box that holds a closed `<details>`'s
/// contents, which Chrome lays out with `content-visibility: hidden`.
pub const SKIPPED: u16 = 1024;
/// A video, frame or plugin with nothing loaded: 300 by 150 pixels by
/// default, but with no aspect ratio, so a set width leaves it 150 tall,
/// as in Chrome.
pub const NO_RATIO: u16 = 2048;
/// An `<svg>` with an aspect ratio but no natural size (a `viewBox` and
/// no `width` or `height`): [`BoxData::natural`] holds the ratio, width
/// over height, then NaN.
pub const RATIO_ONLY: u16 = 4096;
/// Sized as if empty: a box with `content-visibility: hidden`, or `auto`
/// and off screen. Its width and height are its `contain-intrinsic-size`
/// sizes (zero for `none`); what is inside is still laid out, as Chrome
/// does when a page asks where it is.
pub const CONTAINED: u16 = 8192;
/// An image that did not load, with no `alt` text and a set size. Chrome
/// lays out a box holding its 20px icon in its place, so a side that comes
/// from the ratio is never shorter than that, and a percentage does not
/// let it shrink as it does a loaded image.
pub const UNLOADED: u16 = 16384;
/// What is in it sits in the middle of its height: a `<button>`.
pub const MIDDLE: u16 = 32768;

#[derive(Debug, Clone)]
pub struct BoxData {
    pub kind: Kind,
    /// The element or text it was made for; `None` for anonymous boxes.
    pub node: Option<NodeId>,
    pub style: Arc<BoxStyle>,
    pub parent: u32,
    pub first: u32,
    pub last: u32,
    pub next: u32,
    pub flags: u16,
    /// Text boxes and markers: their text in [`Boxes::text`].
    pub text: Range<u32>,
    /// Replaced boxes: their natural width and height, NaN if unknown.
    pub natural: [f32; 2],
    /// Cells: how many columns and rows they span.
    pub span: [u16; 2],
}

impl BoxData {
    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }

    pub fn is_inline_level(&self) -> bool {
        match self.kind {
            Kind::Inline | Kind::Text | Kind::Break => true,
            Kind::Marker => false,
            _ => self.style.inline && !self.has(ABS | FLOAT),
        }
    }

    /// Whether the box sits in the normal flow of its parent.
    pub fn in_flow(&self) -> bool {
        !self.has(ABS | FLOAT) && self.kind != Kind::Marker
    }
}

/// All the boxes of a page. Box 0 is the initial containing block, the
/// size of the window; the root element's box is its only child.
#[derive(Debug, Default)]
pub struct Boxes {
    pub list: Vec<BoxData>,
    /// The text of every text box.
    pub text: String,
    /// The first box of each node, by node index; `NONE` for none.
    pub of_node: Vec<u32>,
    /// For each box made for a node: one past the last box made while its
    /// subtree was built, so its subtree is the boxes from it up to there.
    /// 0 for anonymous boxes, made after the boxes they wrap.
    ends: Vec<u32>,
    /// The `<col>` and `<colgroup>` widths of tables, in order: they make
    /// no boxes, but tables size their columns by them.
    pub columns: Vec<ColumnAt>,
    /// Whether the page has vertical writing: some [`Kind::Ortho`] box.
    pub vertical: bool,
    /// Whether any box has `text-box-trim`.
    pub trims: bool,
    /// The styles of the elements inside `<svg>`s that CSS moves or hides,
    /// for [`crate::shape_rect`].
    pub shapes: prism_core::Map<NodeId, Arc<prism_css::ComputedStyle>>,
}

/// One table column (or several, with `span`) that a `<col>` or
/// `<colgroup>` describes.
#[derive(Debug, Clone, Copy)]
pub struct ColumnAt {
    pub table: u32,
    pub span: u16,
    pub width: crate::style::Size,
}

impl Boxes {
    /// Marks the boxes that `content-visibility` sizes as if empty: all
    /// with `hidden`, and those with `auto` whose element is not in
    /// `shown`. Either way the box lays out its own content, apart from
    /// what is around it.
    pub fn contain(&mut self, shown: &prism_core::Set<NodeId>) {
        for d in &mut self.list {
            let cv = d.style.content_visibility;
            if cv == 0 {
                continue;
            }
            d.flags |= BFC;
            if cv == 2 || d.node.is_none_or(|n| !shown.contains(&n)) {
                d.flags |= CONTAINED;
            }
        }
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The run of box numbers that holds `b`'s subtree: the boxes made
    /// while it was built, numbered one after another, perhaps with a few
    /// that were dropped from the tree. An anonymous box is made after the
    /// boxes it wraps, so its run is theirs and leaves the box itself out.
    /// `None` when the boxes it wraps are not one run.
    pub fn span(&self, b: u32) -> Option<Range<u32>> {
        let end = self.ends[b as usize];
        if end != 0 {
            return Some(b..end);
        }
        let mut run: Option<Range<u32>> = None;
        for c in self.children(b) {
            let next = self.span(c)?;
            run = match run {
                None => Some(next),
                Some(r) if r.end == next.start => Some(r.start..next.end),
                Some(_) => return None,
            };
        }
        run
    }

    pub fn get(&self, b: u32) -> &BoxData {
        &self.list[b as usize]
    }

    pub fn children(&self, b: u32) -> impl Iterator<Item = u32> + '_ {
        let first = self.list[b as usize].first;
        std::iter::successors((first != NONE).then_some(first), |&c| {
            let next = self.list[c as usize].next;
            (next != NONE).then_some(next)
        })
    }

    pub fn text_of(&self, b: u32) -> &str {
        let r = &self.list[b as usize].text;
        &self.text[r.start as usize..r.end as usize]
    }

    /// The box made for `node`, if any.
    pub fn of(&self, node: NodeId) -> Option<u32> {
        self.of_node
            .get(node.index())
            .copied()
            .filter(|&b| b != NONE)
    }

    /// Builds the box tree of a styled page.
    pub fn build(dom: &Dom, styler: &Styler, images: &crate::Images) -> Boxes {
        let initial = styler
            .style_of(dom, Dom::ROOT)
            .expect("style the page before laying it out");
        let base = BoxStyle::new(initial);
        let mut b = Builder {
            dom,
            styler,
            images,
            boxes: Boxes {
                of_node: vec![NONE; dom.node_count()],
                ..Boxes::default()
            },
            styles: Vec::new(),
            frame: 0,
            turned: Vec::new(),
            generated: prism_core::Map::default(),
        };
        // Most nodes make one box, and some make more (`::before`, the
        // boxes tables add), so this is room enough on most pages.
        let room = dom.node_count() * 3 / 2;
        b.boxes.list.reserve(room);
        b.boxes.ends.reserve(room);
        let icb = b.add(
            Kind::Block,
            None,
            Arc::new(BoxStyle::anonymous(&base, Display::Block)),
            NONE,
        );
        b.boxes.list[icb as usize].flags |= BFC;
        for child in dom.children(Dom::ROOT) {
            if dom.kind(child) == NodeKind::Element {
                b.node(child, icb);
            }
        }
        b.fix(icb);
        b.boxes.ends[icb as usize] = b.boxes.list.len() as u32;
        let mut boxes = b.boxes;
        boxes.finish();
        // The boxes stay as long as the page, so spare room goes back.
        boxes.list.shrink_to_fit();
        boxes.ends.shrink_to_fit();
        boxes.text.shrink_to_fit();
        boxes
    }

    /// Sets the float flags and collapses table borders, once the tree is
    /// built.
    fn finish(&mut self) {
        for t in 0..self.list.len() as u32 {
            let d = &self.list[t as usize];
            if d.kind == Kind::Table && d.style.border_collapse {
                crate::table::collapse_borders(self, t);
            }
        }
        // Floats mark every box up to their formatting context's root.
        for i in 0..self.list.len() {
            if !self.list[i].has(FLOAT) {
                continue;
            }
            let mut up = self.list[i].parent;
            while up != NONE {
                let data = &mut self.list[up as usize];
                if data.has(BFC) {
                    data.flags |= FLOATS;
                    break;
                }
                data.flags |= FLOATY;
                up = data.parent;
            }
        }
    }
}

struct Builder<'a> {
    dom: &'a Dom,
    styler: &'a Styler,
    images: &'a crate::Images,
    boxes: Boxes,
    /// Box styles by style record, so elements with the same style share.
    styles: Vec<Option<Arc<BoxStyle>>>,
    /// The writing mode of the part being built: 0 for horizontal, else
    /// that of the vertical element it is inside.
    frame: u8,
    /// Turned box styles for inside vertical elements, by style record.
    turned: Vec<Option<Arc<BoxStyle>>>,
    /// Box styles of `::before` and `::after` boxes, by where their
    /// computed style is in memory: pages give many elements the same
    /// one, which the styler hands out as one object. Each box style
    /// holds its computed style, so no address is reused while here.
    generated: prism_core::Map<*const prism_css::ComputedStyle, Arc<BoxStyle>>,
}

impl Builder<'_> {
    fn add(&mut self, kind: Kind, node: Option<NodeId>, style: Arc<BoxStyle>, parent: u32) -> u32 {
        let id = self.boxes.list.len() as u32;
        self.boxes.trims |= style.text_trim != 0;
        self.boxes.list.push(BoxData {
            kind,
            node,
            style,
            parent,
            first: NONE,
            last: NONE,
            next: NONE,
            flags: 0,
            text: 0..0,
            natural: [f32::NAN; 2],
            span: [1, 1],
        });
        self.boxes
            .ends
            .push(if node.is_some() { id + 1 } else { 0 });
        if parent != NONE {
            self.link(parent, id);
        }
        if let Some(n) = node
            && self.boxes.of_node[n.index()] == NONE
        {
            self.boxes.of_node[n.index()] = id;
        }
        id
    }

    fn link(&mut self, parent: u32, child: u32) {
        let last = self.boxes.list[parent as usize].last;
        if last == NONE {
            self.boxes.list[parent as usize].first = child;
        } else {
            self.boxes.list[last as usize].next = child;
        }
        self.boxes.list[parent as usize].last = child;
        self.boxes.list[child as usize].parent = parent;
        self.boxes.list[child as usize].next = NONE;
    }

    fn style(&mut self, node: NodeId) -> Option<Arc<BoxStyle>> {
        let number = self.dom.style(node)?;
        let i = number as usize;
        if i >= self.styles.len() {
            self.styles.resize(i + 1, None);
        }
        let s = self.styles[i]
            .get_or_insert_with(|| Arc::new(BoxStyle::new(self.styler.record(number))));
        if self.frame == 0 {
            return Some(s.clone());
        }
        // Inside vertical writing, styles are turned a quarter turn.
        let s = s.clone();
        if i >= self.turned.len() {
            self.turned.resize(i + 1, None);
        }
        let frame = self.frame;
        let t = self.turned[i].get_or_insert_with(|| Arc::new(crate::vertical::turned(&s, frame)));
        Some(t.clone())
    }

    fn text(&mut self, text: &str) -> Range<u32> {
        let start = self.boxes.text.len() as u32;
        self.boxes.text.push_str(text);
        start..self.boxes.text.len() as u32
    }

    /// Makes the boxes of `node` (and below) as children of `parent`.
    fn node(&mut self, node: NodeId, parent: u32) {
        let dom = self.dom;
        match dom.kind(node) {
            NodeKind::Text => {
                let style = self.boxes.list[parent as usize].style.clone();
                let range = self.text(dom.name(node));
                let b = self.add(Kind::Text, Some(node), style, parent);
                self.boxes.list[b as usize].text = range;
                return;
            }
            NodeKind::Document
            | NodeKind::Comment
            | NodeKind::Doctype
            | NodeKind::Fragment
            | NodeKind::ProcessingInstruction => {
                return;
            }
            NodeKind::Element => {}
        }
        let Some(style) = self.style(node) else {
            return;
        };
        let name = dom.name(node);
        if style.display == Display::Column {
            if self.boxes.list.get(parent as usize).map(|p| p.kind) == Some(Kind::Table) {
                self.column(node, &style, parent);
            }
            return;
        }
        if style.display == Display::None
            || matches!(
                name,
                "head" | "script" | "style" | "template" | "title" | "meta" | "link"
            )
        {
            return;
        }
        // The body's `overflow` goes to the window when the root's is
        // `visible`, so the body itself neither clips nor starts a
        // formatting context, and its margins collapse with its children's.
        let style = if name == "body"
            && style.clips
            && self
                .boxes
                .list
                .get(parent as usize)
                .is_some_and(|p| p.parent == 0 && p.node.is_some() && !p.style.clips)
        {
            let mut s = (*style).clone();
            s.clips = false;
            s.scrolls = [false; 2];
            Arc::new(s)
        } else {
            style
        };
        if style.display == Display::Contents {
            for child in dom.children(node) {
                self.node(child, parent);
            }
            return;
        }
        // Flex and grid items are blocks, whatever their display.
        let parent_kind = self.boxes.list[parent as usize].kind;
        let style = if matches!(parent_kind, Kind::Flex | Kind::Grid)
            && (style.inline || style.display == Display::Inline)
        {
            let mut s = (*style).clone();
            s.inline = false;
            if s.display == Display::Inline {
                s.display = Display::Block;
            }
            Arc::new(s)
        } else {
            style
        };
        if name == "br" {
            self.add(Kind::Break, Some(node), style, parent);
            return;
        }
        // A `<wbr>` is a place a line may break, and no box of its own: a
        // zero-width space in its parent's text.
        if name == "wbr" {
            let style = self.boxes.list[parent as usize].style.clone();
            let range = self.text("\u{200B}");
            let b = self.add(Kind::Text, None, style, parent);
            self.boxes.list[b as usize].text = range;
            return;
        }
        // An `<embed>` with no `src` or `type` makes no box, as in Chrome.
        if name == "embed" && ["src", "type"].iter().all(|a| dom.attr(node, a).is_none()) {
            return;
        }
        // `<input type=image>` is a picture too, with a button's label.
        let button = name == "input" && is_type(dom, node, "image");
        if (name == "img" || button) && !self.images.contains_key(&node) {
            self.unloaded_image(node, button, style, parent);
            return;
        }
        if let Some(natural) = replaced(dom, node, name, self.images.get(&node)) {
            let b = self.add(Kind::Replaced, Some(node), style, parent);
            self.boxes.list[b as usize].natural = natural;
            let flags = &mut self.boxes.list[b as usize].flags;
            if name == "input" && is_check(dom, node) {
                *flags |= CHECK;
            } else if matches!(name, "input" | "select") {
                *flags |= FIELD | TEXT_SIZED;
            } else if name == "textarea" {
                *flags |= TEXT_SIZED;
            } else if !self.images.contains_key(&node)
                && matches!(name, "video" | "embed" | "object" | "iframe")
            {
                *flags |= NO_RATIO;
            } else if name == "svg" {
                if let Some(r) = svg_ratio(dom, node) {
                    *flags |= RATIO_ONLY;
                    self.boxes.list[b as usize].natural = [r, f32::NAN];
                }
                self.shapes(node);
            }
            self.flag_out_of_flow(b);
            return;
        }
        let kind = match style.display {
            Display::Inline => Kind::Inline,
            Display::Flex => Kind::Flex,
            Display::Grid => Kind::Grid,
            Display::Table => Kind::Table,
            Display::RowGroup => Kind::RowGroup,
            Display::Row => Kind::Row,
            Display::Cell => Kind::Cell,
            Display::Caption => Kind::Caption,
            _ => Kind::Block,
        };
        let list_item = style.list_item;
        if style.vertical != 0 && self.frame == 0 && kind != Kind::Inline {
            self.vertical(node, kind, style, parent);
            return;
        }
        let b = self.add(kind, Some(node), style, parent);
        if kind == Kind::Block && name == "button" {
            self.boxes.list[b as usize].flags |= MIDDLE;
        }
        if kind == Kind::Cell {
            let span = |attr: &str, max: u16| {
                dom.attr(node, attr)
                    .and_then(|v| v.trim().parse::<u16>().ok())
                    .map_or(1, |n| n.clamp(1, max))
            };
            self.boxes.list[b as usize].span = [span("colspan", 1000), span("rowspan", 65534)];
        }
        self.flag_out_of_flow(b);
        if list_item {
            self.marker(b, node);
        }
        let pseudos = self.styler.pseudos_of(node);
        if let Some(p) = &pseudos {
            self.generated(node, p[0].clone(), b);
        }
        // A closed `<details>` shows only its summary. As in Chrome, the
        // rest is still laid out, in a box of no height after the summary
        // that holds its absolute boxes and is not drawn (Chrome's
        // `::details-content` with `content-visibility: hidden`).
        let closed = name == "details" && dom.attr(node, "open").is_none();
        if closed {
            let summary = dom
                .children(node)
                .find(|&c| dom.kind(c) == NodeKind::Element && dom.name(c) == "summary");
            if let Some(s) = summary {
                self.node(s, b);
            }
            let mut content =
                BoxStyle::anonymous(&self.boxes.list[b as usize].style, Display::Block);
            content.height = Size::Lp(crate::style::Lp::ZERO);
            content.position = Position::Relative;
            content.holds_fixed = true;
            // What is hidden makes the box no wider.
            content.container = 1;
            let hidden = self.add(Kind::Block, None, Arc::new(content), b);
            self.boxes.list[hidden as usize].flags |= BFC | SKIPPED;
            for child in dom.children(node) {
                if Some(child) != summary {
                    self.node(child, hidden);
                }
            }
            self.fix(hidden);
        } else {
            for child in dom.children(node) {
                self.node(child, b);
            }
        }
        if let Some(p) = &pseudos {
            self.generated(node, p[1].clone(), b);
        }
        self.fix(b);
        self.boxes.ends[b as usize] = self.boxes.list.len() as u32;
    }

    /// Makes the box of a `::before` or `::after` pseudo-element of
    /// `node`, with style `css`, as the next child of `parent`. Its text
    /// is its `content`, with each `attr()` read from `node`. Pictures
    /// and counters in `content` show as nothing for now.
    fn generated(&mut self, node: NodeId, css: Option<Arc<prism_css::ComputedStyle>>, parent: u32) {
        let Some(css) = css else {
            return;
        };
        let prism_css::Value::List(parts) = css.content() else {
            return;
        };
        let mut text = String::new();
        for part in parts.iter() {
            match part {
                prism_css::Value::Str(s) => text.push_str(s),
                prism_css::Value::Ident(name) => {
                    text.push_str(self.dom.attr(node, name).unwrap_or(""));
                }
                // Quote words; the alternative text after `/` (4) is
                // never shown.
                prism_css::Value::Keyword(0) => text.push('\u{201c}'),
                prism_css::Value::Keyword(1) => text.push('\u{201d}'),
                prism_css::Value::Keyword(4) => break,
                _ => {}
            }
        }
        let mut style = self
            .generated
            .entry(Arc::as_ptr(&css))
            .or_insert_with(|| Arc::new(BoxStyle::new(css)))
            .clone();
        if style.display == Display::None {
            return;
        }
        let parent_kind = self.boxes.list[parent as usize].kind;
        if matches!(parent_kind, Kind::Flex | Kind::Grid) && style.display == Display::Inline {
            let s = Arc::make_mut(&mut style);
            s.inline = false;
            s.display = Display::Block;
        }
        if self.frame != 0 {
            style = Arc::new(crate::vertical::turned(&style, self.frame));
        }
        let kind = match style.display {
            Display::Inline => Kind::Inline,
            Display::Flex => Kind::Flex,
            Display::Grid => Kind::Grid,
            Display::Table => Kind::Table,
            _ => Kind::Block,
        };
        let g = self.add(kind, None, style.clone(), parent);
        self.flag_out_of_flow(g);
        if !text.is_empty() {
            let range = self.text(&text);
            let t = self.add(Kind::Text, None, style, g);
            self.boxes.list[t as usize].text = range;
            self.boxes.ends[t as usize] = t + 1;
        }
        self.fix(g);
        self.boxes.ends[g as usize] = self.boxes.list.len() as u32;
    }

    /// An image that has not loaded, as Chrome shows one (HTML section
    /// 15.4.2). With both sizes set (or one and a ratio) and no alt text,
    /// it is a box of that size. Otherwise it is a block, `inline-block`
    /// in a line, of its alt text after a 16px icon, or empty when it
    /// represents nothing (an empty `alt`, or no picture at all); in a
    /// line its own sizes no longer apply.
    fn unloaded_image(&mut self, node: NodeId, button: bool, style: Arc<BoxStyle>, parent: u32) {
        let dom = self.dom;
        let label = || button.then(|| dom.attr(node, "value").unwrap_or("Submit"));
        let alt = dom
            .attr(node, "alt")
            .or_else(|| dom.attr(node, "title"))
            .or_else(label)
            .unwrap_or("");
        let set = |s: Size| s != Size::Auto;
        let sized = set(style.width) && set(style.height)
            || style.ratio.is_some() && (set(style.width) || set(style.height));
        if sized && alt.is_empty() {
            // A side that stays `auto` (a percentage of a height that is
            // not known) is Chrome's 20px, with no ratio between the two.
            let b = self.add(Kind::Replaced, Some(node), style, parent);
            self.boxes.list[b as usize].natural = [20.0; 2];
            self.boxes.list[b as usize].flags |= NO_RATIO | UNLOADED;
            self.flag_out_of_flow(b);
            return;
        }
        let picture = ["src", "srcset"]
            .iter()
            .any(|a| dom.attr(node, a).is_some_and(|v| !v.trim().is_empty()));
        let nothing = alt.is_empty() && (dom.attr(node, "alt").is_some() || !picture);
        let mut s = (*style).clone();
        if s.display == Display::Inline {
            s.display = Display::Block;
            s.inline = true;
            s.width = Size::Auto;
            s.height = Size::Auto;
            s.ratio = None;
        }
        let s = Arc::new(s);
        let b = self.add(Kind::Block, Some(node), s.clone(), parent);
        self.flag_out_of_flow(b);
        self.boxes.list[b as usize].flags |= BFC;
        if !nothing {
            let mut icon = BoxStyle::anonymous(&s, Display::Block);
            icon.float = crate::style::LEFT;
            let i = self.add(Kind::Replaced, None, Arc::new(icon), b);
            self.boxes.list[i as usize].natural = [16.0; 2];
            self.flag_out_of_flow(i);
            let range = self.text(alt);
            let t = self.add(Kind::Text, None, s, b);
            self.boxes.list[t as usize].text = range;
        }
        self.fix(b);
        self.boxes.ends[b as usize] = self.boxes.list.len() as u32;
    }

    /// Keeps the styles of the elements inside `svg` that a `transform`
    /// moves or `display: none` hides.
    fn shapes(&mut self, svg: NodeId) {
        for n in self.dom.descendants(svg).filter(|&n| n != svg) {
            if self.dom.kind(n) == NodeKind::Element
                && let Some(s) = self.style(n)
                && (s.display == Display::None || s.css.has_transform())
            {
                self.boxes.shapes.insert(n, s.css.clone());
            }
        }
    }

    /// Makes the two boxes of `node`, with vertical writing inside
    /// horizontal text: an outer one with `style` and an inner one of
    /// `kind`, with the turned style, that holds what is inside.
    fn vertical(&mut self, node: NodeId, kind: Kind, style: Arc<BoxStyle>, parent: u32) {
        self.boxes.vertical = true;
        let inner_style = Arc::new(crate::vertical::inner(&style));
        let list_item = style.list_item;
        let outer = self.add(Kind::Ortho, Some(node), style, parent);
        self.flag_out_of_flow(outer);
        let b = self.add(kind, Some(node), inner_style, outer);
        self.boxes.list[b as usize].flags |= BFC;
        self.frame = self.boxes.list[outer as usize].style.vertical;
        if list_item {
            self.marker(b, node);
        }
        for child in self.dom.children(node) {
            self.node(child, b);
        }
        self.fix(b);
        self.frame = 0;
        let end = self.boxes.list.len() as u32;
        self.boxes.ends[b as usize] = end;
        self.boxes.ends[outer as usize] = end;
    }

    /// Records the columns that `<col>` or `<colgroup>` `node` describes
    /// for `table`: a group with columns inside records those instead.
    fn column(&mut self, node: NodeId, style: &BoxStyle, table: u32) {
        let dom = self.dom;
        let mut inner = false;
        for child in dom.children(node) {
            if dom.kind(child) == NodeKind::Element
                && let Some(cs) = self.style(child)
                && cs.display == Display::Column
            {
                inner = true;
                self.column(child, &cs, table);
            }
        }
        if !inner {
            let span = dom
                .attr(node, "span")
                .and_then(|v| v.trim().parse::<u16>().ok())
                .map_or(1, |n| n.clamp(1, 1000));
            self.boxes.columns.push(ColumnAt {
                table,
                span,
                width: style.width,
            });
        }
    }

    fn flag_out_of_flow(&mut self, b: u32) {
        let parent_kind = self.boxes.list[self.boxes.list[b as usize].parent as usize].kind;
        let data = &mut self.boxes.list[b as usize];
        let s = &data.style;
        if s.absolute() {
            data.flags |= ABS | BFC;
        } else if s.float != 0 {
            data.flags |= FLOAT | BFC;
        }
        let flow_root = matches!(
            s.css.display(),
            prism_css::Value::Keyword(
                kw::display::FLOW_ROOT | kw::display::INLINE_FLOW_ROOT_LIST_ITEM
            )
        );
        if s.clips
            || flow_root
            || s.inline
            || s.contains_flow
            || data.parent == 0
            || matches!(
                data.kind,
                Kind::Flex | Kind::Grid | Kind::Table | Kind::Cell | Kind::Caption | Kind::Ortho
            )
            || matches!(parent_kind, Kind::Flex | Kind::Grid)
            || (data.kind == Kind::Block && s.align_content != Align::Normal)
        {
            data.flags |= BFC;
        }
    }

    /// Adds a list item's marker as its first child.
    fn marker(&mut self, item: u32, node: NodeId) {
        let style = self.boxes.list[item as usize].style.clone();
        let text = marker_text(self.dom, node, style.list_style_type);
        if text.is_empty() {
            return;
        }
        let range = self.text(&text);
        let kind = if style.list_inside {
            Kind::Text
        } else {
            Kind::Marker
        };
        let m = self.add(kind, None, style, item);
        self.boxes.list[m as usize].text = range;
    }

    /// Makes `b`'s children what its kind of box needs, adding anonymous
    /// boxes where CSS says to.
    fn fix(&mut self, b: u32) {
        match self.boxes.list[b as usize].kind {
            Kind::Block | Kind::Cell | Kind::Caption => self.fix_block(b),
            Kind::Inline => {
                // Blocks inside an inline take lines of their own.
                let kids: Vec<u32> = self.children(b);
                for c in kids {
                    if !self.boxes.list[c as usize].is_inline_level()
                        && self.boxes.list[c as usize].in_flow()
                    {
                        self.boxes.list[c as usize].flags |= BLOCK_IN_INLINE;
                    }
                }
            }
            Kind::Flex | Kind::Grid => self.wrap_text_items(b),
            Kind::Table => self.fix_table(b),
            Kind::RowGroup => self.wrap_children(b, |k| k == Kind::Row, Kind::Row),
            Kind::Row => self.wrap_children(b, |k| k == Kind::Cell, Kind::Cell),
            _ => {}
        }
        // Table parts outside a table get one around them.
        if matches!(
            self.boxes.list[b as usize].kind,
            Kind::Block | Kind::Inline | Kind::Cell | Kind::Caption | Kind::Flex | Kind::Grid
        ) {
            let stray = |k: Kind| matches!(k, Kind::Row | Kind::RowGroup | Kind::Cell);
            if self
                .children(b)
                .iter()
                .any(|&c| stray(self.boxes.list[c as usize].kind))
            {
                self.wrap_runs(b, |d| stray(d.kind), Kind::Table);
            }
        }
    }

    fn children(&self, b: u32) -> Vec<u32> {
        self.boxes.children(b).collect()
    }

    fn fix_block(&mut self, b: u32) {
        let kids = self.children(b);
        let block_level =
            |d: &BoxData| !d.is_inline_level() && d.in_flow() && !d.has(BLOCK_IN_INLINE);
        let any_block = kids
            .iter()
            .any(|&c| block_level(&self.boxes.list[c as usize]));
        if !any_block {
            self.boxes.list[b as usize].flags |= IFC;
            return;
        }
        // Wrap each run of inline content in an anonymous block; drop runs
        // that are only spaces that would collapse away.
        let mut runs: Vec<Vec<u32>> = Vec::new();
        let mut open = false;
        for &c in &kids {
            let d = &self.boxes.list[c as usize];
            if block_level(d) || (d.has(ABS | FLOAT) && !open) || d.kind == Kind::Marker {
                runs.push(vec![c]);
                open = false;
            } else {
                if !open {
                    runs.push(Vec::new());
                    open = true;
                }
                runs.last_mut().expect("just pushed").push(c);
            }
        }
        let parent_style = self.boxes.list[b as usize].style.clone();
        self.boxes.list[b as usize].first = NONE;
        self.boxes.list[b as usize].last = NONE;
        for run in runs {
            let first = &self.boxes.list[run[0] as usize];
            let inline_run = run.len() > 1 || first.is_inline_level();
            if !inline_run {
                self.link(b, run[0]);
                continue;
            }
            let blank = run.iter().all(|&c| {
                let d = &self.boxes.list[c as usize];
                d.kind == Kind::Text
                    && d.style.space.collapse
                    && self
                        .boxes
                        .text_of(c)
                        .bytes()
                        .all(|x| matches!(x, b' ' | b'\n' | b'\t' | b'\r' | b'\x0c'))
            });
            if blank {
                continue;
            }
            let style = Arc::new(BoxStyle::anonymous(&parent_style, Display::Block));
            let anon = self.add(Kind::Block, None, style, b);
            self.boxes.list[anon as usize].flags |= IFC;
            for c in run {
                self.link(anon, c);
            }
        }
    }

    /// Text directly in a flex or grid container becomes an anonymous
    /// item; spaces alone become nothing.
    fn wrap_text_items(&mut self, b: u32) {
        let kids = self.children(b);
        let parent_style = self.boxes.list[b as usize].style.clone();
        self.boxes.list[b as usize].first = NONE;
        self.boxes.list[b as usize].last = NONE;
        let mut anon = NONE;
        for c in kids {
            let d = &self.boxes.list[c as usize];
            let inline = matches!(d.kind, Kind::Text | Kind::Inline | Kind::Break);
            if !inline {
                self.link(b, c);
                anon = NONE;
                continue;
            }
            let blank = d.kind == Kind::Text
                && d.style.space.collapse
                && self.boxes.text_of(c).trim_ascii().is_empty();
            if anon == NONE {
                if blank {
                    continue;
                }
                let style = Arc::new(BoxStyle::anonymous(&parent_style, Display::Block));
                anon = self.add(Kind::Block, None, style, b);
                self.boxes.list[anon as usize].flags |= IFC | BFC;
            }
            self.link(anon, c);
        }
    }

    /// Puts each run of children that `fits` does not accept inside an
    /// anonymous box of kind `wrap`. Runs of only spaces are dropped.
    fn wrap_children(&mut self, b: u32, fits: impl Fn(Kind) -> bool, wrap: Kind) {
        self.wrap_runs(b, |d| !fits(d.kind), wrap);
    }

    fn wrap_runs(&mut self, b: u32, take: impl Fn(&BoxData) -> bool, wrap: Kind) {
        let kids = self.children(b);
        if !kids.iter().any(|&c| take(&self.boxes.list[c as usize])) {
            return;
        }
        let parent_style = self.boxes.list[b as usize].style.clone();
        self.boxes.list[b as usize].first = NONE;
        self.boxes.list[b as usize].last = NONE;
        let mut anon = NONE;
        let mut made = Vec::new();
        for c in kids {
            let d = &self.boxes.list[c as usize];
            if !take(d) {
                self.link(b, c);
                anon = NONE;
                continue;
            }
            let blank = d.kind == Kind::Text && self.boxes.text_of(c).trim_ascii().is_empty();
            if anon == NONE {
                if blank {
                    continue;
                }
                let display = match wrap {
                    Kind::Row => Display::Row,
                    Kind::Cell => Display::Cell,
                    Kind::RowGroup => Display::RowGroup,
                    Kind::Table => Display::Table,
                    _ => Display::Block,
                };
                let mut style = BoxStyle::anonymous(&parent_style, display);
                style.inline =
                    wrap == Kind::Table && self.boxes.list[b as usize].kind == Kind::Inline;
                anon = self.add(wrap, None, Arc::new(style), b);
                made.push(anon);
            }
            self.link(anon, c);
        }
        for anon in made {
            let flags = match wrap {
                Kind::Cell | Kind::Table => BFC,
                _ => 0,
            };
            self.boxes.list[anon as usize].flags |= flags;
            self.fix(anon);
        }
    }

    fn fix_table(&mut self, b: u32) {
        // Rows straight in the table go in an anonymous row group; cells
        // and anything else in anonymous rows inside that.
        let part = |k: Kind| matches!(k, Kind::RowGroup | Kind::Caption);
        self.wrap_runs(b, |d| !part(d.kind), Kind::RowGroup);
    }
}

/// The aspect ratio of an `<svg>`: its `viewBox`'s, else that of its
/// `width` and `height` attributes when both are plain numbers.
fn svg_ratio(dom: &Dom, node: NodeId) -> Option<f32> {
    let nums = |v: &str| -> Vec<f32> {
        v.split(|c: char| c == ',' || c.is_whitespace())
            .filter(|t| !t.is_empty())
            .filter_map(|t| t.parse().ok())
            .collect()
    };
    if let Some(vb) = dom.attr(node, "viewBox").map(nums)
        && let [_, _, w, h] = vb[..]
        && w > 0.0
        && h > 0.0
    {
        return Some(w / h);
    }
    let size = |a: &str| {
        dom.attr(node, a)?
            .trim()
            .strip_suffix("px")
            .unwrap_or(dom.attr(node, a)?.trim())
            .parse::<f32>()
            .ok()
    };
    match (size("width"), size("height")) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => Some(w / h),
        _ => None,
    }
}

/// The natural size of a replaced element, if `name` is one: a loaded
/// `image`'s size, else the size it has with no picture. NaN is no
/// natural size. Its `width` and `height` attributes are hints in its
/// style, except on a `canvas`, where they size its picture.
fn replaced(dom: &Dom, node: NodeId, name: &str, image: Option<&[f32; 2]>) -> Option<[f32; 2]> {
    if let Some(&[w, h]) = image
        && w > 0.0
        && h > 0.0
    {
        return Some([w, h]);
    }
    let size = |attr: &str, or: f32| {
        dom.attr(node, attr)
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(or)
    };
    Some(match name {
        "canvas" => [size("width", 300.0), size("height", 150.0)],
        "img" => [0.0, 0.0],
        "video" | "embed" | "object" | "iframe" => [300.0, 150.0],
        "svg" => [f32::NAN; 2],
        // Check boxes and radio buttons are 13px squares, as in Chrome.
        "input" if is_check(dom, node) => [13.0, 13.0],
        // Fields, text areas and lists of choices are measured in letters
        // and lines of their font (see `TEXT_SIZED`): a field is `size`
        // letters wide, a button as wide as its text, a list of choices as
        // its longest choice, a text area `cols` by `rows`.
        "input" if dom.attr(node, "type") != Some("hidden") => {
            let kind = dom.attr(node, "type").unwrap_or("").to_ascii_lowercase();
            let label = match kind.as_str() {
                "submit" => Some(dom.attr(node, "value").unwrap_or("Submit")),
                "reset" => Some(dom.attr(node, "value").unwrap_or("Reset")),
                "button" => Some(dom.attr(node, "value").unwrap_or("")),
                _ => None,
            };
            match label {
                Some(text) => [-(text.chars().count() as f32), 1.0],
                None => [count(dom, node, "size", 20.0).max(1.0), 1.0],
            }
        }
        "select" => {
            let longest = dom
                .descendants(node)
                .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "option")
                .map(|o| {
                    let label = dom.attr(o, "label").map(|l| l.chars().count());
                    label.unwrap_or_else(|| text_of(dom, o).trim().chars().count())
                })
                .max()
                .unwrap_or(0);
            [-(longest as f32), -1.0]
        }
        "textarea" => [
            count(dom, node, "cols", 20.0).max(1.0),
            count(dom, node, "rows", 2.0).max(1.0),
        ],
        "input" => [0.0, 0.0],
        _ => return None,
    })
}

/// A whole number attribute, or `or` when it is missing or not one.
fn count(dom: &Dom, node: NodeId, attr: &str, or: f32) -> f32 {
    dom.attr(node, attr)
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|&n| n > 0)
        .map_or(or, |n| n.min(10_000) as f32)
}

/// The text inside an element, all of it.
fn text_of(dom: &Dom, node: NodeId) -> String {
    dom.descendants(node)
        .filter(|&n| dom.kind(n) == NodeKind::Text)
        .map(|n| dom.name(n))
        .collect()
}

/// Whether an input is a check box or a radio button.
fn is_check(dom: &Dom, node: NodeId) -> bool {
    is_type(dom, node, "checkbox") || is_type(dom, node, "radio")
}

fn is_type(dom: &Dom, node: NodeId, kind: &str) -> bool {
    dom.attr(node, "type")
        .is_some_and(|t| t.eq_ignore_ascii_case(kind))
}

/// A list marker's text, like "• " or "3. ".
fn marker_text(dom: &Dom, item: NodeId, style: u8) -> String {
    use kw::list_style_type as t;
    match style {
        t::NONE => String::new(),
        t::DISC => "\u{2022} ".to_owned(),
        t::CIRCLE => "\u{25e6} ".to_owned(),
        t::SQUARE => "\u{25aa} ".to_owned(),
        t::DISCLOSURE_OPEN => "\u{25be} ".to_owned(),
        t::DISCLOSURE_CLOSED => "\u{25b8} ".to_owned(),
        _ => {
            let n = ordinal(dom, item);
            let text = match style {
                t::DECIMAL_LEADING_ZERO if (0..10).contains(&n) => format!("0{n}"),
                t::LOWER_ROMAN => roman(n).to_lowercase(),
                t::UPPER_ROMAN => roman(n),
                t::LOWER_ALPHA | t::LOWER_LATIN => alpha(n, b'a'),
                t::UPPER_ALPHA | t::UPPER_LATIN => alpha(n, b'A'),
                t::LOWER_GREEK => alpha_in(n, "αβγδεζηθικλμνξοπρστυφχψω"),
                _ => n.to_string(),
            };
            format!("{text}. ")
        }
    }
}

/// The number of a list item: its `value`, or one more than the item
/// before it, starting from the list's `start`.
fn ordinal(dom: &Dom, item: NodeId) -> i64 {
    let attr = |n: NodeId, a: &str| dom.attr(n, a).and_then(|v| v.trim().parse::<i64>().ok());
    if let Some(v) = attr(item, "value") {
        return v;
    }
    let mut count = 0;
    let mut at = dom.prev_sibling(item);
    while let Some(p) = at {
        if dom.kind(p) == NodeKind::Element && dom.name(p) == "li" {
            if let Some(v) = attr(p, "value") {
                return v + count + 1;
            }
            count += 1;
        }
        at = dom.prev_sibling(p);
    }
    let start = dom.parent(item).and_then(|l| attr(l, "start")).unwrap_or(1);
    start + count
}

fn roman(mut n: i64) -> String {
    if !(1..4000).contains(&n) {
        return n.to_string();
    }
    const NUMERALS: [(i64, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut s = String::new();
    for (value, letters) in NUMERALS {
        while n >= value {
            s.push_str(letters);
            n -= value;
        }
    }
    s
}

fn alpha(n: i64, first: u8) -> String {
    let letters: String = (0..26).map(|i| (first + i) as char).collect();
    alpha_in(n, &letters)
}

/// Numbers written with letters: a, b, ... z, aa, ab ...
fn alpha_in(mut n: i64, letters: &str) -> String {
    let letters: Vec<char> = letters.chars().collect();
    if n < 1 {
        return n.to_string();
    }
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        out.push(letters[(n % letters.len() as i64) as usize]);
        n /= letters.len() as i64;
    }
    out.iter().rev().collect()
}

/// Whether a style positions its box (for `offsetParent` and containing
/// blocks).
pub fn positioned(style: &BoxStyle) -> bool {
    style.position != Position::Static
}

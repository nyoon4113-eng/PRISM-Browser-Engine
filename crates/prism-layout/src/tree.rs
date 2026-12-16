// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The box tree: the boxes layout places, built from the Tiny DOM and
//! its styles. Most elements make one box; `display: none` makes none,
//! `display: contents` hands its children to its parent, and layout adds
//! anonymous boxes where CSS needs them: blocks around text next to
//! blocks, rows and cells around stray table parts, list markers.

use crate::style::{Align, BoxStyle, Display, LEFT, Lp, Position, Size, Space};
use prism_css::{Color, Prop, Styler, Value, kw};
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
    /// Replaced boxes: their natural width over height when known without
    /// a natural size (an `<svg>` with only a `viewBox`), else NaN.
    pub ratio: f32,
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
        };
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

/// The kind of box an element with this display makes.
fn kind_of(display: Display) -> Kind {
    match display {
        Display::Inline => Kind::Inline,
        Display::Flex => Kind::Flex,
        Display::Grid => Kind::Grid,
        Display::Table => Kind::Table,
        Display::RowGroup => Kind::RowGroup,
        Display::Row => Kind::Row,
        Display::Cell => Kind::Cell,
        Display::Caption => Kind::Caption,
        _ => Kind::Block,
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
}

impl Builder<'_> {
    fn add(&mut self, kind: Kind, node: Option<NodeId>, style: Arc<BoxStyle>, parent: u32) -> u32 {
        let id = self.boxes.list.len() as u32;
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
            ratio: f32::NAN,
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
        if style.display == Display::Contents {
            for child in dom.children(node) {
                self.node(child, parent);
            }
            return;
        }
        let style = self.blockify(parent, style);
        if name == "br" {
            self.add(Kind::Break, Some(node), style, parent);
            return;
        }
        // Pictures do not load yet. Like Chrome with an image that did not
        // load, an <img> with alt text shows the text in its place, after
        // a 16px "broken picture" icon floated to its left. An inline one
        // becomes an inline-block as wide as that, its width and height no
        // longer applying; one with a set width keeps its size and cuts
        // off what does not fit.
        let alt = dom.attr(node, "alt").filter(|a| !a.trim().is_empty());
        let sized = matches!(style.width, Size::Lp(_));
        if let (Some(alt), "img") = (alt, name)
            && (style.display == Display::Inline || sized)
        {
            self.alt_text(node, alt, &style, parent);
            return;
        }
        if name == "input"
            && let Some((text, placeholder)) = field_text(dom, node)
            && let Some(natural) = replaced(dom, node, name, self.images.get(&node))
        {
            self.field(node, (text, placeholder), &style, natural[0], parent);
            return;
        }
        if let Some(natural) = replaced(dom, node, name, self.images.get(&node)) {
            let b = self.add(Kind::Replaced, Some(node), style, parent);
            let d = &mut self.boxes.list[b as usize];
            d.natural = natural;
            if name == "svg" {
                d.ratio = view_ratio(dom, node);
                // An <svg> sized only by its viewBox has no natural size.
                if !d.ratio.is_nan() {
                    d.natural = [dom.attr(node, "width"), dom.attr(node, "height")]
                        .map(|a| a.and_then(svg_px).unwrap_or(f32::NAN));
                }
            }
            let flags = &mut self.boxes.list[b as usize].flags;
            if name == "input" && is_check(dom, node) {
                *flags |= CHECK;
            } else if matches!(name, "input" | "select") {
                *flags |= FIELD;
            }
            self.flag_out_of_flow(b);
            return;
        }
        let kind = kind_of(style.display);
        let list_item = style.list_item;
        if style.vertical != 0 && self.frame == 0 && kind != Kind::Inline {
            self.vertical(node, kind, style, parent);
            return;
        }
        let b = self.add(kind, Some(node), style, parent);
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
        self.pseudo(node, b, prism_css::BEFORE);
        for child in dom.children(node) {
            self.node(child, b);
        }
        self.pseudo(node, b, prism_css::AFTER);
        self.fix(b);
        self.boxes.ends[b as usize] = self.boxes.list.len() as u32;
    }

    /// A text field that shows its value, or else its placeholder in
    /// Chrome's gray: a block (an inline-block if the field is inline) of
    /// the field's width, holding one line of text cut off at its edges.
    fn field(
        &mut self,
        node: NodeId,
        (text, placeholder): (&str, bool),
        style: &Arc<BoxStyle>,
        width: f32,
        parent: u32,
    ) {
        let mut s = (**style).clone();
        if s.display == Display::Inline {
            (s.inline, s.display) = (true, Display::Block);
        }
        if s.width == Size::Auto {
            let edges = s.border[1] + s.border[3] + s.padding[1].px + s.padding[3].px;
            s.width = Size::Lp(Lp::px(width + if s.border_box { edges } else { 0.0 }));
        }
        s.clips = true;
        s.space = Space {
            collapse: true,
            join_lines: true,
            wrap: false,
        };
        let b = self.add(Kind::Block, Some(node), Arc::new(s), parent);
        self.flag_out_of_flow(b);
        let mut t = BoxStyle::anonymous(&self.boxes.list[b as usize].style, Display::Inline);
        if placeholder {
            let gray = Value::Color(Color::Rgba([117, 117, 117, 255]));
            t.css = Arc::new(t.css.with(Prop::Color, gray));
        }
        let range = self.text(text);
        let tb = self.add(Kind::Text, None, Arc::new(t), b);
        self.boxes.list[tb as usize].text = range;
        self.fix(b);
        self.boxes.ends[b as usize] = self.boxes.list.len() as u32;
    }

    /// The box that stands in for an `<img>` that did not load: see
    /// [`Builder::node`].
    fn alt_text(&mut self, node: NodeId, alt: &str, style: &Arc<BoxStyle>, parent: u32) {
        let mut s = (**style).clone();
        if s.display == Display::Inline {
            s.inline = true;
            (s.width, s.height, s.min_width, s.min_height) =
                (Size::Auto, Size::Auto, Size::Auto, Size::Auto);
            (s.max_width, s.max_height, s.ratio) = (Size::None, Size::None, None);
        } else {
            s.clips = true;
        }
        s.display = Display::Block;
        let b = self.add(Kind::Block, Some(node), Arc::new(s), parent);
        self.flag_out_of_flow(b);
        let mut icon = BoxStyle::anonymous(style, Display::Block);
        icon.float = LEFT;
        (icon.width, icon.height) = (Size::Lp(Lp::px(16.0)), Size::Lp(Lp::px(16.0)));
        let i = self.add(Kind::Block, None, Arc::new(icon), b);
        self.flag_out_of_flow(i);
        let range = self.text(alt);
        let text = Arc::new(BoxStyle::anonymous(style, Display::Inline));
        let t = self.add(Kind::Text, None, text, b);
        self.boxes.list[t as usize].text = range;
        self.fix(b);
        self.boxes.ends[b as usize] = self.boxes.list.len() as u32;
    }

    /// Flex and grid items are blocks, whatever their display.
    fn blockify(&self, parent: u32, style: Arc<BoxStyle>) -> Arc<BoxStyle> {
        let parent_kind = self.boxes.list[parent as usize].kind;
        if !matches!(parent_kind, Kind::Flex | Kind::Grid)
            || !(style.inline || style.display == Display::Inline)
        {
            return style;
        }
        let mut s = (*style).clone();
        s.inline = false;
        if s.display == Display::Inline {
            s.display = Display::Block;
        }
        Arc::new(s)
    }

    /// Adds the `::before` or `::after` box of `node`, if it has one, as
    /// the last child of `parent` (the box of `node`).
    fn pseudo(&mut self, node: NodeId, parent: u32, which: u8) {
        let Some((css, text)) = self.styler.pseudo(self.dom, node, which) else {
            return;
        };
        let style = self.blockify(parent, Arc::new(BoxStyle::new(css)));
        let kind = match style.display {
            Display::None | Display::Column | Display::Contents => return,
            // An empty table, as the "clearfix" trick makes, is a block
            // as tall as nothing; a table of text is close to a block too.
            Display::Table => Kind::Block,
            Display::RowGroup | Display::Row | Display::Cell | Display::Caption => Kind::Block,
            d => kind_of(d),
        };
        let b = self.add(kind, None, style.clone(), parent);
        self.flag_out_of_flow(b);
        if !text.is_empty() {
            let range = self.text(&text);
            let t = self.add(Kind::Text, None, style, b);
            self.boxes.list[t as usize].text = range;
        }
        self.fix(b);
        self.boxes.ends[b as usize] = self.boxes.list.len() as u32;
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

/// The width over height of an `<svg>`'s `viewBox`, NaN if it has none.
fn view_ratio(dom: &Dom, node: NodeId) -> f32 {
    let v: Vec<f32> = dom
        .attr(node, "viewBox")
        .or_else(|| dom.attr(node, "viewbox"))
        .unwrap_or("")
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    match v[..] {
        [_, _, w, h] if w > 0.0 && h > 0.0 => w / h,
        _ => f32::NAN,
    }
}

/// An `<svg>` width or height attribute in pixels: a plain number or
/// `px`. Other units and percentages come from CSS instead.
fn svg_px(v: &str) -> Option<f32> {
    let v = v.trim();
    v.strip_suffix("px")
        .unwrap_or(v)
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

/// The natural size of a replaced element, if `name` is one.
/// `width` and `height` attributes win over a known `image` size, and one
/// of them alone keeps the image's ratio.
fn replaced(dom: &Dom, node: NodeId, name: &str, image: Option<&[f32; 2]>) -> Option<[f32; 2]> {
    let size = |attr: &str| {
        dom.attr(node, attr)
            .and_then(|v| v.trim().trim_end_matches("px").parse::<f32>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .unwrap_or(f32::NAN)
    };
    let (w, h) = (size("width"), size("height"));
    let (w, h) = match image {
        Some(&[iw, ih]) if iw > 0.0 && ih > 0.0 => match (w.is_nan(), h.is_nan()) {
            (true, true) => (iw, ih),
            (false, true) => (w, w * ih / iw),
            (true, false) => (h * iw / ih, h),
            (false, false) => (w, h),
        },
        _ => (w, h),
    };
    Some(match name {
        "img" | "video" | "canvas" | "embed" | "object" | "svg" => {
            let default = if name == "img" { 0.0 } else { 150.0 };
            let w = if w.is_nan() && name != "img" {
                300.0
            } else {
                w
            };
            [w, if h.is_nan() { default } else { h }]
        }
        "iframe" => [
            if w.is_nan() { 300.0 } else { w },
            if h.is_nan() { 150.0 } else { h },
        ],
        // Check boxes and radio buttons are 13px squares, as in Chrome.
        "input" if is_check(dom, node) => [
            if w.is_nan() { 13.0 } else { w },
            if h.is_nan() { 13.0 } else { h },
        ],
        // Other fields: 21px tall is Chrome's, a 15px line of its 13.33px
        // field font with 1px padding and a 2px border above and below.
        "input" | "select" | "textarea" if dom.attr(node, "type") != Some("hidden") => {
            let w = if w.is_nan() {
                if name == "textarea" { 180.0 } else { 150.0 }
            } else {
                w
            };
            [
                w,
                if h.is_nan() {
                    if name == "textarea" { 36.0 } else { 21.0 }
                } else {
                    h
                },
            ]
        }
        "input" => [0.0, 0.0],
        _ => return None,
    })
}

/// The text a text field shows: its value, or else its placeholder (then
/// `true`). `None` for other kinds of `<input>` and for empty fields.
fn field_text(dom: &Dom, node: NodeId) -> Option<(&str, bool)> {
    let kind = dom
        .attr(node, "type")
        .unwrap_or("text")
        .to_ascii_lowercase();
    if !["text", "search", "email", "url", "tel", "number", ""].contains(&kind.as_str()) {
        return None;
    }
    let shown = |a: &str| dom.attr(node, a).filter(|v| !v.is_empty());
    match shown("value") {
        Some(value) => Some((value, false)),
        None => shown("placeholder").map(|p| (p, true)),
    }
}

/// Whether an input is a check box or a radio button.
fn is_check(dom: &Dom, node: NodeId) -> bool {
    dom.attr(node, "type")
        .is_some_and(|t| t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio"))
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

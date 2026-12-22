// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use prism_dom::{BELOW, Dom, LAYOUT, NodeId, NodeKind, PAINT, STYLE};

const ALL: u8 = STYLE | LAYOUT | PAINT;

/// The page as text, `name[attr=value](children)`, to compare trees briefly.
fn show(dom: &Dom, node: NodeId) -> String {
    let attrs: String = dom.attrs(node).map(|(n, v)| format!("[{n}={v}]")).collect();
    let children: Vec<String> = dom.children(node).map(|c| show(dom, c)).collect();
    let name = match dom.kind(node) {
        NodeKind::Text => format!("'{}'", dom.name(node)),
        _ => dom.name(node).to_owned(),
    };
    if children.is_empty() {
        format!("{name}{attrs}")
    } else {
        format!("{name}{attrs}({})", children.join(" "))
    }
}

fn body(dom: &Dom) -> String {
    show(dom, dom.document_element().expect("an <html> element"))
}

/// A list with three items, and no changes recorded.
fn list() -> (Dom, NodeId, [NodeId; 3]) {
    let mut dom = Dom::new();
    let ul = dom.create_element("ul");
    dom.append(Dom::ROOT, ul);
    let items = ["a", "b", "c"].map(|t| {
        let li = dom.create_element("li");
        let text = dom.create_text(t);
        dom.append(li, text);
        dom.append(ul, li);
        li
    });
    dom.take_changes();
    (dom, ul, items)
}

#[test]
fn builds_and_walks_the_tree() {
    let (dom, ul, [a, b, c]) = list();
    assert_eq!(body(&dom), "ul(li('a') li('b') li('c'))");
    assert_eq!(dom.parent(b), Some(ul));
    assert_eq!(
        (dom.first_child(ul), dom.last_child(ul)),
        (Some(a), Some(c))
    );
    assert_eq!(
        (dom.prev_sibling(b), dom.next_sibling(b)),
        (Some(a), Some(c))
    );
    let order: Vec<String> = dom
        .descendants(Dom::ROOT)
        .map(|n| dom.name(n).to_owned())
        .collect();
    assert_eq!(order, ["ul", "li", "a", "li", "b", "li", "c"]);
    assert_eq!(dom.descendants(c).count(), 1);
}

#[test]
fn inserts_moves_and_removes() {
    let (mut dom, ul, [a, b, c]) = list();
    let d = dom.create_element("hr");
    dom.insert(ul, d, Some(a));
    dom.insert(ul, c, Some(b));
    dom.remove(a);
    assert_eq!(body(&dom), "ul(hr li('c') li('b'))");
    assert_eq!(dom.parent(a), None);
    assert_eq!(dom.last_child(ul), Some(b));
    // A removed node keeps its own children and can come back.
    dom.append(ul, a);
    assert_eq!(body(&dom), "ul(hr li('c') li('b') li('a'))");
}

#[test]
#[should_panic(expected = "inside itself")]
fn a_node_cannot_go_inside_itself() {
    let (mut dom, ul, [a, ..]) = list();
    dom.append(a, ul);
}

#[test]
fn sets_and_replaces_attributes() {
    let (mut dom, ul, [a, b, _]) = list();
    dom.set_attr(a, "class", "one");
    dom.set_attr(b, "class", "two");
    // `a`'s run is no longer last, so adding to it moves it to the end.
    dom.set_attr(a, "id", "first");
    dom.set_attr(a, "class", "uno");
    assert_eq!(dom.attr(a, "class"), Some("uno"));
    assert_eq!(dom.attr(a, "id"), Some("first"));
    assert_eq!(dom.attr(b, "class"), Some("two"));
    assert_eq!(dom.attr(ul, "class"), None);
    assert_eq!(dom.attr(a, "title"), None);
    assert_eq!(
        dom.attrs(a).collect::<Vec<_>>(),
        [("class", "uno"), ("id", "first")]
    );
}

#[test]
fn words_are_stored_once() {
    let (dom, ..) = list();
    // #document, ul, li, and the three texts.
    assert_eq!(dom.words().len(), 6);
}

#[test]
fn loads_html() {
    let mut dom = Dom::from_html(
        "<!DOCTYPE html><!-- note --><html><body class=main>\
         <p id='x' hidden>Hi <b>there</b><br>you</p>\
         <img src=\"a.png\" alt=a/><script>if (a < b) {}</script>\
         </i><P>caps</p ></body></html>",
    );
    assert_eq!(
        body(&dom),
        "html(head body[class=main](p[id=x][hidden=]('Hi ' b('there') br 'you') \
         img[src=a.png][alt=a/] script('if (a < b) {}') p('caps')))"
    );
    assert!(dom.take_changes().is_empty());
}

/// The tree a page loads as. Every expected tree below is the one Servo's
/// html5ever builds for the same page.
fn tree(html: &str) -> String {
    body(&Dom::from_html(html))
}

#[test]
fn adds_the_elements_pages_leave_out() {
    assert_eq!(tree("Hello"), "html(head body('Hello'))");
    assert_eq!(tree(""), "html(head body)");
    assert_eq!(
        tree("<title>T</title><p>x"),
        "html(head(title('T')) body(p('x')))"
    );
    assert_eq!(
        tree("<table><tr><td>a<td>b<tr><td>c</table>"),
        "html(head body(table(tbody(tr(td('a') td('b')) tr(td('c'))))))"
    );
}

#[test]
fn closes_tags_the_page_left_open() {
    assert_eq!(
        tree("<p>One<p>Two<div>Three</div>"),
        "html(head body(p('One') p('Two') div('Three')))"
    );
    assert_eq!(
        tree("<ul><li>x<li>y</ul><dl><dt>t<dd>d<dt>t2</dl>"),
        "html(head body(ul(li('x') li('y')) dl(dt('t') dd('d') dt('t2'))))"
    );
    assert_eq!(
        tree("<h1>a<h2>b</h2><select><option>1<option>2</select>"),
        "html(head body(h1('a') h2('b') select(option('1') option('2'))))"
    );
}

#[test]
fn end_tags_stop_at_special_elements() {
    assert_eq!(
        tree("<span><button>x</span><i>y"),
        "html(head body(span(button('x' i('y')))))"
    );
}

#[test]
fn text_right_after_text_joins_it() {
    assert_eq!(tree("a<1b"), "html(head body('a<1b'))");
}

#[test]
fn tables_close_paragraphs_except_on_old_pages() {
    assert_eq!(
        tree("<!DOCTYPE html><p>x<table></table>"),
        "html(head body(p('x') table))"
    );
    assert_eq!(tree("<p>x<table></table>"), "html(head body(p('x' table)))");
}

#[test]
fn untangles_formatting_like_browsers() {
    assert_eq!(
        tree("<b>1<i>2</b>3</i>"),
        "html(head body(b('1' i('2')) i('3')))"
    );
    assert_eq!(tree("<p><b>x<p>y"), "html(head body(p(b('x')) p(b('y'))))");
    assert_eq!(
        tree("<a href=1>x<a href=2>y"),
        "html(head body(a[href=1]('x') a[href=2]('y')))"
    );
    assert_eq!(
        tree("<table><tr><td><b>x</td><td>y</table>"),
        "html(head body(table(tbody(tr(td(b('x')) td('y'))))))"
    );
    // At most three alike stay in effect.
    assert_eq!(
        tree("<div><font><font><font><font>x</div>y"),
        "html(head body(div(font(font(font(font('x'))))) font(font(font('y')))))"
    );
}

#[test]
fn decodes_character_references() {
    assert_eq!(
        tree("<p title=\"a&amp;b\">&lt;&copy;&#65;&#x42;&bogus;&"),
        "html(head body(p[title=a&b]('<©AB&bogus;&')))"
    );
}

#[test]
fn loads_broken_html_without_panicking() {
    for html in [
        "<",
        "<a",
        "<a href=",
        "<a href='x",
        "</",
        "<!--",
        "<script>x",
        "a<1b",
        "<p><p></div>",
    ] {
        let dom = Dom::from_html(html);
        assert!(dom.node_count() >= 1, "{html}");
    }
}

#[test]
fn an_edit_marks_what_it_makes_stale() {
    let (mut dom, ul, [a, b, _]) = list();
    let text = dom.first_child(b).expect("text");
    dom.set_text(text, "bee");
    assert_eq!(dom.dirty(text), LAYOUT | PAINT);
    assert_eq!(dom.dirty(b), BELOW);
    assert_eq!(dom.dirty(ul), BELOW);
    assert_eq!(dom.dirty(Dom::ROOT), BELOW);
    assert_eq!(dom.dirty(a), 0);

    dom.set_attr(a, "class", "x");
    assert_eq!(dom.dirty(a), ALL);
    assert_eq!(dom.take_changes(), [text, a]);
    for n in std::iter::once(Dom::ROOT).chain(dom.descendants(Dom::ROOT)) {
        assert_eq!(dom.dirty(n), 0);
    }
}

#[test]
fn tree_edits_mark_both_parents_and_the_moved_node() {
    let (mut dom, ul, [a, b, c]) = list();
    let ol = dom.create_element("ol");
    dom.append(Dom::ROOT, ol);
    dom.take_changes();
    dom.append(ol, b);
    assert_eq!(
        (dom.dirty(ul), dom.dirty(ol), dom.dirty(b)),
        (ALL, ALL | BELOW, ALL)
    );
    assert_eq!((dom.dirty(a), dom.dirty(c)), (0, 0));
    assert_eq!(dom.take_changes(), [ul, ol, b]);
    dom.remove(c);
    assert_eq!(dom.take_changes(), [ul]);
}

#[test]
fn a_pass_visits_only_what_changed() {
    let (mut dom, _, [a, _, c]) = list();
    let mut seen = Vec::new();
    dom.for_each_stale(STYLE, |n| seen.push(n));
    assert!(seen.is_empty());

    let text = dom.first_child(c).expect("text");
    dom.set_text(text, "sea");
    dom.set_attr(a, "class", "x");
    dom.for_each_stale(STYLE, |n| seen.push(n));
    assert_eq!(seen, [a]);
    seen.clear();
    dom.for_each_stale(LAYOUT, |n| seen.push(n));
    assert_eq!(seen, [a, text]);
}

#[test]
fn changes_inside_a_removed_node_are_cleared_too() {
    let (mut dom, ul, [a, ..]) = list();
    let text = dom.first_child(a).expect("text");
    dom.set_text(text, "ay");
    dom.remove(a);
    assert_eq!(dom.take_changes(), [text, ul]);
    assert_eq!(
        (dom.dirty(a), dom.dirty(text), dom.dirty(Dom::ROOT)),
        (0, 0, 0)
    );
}

#[test]
fn many_beams_can_read_one_page() {
    let dom = Dom::from_html(&"<p>one <a>two</a></p>".repeat(1000));
    let nodes: Vec<NodeId> = dom.descendants(Dom::ROOT).collect();
    // Each thread reads the shared page and writes only its own count.
    let mut counts = [0usize; 4];
    std::thread::scope(|s| {
        for (part, count) in nodes.chunks(nodes.len().div_ceil(4)).zip(&mut counts) {
            let dom = &dom;
            s.spawn(move || {
                *count = part
                    .iter()
                    .filter(|&&n| dom.kind(n) == NodeKind::Text)
                    .count()
            });
        }
    });
    assert_eq!(counts.iter().sum::<usize>(), 2000);
}

#[test]
fn the_style_column_holds_record_numbers_and_is_not_an_edit() {
    let (mut dom, ul, [a, ..]) = list();
    assert_eq!(dom.style(a), None);
    dom.set_style(a, 7);
    dom.set_style(ul, 7);
    assert_eq!((dom.style(a), dom.style(ul)), (Some(7), Some(7)));
    assert_eq!(dom.dirty(a), 0);
    assert!(dom.take_changes().is_empty());
}

#[test]
fn elements_are_found_by_id_and_by_row() {
    let dom = Dom::from_html("<p id=a>1</p><div><span id=b>2</span><i id=b>3</i></div>");
    let a = dom.element_by_id("a").expect("a");
    assert_eq!(dom.name(a), "p");
    let b = dom.element_by_id("b").expect("b");
    assert_eq!(dom.name(b), "span", "the first one in document order");
    assert_eq!(dom.element_by_id("c"), None);
    assert_eq!(dom.element_by_id(""), None);
    assert_eq!(dom.node_at(a.index() as u32), Some(a));
    assert_eq!(dom.node_at(dom.node_count() as u32), None);
}

#[test]
fn removed_elements_are_not_found_by_id() {
    let mut dom = Dom::from_html("<p id=a>1</p><div id=b><i id=c></i></div>");
    let a = dom.element_by_id("a").expect("a");
    dom.remove(a);
    assert_eq!(dom.element_by_id("a"), None);
    let b = dom.element_by_id("b").expect("b");
    dom.remove(b);
    assert_eq!(dom.element_by_id("c"), None, "its parent left the page");
}

#[test]
fn the_same_id_twice_finds_the_first_in_document_order() {
    let mut dom = Dom::from_html("<p id=a>1</p><p id=b>2</p>");
    let late = dom.create_element("i");
    dom.set_attr(late, "id", "b");
    dom.insert(Dom::ROOT, late, dom.first_child(Dom::ROOT));
    assert_eq!(
        dom.element_by_id("b"),
        Some(late),
        "made last, but first in the page"
    );
    let unattached = dom.create_element("u");
    dom.set_attr(unattached, "id", "a");
    assert_eq!(dom.name(dom.element_by_id("a").expect("a")), "p");
}

#[test]
fn keeps_comments_doctypes_templates_and_svg() {
    use prism_dom::Namespace;
    let dom = Dom::from_html(
        "<!DOCTYPE html PUBLIC \"-//W3C//DTD HTML 4.01//EN\"><!--top--><p>a<!--in-->b\
         <svg><clipPath/></svg><template><i>t</i></template></p>",
    );
    let doctype = dom.first_child(Dom::ROOT).expect("a doctype");
    assert_eq!(dom.kind(doctype), NodeKind::Doctype);
    assert_eq!(dom.name(doctype), "html");
    assert_eq!(
        dom.doctype_ids(doctype),
        (Some("-//W3C//DTD HTML 4.01//EN"), None)
    );
    let comment = dom.next_sibling(doctype).expect("a comment");
    assert_eq!(
        (dom.kind(comment), dom.name(comment)),
        (NodeKind::Comment, "top")
    );
    let p = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.name(n) == "p")
        .expect("a <p>");
    let kinds: Vec<NodeKind> = dom.children(p).map(|c| dom.kind(c)).collect();
    use NodeKind::{Comment, Element, Text};
    assert_eq!(kinds, [Text, Comment, Text, Element, Element]);
    let svg = dom.children(p).nth(3).expect("the <svg>");
    let clip = dom.first_child(svg).expect("the <clipPath>");
    assert_eq!(dom.namespace(svg), Namespace::Svg);
    assert_eq!(
        (dom.name(clip), dom.namespace(clip)),
        ("clipPath", Namespace::Svg)
    );
    let template = dom.children(p).nth(4).expect("the <template>");
    assert_eq!(
        dom.first_child(template),
        None,
        "its contents aren't children"
    );
    let content = dom.template_content(template).expect("its contents");
    assert_eq!(dom.kind(content), NodeKind::Fragment);
    assert_eq!(dom.name(dom.first_child(content).expect("an <i>")), "i");
}

#[test]
fn keeps_processing_instructions() {
    let dom = Dom::from_html("<body><?php echo 1?><?xml no?>");
    let body = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.name(n) == "body")
        .expect("a <body>");
    let pi = dom.first_child(body).expect("the instruction");
    assert_eq!(dom.kind(pi), NodeKind::ProcessingInstruction);
    assert_eq!((dom.name(pi), dom.pi_data(pi)), ("php", "echo 1"));
    // A target starting with "xml" is a comment, as the spec says.
    let comment = dom.next_sibling(pi).expect("a comment");
    assert_eq!(
        (dom.kind(comment), dom.name(comment)),
        (NodeKind::Comment, "?xml no?")
    );
}

#[test]
fn reads_a_fragment_in_its_context() {
    use prism_dom::Namespace;
    // In a <tr>, a cell needs no table around it.
    let (dom, root) = Dom::from_html_fragment("<td>a<td>b", "tr", Namespace::Html, false);
    assert_eq!(
        show(&dom, root),
        "#fragment(td('a') td('b'))".replace("#fragment", dom.name(root))
    );
    // In a <textarea>, tags are text.
    let (dom, root) = Dom::from_html_fragment("<b>x", "textarea", Namespace::Html, false);
    assert_eq!(
        dom.kind(dom.first_child(root).expect("text")),
        NodeKind::Text
    );
}

#[test]
fn scripting_changes_how_noscript_reads() {
    let page = "<body><noscript><p>x</noscript>";
    let off = body(&Dom::from_html_scripting(page, false));
    let on = body(&Dom::from_html_scripting(page, true));
    assert_eq!(off, "html(head body(noscript(p('x'))))");
    assert_eq!(on, "html(head body(noscript('<p>x')))");
}

/// Pages where checking against html5ever found a rule PRISM had wrong.
#[test]
fn rules_the_html5ever_checker_found() {
    // A select is a scope, so a <p> outside it is not "in scope" and a
    // block inside the select stays there.
    assert_eq!(tree("<p><select><div>"), "html(head body(p(select(div))))");
    // In a template's column group, letters are dropped one at a time,
    // so the space between them stays.
    let dom = Dom::from_html("<template><col>x y</template>");
    let template = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.name(n) == "template")
        .expect("a <template>");
    let content = dom.template_content(template).expect("its contents");
    assert_eq!(
        show(&dom, content),
        format!("{}(col ' ')", dom.name(content))
    );
    // An option inside the selectedcontent is not wiped by its own copy.
    assert_eq!(
        tree("<select><selectedcontent><option>a"),
        "html(head body(select(selectedcontent(option('a')))))"
    );
}

#[test]
fn pages_are_written_as_html_and_read_back() {
    let html = "<p class=\"a &quot;b&quot;\">1 &lt; 2 &amp;&nbsp;<br><b>x</b></p><!--c-->\
                <script>if (1 < 2) {}</script><template><i>t</i></template>";
    let mut dom = Dom::from_html(html);
    let body = dom
        .descendants(Dom::ROOT)
        .find(|&n| dom.name(n) == "body")
        .expect("a body");
    assert_eq!(dom.inner_html(body), html);
    let p = dom.first_child(body).expect("the p");
    assert_eq!(dom.text_content(p), "1 < 2 &\u{a0}x");
    // Reading it back into the page gives the same nodes.
    let copy = dom.fragment_from_html(html, body);
    assert_eq!(dom.inner_html(copy), html);
    let twin = dom.clone_node(body, true);
    assert_eq!(dom.outer_html(twin), format!("<body>{html}</body>"));
    assert_eq!(dom.parent(twin), None);
    let shallow = dom.clone_node(p, false);
    assert_eq!(dom.outer_html(shallow), "<p class=\"a &quot;b&quot;\"></p>");
}

#[test]
fn table_cells_are_read_where_they_belong() {
    let mut dom = Dom::from_html("<table><tr id=r></table>");
    let row = dom.element_by_id("r").expect("the row");
    let made = dom.fragment_from_html("<td>1<td>2", row);
    assert_eq!(dom.inner_html(made), "<td>1</td><td>2</td>");
}

#[test]
fn attributes_can_be_taken_away() {
    let mut dom = Dom::from_html("<p id=a class='x y' title=t>");
    let p = dom.element_by_id("a").expect("the p");
    dom.take_changes();
    dom.remove_attr(p, "missing");
    assert!(dom.take_changes().is_empty());
    dom.remove_attr(p, "class");
    dom.remove_attr(p, "id");
    assert_eq!(dom.take_changes(), [p]);
    assert_eq!(dom.outer_html(p), "<p title=\"t\"></p>");
    assert_eq!((dom.id(p), dom.classes(p).count()), (None, 0));
    assert_eq!(dom.element_by_id("a"), None);
}

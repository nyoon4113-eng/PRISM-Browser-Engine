// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Scripts reading and changing the page.
#![cfg(feature = "js")]

use prism_engine::{Engine, Parts};
use prism_layout::Fixed;
use std::sync::Arc;

/// Opens `html` and returns the engine and what its scripts printed.
fn open(html: &str) -> (Engine, Vec<String>) {
    let parts = Parts {
        shaper: Arc::new(Fixed),
        beams: false,
        script: Some(prism_engine::glow()),
    };
    let mut engine = Engine::new(parts, [400.0, 300.0]);
    engine.load(html);
    let console = engine.take_console();
    (engine, console)
}

/// What `script` prints on a page with `body` as its body.
fn run(body: &str, script: &str) -> Vec<String> {
    open(&format!(
        "<!DOCTYPE html><title> A  page </title><style>body{{margin:0}}</style>\
         <body>{body}<script>{script}</script>"
    ))
    .1
}

#[test]
fn a_change_shows_in_the_next_frame() {
    let (mut engine, _) = open("<body style='margin:0'><p id=p>one</p>");
    let before = engine.frame().glyphs.len();
    engine
        .run_script(
            "const li = document.createElement('div');
             li.textContent = 'two more';
             document.body.appendChild(li);
             document.getElementById('p').style.backgroundColor = '#ff0000';",
        )
        .expect("runs");
    let list = engine.frame();
    assert!(list.glyphs.len() > before);
    let red = |i: &prism_paint::Item| matches!(i.kind, prism_paint::ItemKind::Fill(c) if c == [255, 0, 0, 255]);
    assert!(list.items.iter().any(red));
}

#[test]
fn layout_answers_follow_changes() {
    let out = run(
        "<div id=a>x</div><div id=b>y</div>",
        "const a = document.getElementById('a'), b = document.getElementById('b');
         a.style.height = '40px';
         console.log(b.offsetTop, a.style.height, a.getAttribute('style'));
         a.style.height = 'tall';
         a.hidden = true;
         console.log(b.offsetTop, a.offsetHeight, a.style.height);
         a.hidden = false; a.style.height = '';
         a.className = 'big';
         document.head.insertAdjacentHTML('beforeend', '<style>.big{height:70px}</style>');
         console.log(b.offsetTop, getComputedStyle(a).height, getComputedStyle(a).display);",
    );
    assert_eq!(out, ["40 40px height: 40px;", "0 0 40px", "70 70px block"]);
}

#[test]
fn nodes_are_found_and_walked() {
    let out = run(
        "<ul id=u><li class='x y'>1</li> <li>2</li><!--c--></ul>",
        "const u = document.querySelector('ul');
         console.log(u === document.getElementById('u'), u.nodeName, u.nodeType, u.children.length, u.childNodes.length);
         console.log(u.firstElementChild.nextElementSibling.textContent, u.lastChild.nodeType, u.lastChild.data);
         console.log(document.querySelectorAll('li').length, u.getElementsByClassName('y x').length, u.getElementsByTagName('LI').length);
         console.log(u.firstChild.closest('#u') === u, u.firstChild.matches('.x'), u.contains(u.firstChild), u.querySelector('b'));
         console.log(document.title, document.body.tagName, document.documentElement.parentNode === document, u.parentElement === document.body);
         try { u.querySelector('li[') } catch (e) { console.log(e.name) }
         console.log(u.firstChild.body, document.body.data, window === globalThis);",
    );
    assert_eq!(
        out,
        [
            "true UL 1 2 4",
            "2 8 c",
            "2 1 2",
            "true true true null",
            "A page BODY true true",
            "SyntaxError",
            "undefined undefined true",
        ]
    );
}

#[test]
fn nodes_are_made_moved_and_taken_out() {
    let out = run(
        "<div id=d><b>1</b><i>2</i></div>",
        "const d = document.getElementById('d'), html = () => console.log(d.innerHTML);
         const [b, i] = [d.firstChild, d.lastChild];
         d.insertBefore(i, b); html();
         d.append(b, ' & ', document.createElement('br')); html();
         d.removeChild(i); b.after('x'); html();
         b.replaceWith(i, b); html();
         const f = document.createDocumentFragment(); f.append('p', 'q'); d.replaceChildren(f); html();
         console.log(f.childNodes.length, b.parentNode, b.isConnected, d.isConnected);
         d.innerHTML = '<td>a<p>b'; html();
         const twin = d.cloneNode(true); console.log(twin.outerHTML, twin.isConnected);
         d.textContent = '<b>'; html();
         try { d.firstChild.appendChild(b) } catch (e) { console.log(e.name) }
         try { d.appendChild(document.body) } catch (e) { console.log(e.name) }
         try { d.removeChild(b) } catch (e) { console.log(e.name) }
         try { d.appendChild('b') } catch (e) { console.log(e.name) }
         d.outerHTML = '<hr>'; console.log(document.body.firstChild.tagName);"
            .replace("const [b, i] = [d.firstChild, d.lastChild]", "const b = d.firstChild, i = d.lastChild")
            .as_str(),
    );
    assert_eq!(
        out,
        [
            "<i>2</i><b>1</b>",
            "<i>2</i><b>1</b> &amp; <br>",
            "<b>1</b>x &amp; <br>",
            "<i>2</i><b>1</b>x &amp; <br>",
            "pq",
            "0 null false true",
            "a<p>b</p>",
            "<div id=\"d\">a<p>b</p></div> false",
            "&lt;b&gt;",
            "HierarchyRequestError",
            "HierarchyRequestError",
            "NotFoundError",
            "TypeError",
            "HR",
        ]
    );
}

#[test]
fn attributes_classes_and_data() {
    let out = run(
        "<a id=a href=/x class='one two' data-user-id=7>x</a>",
        "const a = document.getElementById('a');
         a.classList.add('three', 'one'); a.classList.remove('two');
         console.log(a.className, a.classList.contains('three'), a.classList.toggle('one'), a.classList.length);
         console.log(a.dataset.userId, a.dataset.nothing); a.dataset.userName = 'n';
         a.setAttribute('TITLE', 'T'); a.removeAttribute('href');
         console.log(a.outerHTML, a.title, a.href === '', a.hasAttribute('title'));
         a.style.setProperty('--gap', '3px'); a.style.cssFloat = 'left';
         console.log(a.style.cssText, a.style.getPropertyValue('--gap'), a.style.nothing, a.style.color === '');
         a.mine = 5; console.log(document.getElementById('a').mine, a.style === a.style);
         a.offsetWidth = 1; a.tagName = 'B'; console.log(a.tagName);",
    );
    assert_eq!(
        out,
        [
            "one three true false 1",
            "7 undefined",
            "<a id=\"a\" class=\"three\" data-user-id=\"7\" data-user-name=\"n\" title=\"T\">x</a> T true true",
            "--gap: 3px; float: left; 3px undefined true",
            "5 true",
            "A",
        ]
    );
}

#[test]
fn noscript_parts_do_not_show_where_scripts_run() {
    let out = run(
        "<noscript id=n><p>Turn on JavaScript</p></noscript><p id=p style='margin:0'>x</p>",
        "console.log(document.getElementById('p').offsetTop, document.getElementById('n').offsetHeight)",
    );
    assert_eq!(out, ["0 0"]);
}

#[test]
fn node_objects_are_freed_and_made_again() {
    let out = run(
        "<p id=p>x</p>",
        "document.getElementById('p').kept = 1;
         let n = 0;
         for (let i = 0; i < 200000; i++) { const t = document.createTextNode('t'); n += t.nodeType }
         console.log(n, document.getElementById('p').kept, document.body.firstChild.kept);",
    );
    assert_eq!(out, ["600000 1 1"]);
}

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

#[test]
fn a_click_reaches_the_listeners_around_it() {
    let (mut engine, out) = open(
        "<!DOCTYPE html><style>body{margin:0}button{display:block;width:90px;height:20px}</style>
         <div id=d onclick='console.log(\"attribute\", this.id, event.type)'><button id=b>Go</button></div>
         <a id=a href='/x'>link</a><details id=s><summary>more</summary>text</details>
         <script>
           var b = document.getElementById('b'), log = [];
           const at = (name) => (e) => { log.push(name + (e.currentTarget === b ? '!' : '')) };
           window.addEventListener('click', at('window down'), true);
           document.addEventListener('click', at('document'));
           b.addEventListener('click', at('button'));
           b.addEventListener('click', at('once'), { once: true });
           b.onclick = (e) => { log.push('on ' + e.clientX + ' ' + e.target.id); b.textContent = 'Clicked' };
           const gone = at('gone'); b.addEventListener('click', gone); b.removeEventListener('click', gone);
           b.addEventListener('click', () => { throw new Error('oops') });
           window.addEventListener('load', () => console.log('load', document.readyState));
           document.addEventListener('DOMContentLoaded', () => console.log('ready', document.readyState));
         </script>",
    );
    assert_eq!(out, ["ready interactive", "load complete"]);
    engine.frame();
    assert!(!engine.changed());
    assert_eq!(engine.click(10.0, 10.0, 0.0), None);
    assert!(engine.changed());
    engine.click(10.0, 10.0, 0.0);
    engine
        .run_script("console.log(log.join(', '), b.textContent)")
        .expect("runs");
    let out = engine.take_console();
    assert_eq!(out.len(), 5, "{out:?}");
    assert_eq!(out[1], "attribute d click");
    // One listener failing does not stop the others.
    assert!(out[0].contains("oops"), "{out:?}");
    assert_eq!(
        out[4],
        "window down, on 10 b, button!, once!, document, \
         window down, on 10 b, button!, document Clicked"
    );
}

#[test]
fn the_usual_thing_follows_unless_the_page_says_no() {
    let (mut engine, _) = open(
        "<!DOCTYPE html><style>body{margin:0}a,summary{display:block;height:20px}</style>
         <a href='/x'>one</a><a id=n href='/y'>two</a><details id=s><summary>more</summary>text</details>
         <script>document.getElementById('n').addEventListener('click', e => e.preventDefault())</script>",
    );
    assert_eq!(engine.click(5.0, 5.0, 0.0).as_deref(), Some("/x"));
    assert_eq!(engine.click(5.0, 25.0, 0.0), None);
    let open = "console.log(document.getElementById('s').open)";
    for want in ["true", "false"] {
        assert_eq!(engine.click(5.0, 45.0, 0.0), None);
        engine.run_script(open).expect("runs");
        assert_eq!(engine.take_console(), [want]);
    }
}

#[test]
fn timers_run_when_they_are_due() {
    let (mut engine, _) = open(
        "<p id=p>x</p><script>
           let n = 0;
           setTimeout((a, b) => console.log('later', a + b), 50, 1, 2);
           setTimeout(() => console.log('first'), 10);
           const stop = setTimeout(() => console.log('never'), 20);
           clearTimeout(stop);
           const each = setInterval(() => { n++; console.log('each', n); if (n === 2) clearInterval(each) }, 30);
           requestAnimationFrame((t) => { console.log('frame', t > 0); document.getElementById('p').textContent = 'moved' });
         </script>",
    );
    engine.frame();
    assert_eq!(engine.next_tick(), Some(10.0));
    engine.tick(5.0);
    assert!(engine.take_console().is_empty() && !engine.changed());
    engine.tick(20.0);
    assert_eq!(engine.take_console(), ["first", "frame true"]);
    assert!(engine.changed());
    engine.tick(60.0);
    assert_eq!(engine.take_console(), ["each 1", "later 3"]);
    engine.tick(90.0);
    assert_eq!(engine.take_console(), ["each 2"]);
    assert_eq!(engine.next_tick(), None);
}

#[test]
fn scripts_send_events_of_their_own() {
    let out = run(
        "<div id=a><b id=b></b></div>",
        "const a = document.getElementById('a'), b = document.getElementById('b');
         a.addEventListener('hello', (e) => { console.log(e.detail, e.target === b, e instanceof Event); e.preventDefault() });
         console.log(b.dispatchEvent(new CustomEvent('hello', { bubbles: true, cancelable: true, detail: 7 })));
         console.log(b.dispatchEvent(new Event('hello')));
         a.addEventListener('click', (e) => console.log('clicked'));
         b.addEventListener('click', (e) => e.stopPropagation()); a.click(); b.click();
         try { Event('x') } catch (e) { console.log(e.name) }",
    );
    assert_eq!(
        out,
        ["7 true true", "false", "true", "clicked", "TypeError"]
    );
}

#[test]
fn the_words_on_a_page_can_be_read() {
    let (engine, _) = open(
        "<title>No</title><style>p { color: red }</style><h1>Blue  jay</h1>
         <p>A <b>bird</b>.</p><script>var no</script><p>End</p>",
    );
    assert_eq!(engine.text(1000), "Blue jay\nA\nbird\n.\nEnd\n");
    assert_eq!(engine.text(1), "Blue jay\n");
}

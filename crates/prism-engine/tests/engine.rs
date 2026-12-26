// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine: pages through every stage, scripts plugged in, and style
//! and layout run only when something changed.

use prism_engine::{Engine, Parts, Script, ScriptMaker, Window};
use prism_layout::{Fixed, Font, Metrics, Run, Shaped, Shaper};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The fixed-width shaper, counting the paragraphs it shapes, so a test
/// can tell whether a layout pass ran.
#[derive(Default)]
struct Counting(AtomicUsize);

impl Counting {
    fn count(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }
}

impl Shaper for Counting {
    fn shape(&self, text: &str, runs: &[Run], rtl: bool) -> Shaped {
        self.0.fetch_add(1, Ordering::Relaxed);
        Fixed.shape(text, runs, rtl)
    }
    fn metrics(&self, font: &Font) -> Metrics {
        Fixed.metrics(font)
    }
}

fn engine(script: Option<ScriptMaker>) -> (Engine, Arc<Counting>) {
    let shaper = Arc::new(Counting::default());
    let parts = Parts {
        shaper: shaper.clone(),
        beams: false,
        script,
    };
    (Engine::new(parts, [400.0, 300.0]), shaper)
}

#[test]
fn a_page_goes_through_every_stage() {
    let (mut engine, _) = engine(None);
    engine.load("<body style='background: #123'><p style='color: red'>Hello</p>");
    let list = engine.frame();
    assert_eq!(list.size, [400.0, 300.0]);
    assert!(!list.items.is_empty() && !list.glyphs.is_empty());
}

#[test]
fn scripts_find_elements_and_read_their_layout() {
    let (mut engine, _) = engine(Some(prism_engine::glow()));
    engine.load(
        "<div id=box style='width: 120px; height: 30px; border: 5px solid; padding: 2px'></div>
         <script>
           const b = document.getElementById('box');
           console.log(b.offsetWidth, b.offsetHeight, b.clientWidth, b.clientHeight);
           const r = b.getBoundingClientRect();
           console.log(r.left, r.top, b.offsetLeft, document.getElementById('none'));
         </script>",
    );
    assert_eq!(engine.take_console(), ["134 44 124 34", "8 8 8 null"]);
}

#[test]
fn layout_runs_once_however_often_scripts_read_it() {
    let (mut engine, shaper) = engine(Some(prism_engine::glow()));
    engine.load("<p id=p>text</p>");
    assert_eq!(shaper.count(), 0, "nothing is laid out until it is needed");
    let read = "let w = 0; for (let i = 0; i < 1000; i++) w += document.getElementById('p').offsetWidth; console.log(w)";
    engine.run_script(read).expect("runs");
    let one_pass = shaper.count();
    assert!(one_pass > 0);
    engine.frame();
    engine.run_script(read).expect("runs");
    assert_eq!(
        shaper.count(),
        one_pass,
        "the page and window did not change"
    );
    assert_eq!(engine.take_console(), ["384000", "384000"]);
}

#[test]
fn a_new_window_size_lays_the_page_out_again() {
    let (mut engine, shaper) = engine(Some(prism_engine::glow()));
    engine.load("<div id=a style='width: 50%'>x</div>");
    let read = "console.log(document.getElementById('a').offsetWidth)";
    engine.run_script(read).expect("runs");
    let one_pass = shaper.count();
    engine.resize([400.0, 300.0]);
    engine.run_script(read).expect("runs");
    assert_eq!(shaper.count(), one_pass, "the same size changes nothing");
    engine.resize([800.0, 300.0]);
    engine.run_script(read).expect("runs");
    assert_eq!(shaper.count(), 2 * one_pass);
    assert_eq!(engine.take_console(), ["192", "192", "392"]);
}

#[test]
fn failing_scripts_report_and_the_rest_still_run() {
    let (mut engine, _) = engine(Some(prism_engine::glow()));
    engine.load(
        "<script>var n = 1; missing()</script>
         <script>console.log('second', n)</script>
         <script type=module>console.log('modules come last', import.meta.url)</script>
         <script src=a.js>console.log('fetched scripts wait')</script>
         <script type='TEXT/JavaScript'>console.log('third')</script>",
    );
    let console = engine.take_console();
    assert_eq!(console.len(), 4, "{console:?}");
    assert!(console[0].contains("missing is not defined"), "{console:?}");
    assert_eq!(
        console[1..],
        ["second 1", "third", "modules come last about:blank"]
    );
}

#[test]
fn each_page_gets_a_fresh_script_engine() {
    let (mut engine, _) = engine(Some(prism_engine::glow()));
    engine.load("<script>var left = 'behind'</script>");
    engine.load("<script>console.log(typeof left)</script>");
    assert_eq!(engine.take_console(), ["undefined"]);
}

#[test]
fn without_a_script_engine_scripts_do_not_run() {
    let (mut engine, _) = engine(None);
    engine.load("<script>console.log('hi')</script>");
    assert!(engine.take_console().is_empty());
    assert_eq!(engine.run_script("console.log('hi')"), Ok(()));
}

/// Any engine that implements `Script` plugs in the same way as Glow.
struct Echo(Window);

impl Script for Echo {
    fn run(&mut self, source: &str) -> Result<(), String> {
        let id = source.trim();
        let node = self.0.element_by_id(id).ok_or("no such element")?;
        let [x, y, w, h] = self.0.rect(node).ok_or("no box")?;
        self.0.print(&format!("{id}: {x} {y} {w} {h}"));
        Ok(())
    }
}

#[test]
fn other_script_engines_plug_in_the_same_way() {
    let echo: ScriptMaker = Box::new(|w: Window| Box::new(Echo(w)) as Box<dyn Script>);
    let (mut engine, _) = engine(Some(echo));
    engine.load("<div id=a style='height: 10px'></div><script>a</script><script>b</script>");
    assert_eq!(engine.take_console(), ["a: 8 8 384 10", "no such element"]);
}

/// After every kind of change, a page styled only where it changed looks the
/// same as one styled from scratch (which a new window size asks for).
#[test]
fn changes_are_styled_as_if_from_scratch() {
    let (mut engine, _) = engine(Some(prism_engine::glow()));
    engine.load(
        "<style id=s>.a { color: red } .b > p { margin-left: 9px } .a + .c { font-size: 30px }
           li:first-child { color: blue } li:last-child { font-weight: bold }
           .d .e { display: none } [data-x='1'] { padding: 4px } #t { width: 90px }</style>
         <div id=box class=b><p id=p class=a>One</p><p id=q class=c>Two</p></div>
         <ul id=list><li>1<li>2<li>3</ul><div id=out class=d><b id=e>Bold</b></div><div id=t>T</div>",
    );
    engine.frame();
    let changes = [
        "document.getElementById('p').setAttribute('class', 'c')",
        "document.getElementById('q').setAttribute('class', 'a c')",
        "document.getElementById('box').setAttribute('class', '')",
        "document.getElementById('e').setAttribute('class', 'e')",
        "document.getElementById('out').setAttribute('class', '')",
        "document.getElementById('q').setAttribute('data-x', '1')",
        "document.getElementById('p').setAttribute('style', 'color: green; height: 50px')",
        "const li = document.createElement('li'); li.textContent = '4'; document.getElementById('list').appendChild(li)",
        "document.getElementById('list').firstChild.remove()",
        "document.getElementById('q').textContent = 'Three words here'",
        "document.getElementById('s').textContent = '.a { color: purple } p { padding: 3px }'",
        "document.getElementById('p').setAttribute('id', 't')",
        "document.getElementById('s').remove()",
    ];
    for change in changes {
        engine.run_script(change).expect(change);
        let quick = engine.frame();
        engine.resize([401.0, 300.0]);
        engine.frame();
        engine.resize([400.0, 300.0]);
        assert_eq!(quick, engine.frame(), "after {change}");
    }
}

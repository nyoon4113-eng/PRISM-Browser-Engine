// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The host interface: running scripts, calling functions, node handles
//! and the Refraction layout query.

mod common;

use prism_js::{JsError, Layout, Options, TrailLevel, Value};

#[test]
fn refraction_asks_the_host_with_the_right_node_and_question() {
    let (mut vm, host) = common::engine(Options::default());
    let a = vm.node(3);
    let b = vm.node(8);
    vm.set_global("a", a);
    vm.set_global("b", b);
    vm.run(
        "console.log(a.offsetWidth, b.offsetHeight, a.clientWidth, b.scrollTop);
         const r = b.getBoundingClientRect();
         console.log(r.x, r.y, r.width, r.height, r.top, r.left, r.right, r.bottom);
         console.log(a.offsetLeft + a.offsetTop, typeof a, a.nothing);",
    )
    .expect("runs");
    assert_eq!(
        *host.calls.borrow(),
        vec![
            (3, Layout::OffsetWidth),
            (8, Layout::OffsetHeight),
            (3, Layout::ClientWidth),
            (8, Layout::ScrollTop),
            (8, Layout::BoundingRect),
            (3, Layout::OffsetLeft),
            (3, Layout::OffsetTop),
        ]
    );
    assert_eq!(*host.out.borrow(), "30 5 30 2\n1 2 80 5 2 1 81 7\n3 object undefined\n");
}

#[test]
fn every_layout_property_goes_through_refraction() {
    let names = [
        ("offsetWidth", Layout::OffsetWidth),
        ("offsetHeight", Layout::OffsetHeight),
        ("offsetTop", Layout::OffsetTop),
        ("offsetLeft", Layout::OffsetLeft),
        ("clientWidth", Layout::ClientWidth),
        ("clientHeight", Layout::ClientHeight),
        ("scrollWidth", Layout::ScrollWidth),
        ("scrollHeight", Layout::ScrollHeight),
        ("scrollTop", Layout::ScrollTop),
        ("scrollLeft", Layout::ScrollLeft),
    ];
    for (name, q) in names {
        let (mut vm, host) = common::engine(Options::default());
        let n = vm.node(1);
        vm.set_global("el", n);
        vm.run(&format!("el.{name}; el['{name}']")).expect("runs");
        assert_eq!(*host.calls.borrow(), vec![(1, q), (1, q)], "{name}");
    }
}

#[test]
fn layout_is_not_asked_for_plain_objects() {
    let (mut vm, host) = common::engine(Options::default());
    vm.run("const o = { offsetWidth: 4 }; o.offsetWidth; o.offsetHeight").expect("runs");
    assert!(host.calls.borrow().is_empty());
}

#[test]
fn rust_can_call_javascript_functions() {
    let (mut vm, _) = common::engine(Options::default());
    vm.run("function add(a, b) { return a + b } function boom() { throw new TypeError('bad') }")
        .expect("runs");
    let add = vm.global("add");
    let r = vm.call(add, Value::UNDEFINED, &[Value::num(2.0), Value::num(40.0)]);
    assert_eq!(r.expect("returns").as_num(), 42.0);
    let s = vm.string("x");
    let r = vm.call(add, Value::UNDEFINED, &[s, Value::bool(true)]).expect("returns");
    assert_eq!(vm.display(r), "xtrue");
    let boom = vm.global("boom");
    let err = vm.call(boom, Value::UNDEFINED, &[]).unwrap_err();
    assert_eq!(err, JsError::Uncaught("TypeError: bad\n    at boom (line 1)".into()));
    let err = vm.call(Value::num(1.0), Value::UNDEFINED, &[]).unwrap_err();
    assert!(err.to_string().contains("is not a function"), "{err}");
}

#[test]
fn globals_and_results() {
    let (mut vm, _) = common::engine(Options::default());
    vm.set_global("n", Value::num(5.0));
    assert_eq!(vm.run("n * 2").expect("runs").as_num(), 10.0);
    assert!(vm.run("var x = 1").expect("runs") == Value::UNDEFINED);
    assert!(vm.global("missing") == Value::UNDEFINED);
    assert_eq!(common::eval("[1, 'a', { b: null }]"), "[ 1, 'a', { b: null } ]");
}

#[test]
fn uncaught_errors_show_a_stack_of_line_numbers() {
    let out = common::run(
        "function inner() {\n  throw new RangeError('too far')\n}\nfunction outer() {\n  inner()\n}\nouter()",
    );
    assert_eq!(
        out,
        "Uncaught RangeError: too far\n    at inner (line 2)\n    at outer (line 5)\n    at script (line 7)\n"
    );
    assert_eq!(common::run("throw 'plain'"), "Uncaught 'plain'\n");
    assert_eq!(common::run("throw { a: 1 }"), "Uncaught { a: 1 }\n");
    let stack = common::run(
        "const f = () => { throw new Error('e') }; try { f() } catch (e) { console.log(e.stack) }",
    );
    assert_eq!(stack, "Error: e\n    at f (line 1)\n    at script (line 1)\n");
}

#[test]
fn scripts_share_globals_but_not_lets() {
    let (mut vm, host) = common::engine(Options::default());
    vm.run("var g = 1; let l = 2; function f() { return g }").expect("runs");
    vm.run("console.log(g, typeof l, f())").expect("runs");
    assert_eq!(*host.out.borrow(), "1 undefined 1\n");
}

#[test]
fn document_finds_elements_through_the_host() {
    let (mut vm, host) = common::engine(Options::default());
    vm.run(
        "const el = document.getElementById('n7');
         console.log(el.offsetWidth, document.getElementById('nope'), typeof document);",
    )
    .expect("runs");
    assert_eq!(*host.calls.borrow(), vec![(7, Layout::OffsetWidth)]);
    assert_eq!(*host.out.borrow(), "70 null object\n");
}

#[test]
fn element_lookups_replay_without_the_host() {
    let source = "const a = document.getElementById('n3');
         const b = document.getElementById('missing');
         console.log(a.offsetWidth, b, document.getElementById('n4').offsetHeight)";
    let opts = Options { trail: TrailLevel::Summary, ..Options::default() };
    let (result, file) = prism_js::record(source, Box::new(common::Fake::default()), opts);
    result.expect("runs");
    assert_eq!(file.output, "30 null 5\n");
    prism_js::replay(source, &file).expect("replays exactly");
}

#[test]
fn questions_about_the_page_replay_without_it() {
    /// A page that says something different each time it is asked.
    struct Moody(u32);
    impl prism_js::Host for Moody {
        fn print(&mut self, _: &str) {}
        fn refract(&mut self, _: prism_js::NodeId, _: Layout) -> prism_js::Rect {
            Default::default()
        }
        fn page(&mut self, ask: prism_js::Ask) -> prism_js::Answer {
            self.0 += 1;
            match ask {
                prism_js::Ask::Kind(_) => prism_js::Answer::Number(1),
                prism_js::Ask::Select { .. } => prism_js::Answer::Nodes(vec![self.0, 9]),
                _ => prism_js::Answer::Text(format!("answer {}", self.0)),
            }
        }
    }
    let source = "const all = document.querySelectorAll('p');
         console.log(all.length, all[0].id, all[1].getAttribute('x'), all[1].textContent)";
    let opts = Options { trail: TrailLevel::Summary, ..Options::default() };
    let (result, file) = prism_js::record(source, Box::new(Moody(0)), opts);
    result.expect("runs");
    assert_eq!(file.output, "2 answer 3 answer 4 answer 5\n");
    prism_js::replay(source, &file).expect("replays exactly");
}

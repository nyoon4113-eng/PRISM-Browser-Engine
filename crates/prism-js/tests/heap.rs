// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The heap: garbage collection, shapes, closures and limits.

mod common;

use prism_js::{Abort, JsError, Options};

#[test]
fn collector_frees_garbage_and_keeps_what_is_reachable() {
    let (mut vm, host) = common::engine(Options::default());
    vm.run(
        "var keep = { list: [1, 2, 3], name: 'kept' };
         var cycle = {}; cycle.self = cycle;
         function churn() { for (let i = 0; i < 1000; i++) { const t = { i, s: 'x' + i }; t.me = t; } }
         churn();",
    )
    .expect("runs");
    let before = vm.live_objects();
    let (objs, strings) = vm.collect();
    assert!(objs >= 1000, "freed only {objs} objects");
    assert!(strings >= 1000, "freed only {strings} strings");
    assert_eq!(vm.live_objects(), before - objs);
    // A second collection finds nothing new to free.
    assert_eq!(vm.collect(), (0, 0));
    vm.run("console.log(keep.list.length, keep.name, cycle.self === cycle)").expect("runs");
    assert_eq!(*host.out.borrow(), "3 kept true\n");
}

#[test]
fn unreachable_cycles_are_freed() {
    let (mut vm, _) = common::engine(Options::default());
    vm.run("var a = {}; var b = { a }; a.b = b;").expect("runs");
    vm.collect();
    let live = vm.live_objects();
    vm.run("a = null; b = null;").expect("runs");
    let (objs, _) = vm.collect();
    assert_eq!(objs, 2);
    assert_eq!(vm.live_objects(), live - 2);
}

#[test]
fn collection_during_a_run_keeps_live_values() {
    // A small heap forces many collections in the middle of the loop.
    let out = common::run(
        "const keep = [];
         for (let i = 0; i < 20000; i++) {
           const o = { i, text: 'item ' + i };
           if (i % 1000 === 0) keep.push(o);
         }
         let sum = 0;
         for (let i = 0; i < keep.length; i++) sum += keep[i].i;
         console.log(keep.length, sum, keep[19].text);",
    );
    assert_eq!(out, "20 190000 item 19000\n");
}

#[test]
fn closures_keep_their_variables_alive() {
    let (mut vm, host) = common::engine(Options::default());
    vm.run(
        "function make() { let n = 0; const big = { data: 'secret' }; return () => ++n + big.data; }
         var f = make(); f();",
    )
    .expect("runs");
    vm.collect();
    vm.run("console.log(f(), f())").expect("runs");
    assert_eq!(*host.out.borrow(), "2secret 3secret\n");
}

#[test]
fn objects_built_the_same_way_share_a_shape() {
    let (mut vm, _) = common::engine(Options::default());
    vm.run(
        "function t(o) { return o.x }
         t({ x: 1, y: 2 }); t({ x: 3, y: 4 }); t({ x: 5, y: 6 });",
    )
    .expect("runs");
    let t = vm.functions().iter().find(|(_, n)| n == "t").expect("t").0;
    assert_eq!(vm.slot_feedback(t, 0).shapes.len(), 1);
    vm.run("t({ y: 1, x: 2 })").expect("runs");
    // The other order is another shape.
    assert_eq!(vm.slot_feedback(t, 0).shapes.len(), 2);
}

#[test]
fn many_properties_still_work() {
    assert_eq!(
        common::run(
            "const o = {}; for (let i = 0; i < 300; i++) o['p' + i] = i;
             let s = 0; for (let i = 0; i < 300; i++) s += o['p' + i];
             console.log(s, o.p299, o.p300)"
        ),
        "44850 299 undefined\n"
    );
}

#[test]
fn memory_limit_stops_the_script() {
    let opts = Options { memory_limit: 1 << 20, ..Options::default() };
    let (mut vm, _) = common::engine(opts);
    let r = vm.run("const a = []; while (true) a.push({ s: 'grow' + a.length });");
    assert_eq!(r.unwrap_err(), JsError::Aborted(Abort::OutOfMemory));
    let r = vm.run("let s = 'x'; while (true) s += s;");
    assert_eq!(r.unwrap_err(), JsError::Aborted(Abort::OutOfMemory));
}

#[test]
fn fuel_stops_endless_loops_and_cannot_be_caught() {
    let opts = Options { fuel: 10_000, ..Options::default() };
    let (mut vm, _) = common::engine(opts);
    let r = vm.run("try { while (true) {} } catch (e) {} finally { console.log('no') }");
    assert_eq!(r.unwrap_err(), JsError::Aborted(Abort::OutOfFuel));
}

#[test]
fn long_built_in_work_spends_fuel() {
    // About 40 loop steps, but 20 searches through 131,072 characters.
    let script = "let s = 'x'; for (let i = 0; i < 17; i++) s += s;
                  for (let i = 0; i < 20; i++) s.indexOf('y');";
    let small = Options { fuel: 10_000, ..Options::default() };
    let (mut vm, _) = common::engine(small);
    assert_eq!(vm.run(script).unwrap_err(), JsError::Aborted(Abort::OutOfFuel));
    let (mut vm, _) = common::engine(Options::default());
    assert!(vm.run(script).is_ok());
}

#[test]
fn deep_recursion_throws_a_range_error() {
    assert_eq!(
        common::run(
            "function f() { return f() } try { f() } catch (e) { console.log(e.name, e.message) }"
        ),
        "RangeError Maximum call stack size exceeded\n"
    );
}

/// Runs `source` and returns what it printed. Each script below collects
/// garbage at a moment that used to free a live object.
fn printed(source: &str) -> String {
    let (mut vm, host) = common::engine(Options::default());
    vm.run(source).expect("runs");
    host.out.borrow().clone()
}

#[test]
fn number_and_boolean_prototypes_survive_when_their_globals_are_replaced() {
    let out = printed(
        "Number = 0; Boolean = 0;
         for (var j = 0; j < 300000; j++) { var o = { y: j }; }
         console.log((5).toString(), true.toString());",
    );
    assert_eq!(out, "5 true\n");
}

#[test]
fn a_new_object_survives_a_collection_inside_its_native_constructor() {
    let out = printed(
        "var o = { toString: function () {
             for (var i = 0; i < 300000; i++) { var q = { z: i }; }
             return 'x';
         } };
         var s = new String(o);
         console.log(typeof s, s.valueOf());",
    );
    assert_eq!(out, "object x\n");
}

#[test]
fn a_native_called_inside_a_constructor_is_not_constructing() {
    let out = printed(
        "var o = { toString: String };
         var e = new Error(o);
         console.log('[' + e.message + ']', Object.prototype.toString.call(o));",
    );
    assert_eq!(out, "[] [object Object]\n");
}

#[test]
fn old_values_in_temporary_registers_are_harmless() {
    // `fill` leaves objects in its temporaries. They are freed while no
    // call is using those registers. `churn` then reuses the same
    // registers, collects before writing them, and returns normally.
    let out = printed(
        "function fill() { return [[[[[[{}]]]]]].length }
         function churn() {
           for (var i = 0; i < 200000; i++) { var o = {}; }
           return [[[[[[1]]]]]].length;
         }
         fill();
         for (var j = 0; j < 200000; j++) { var g = {}; }
         console.log(churn());",
    );
    assert_eq!(out, "1\n");
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Keeps the crate inside the line budget written at the top of lib.rs.

#[test]
fn the_crate_stays_inside_its_line_budget() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let lib = std::fs::read_to_string(src.join("lib.rs")).unwrap();
    let budget: usize = lib
        .split("Line budget: ")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|n| n.parse().ok())
        .expect("lib.rs names a line budget");
    let mut lines = 0;
    for entry in std::fs::read_dir(&src).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            lines += std::fs::read_to_string(&path).unwrap().lines().count();
        }
    }
    assert!(
        lines <= budget,
        "{lines} lines in src/, over the budget of {budget}"
    );
}

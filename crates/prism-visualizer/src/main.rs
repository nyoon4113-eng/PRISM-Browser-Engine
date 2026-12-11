// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Beam Visualizer: watch a page's work split into beams and spread
//! across every core of this computer, live.

// Open as a window, with no console behind it.
#![windows_subsystem = "windows"]

mod model;
mod page;
mod ui;

fn main() -> eframe::Result {
    let viewport = eframe::egui::ViewportBuilder::default()
        .with_title("PRISM Beam Visualizer")
        .with_inner_size([1200.0, 740.0])
        .with_min_inner_size([860.0, 540.0]);
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "PRISM Beam Visualizer",
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(cc)))),
    )
}

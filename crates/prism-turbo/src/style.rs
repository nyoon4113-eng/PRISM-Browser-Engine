// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The style turbo pack: work out every element's style, redo only what
//! changed, and hand styles over without copying.

use std::sync::Arc;

use prism_css::{ComputedStyle, Report, Styler};
use prism_dom::{Dom, NodeId};

/// Works out styles for pages. Keep one for a whole session: it remembers
/// the sheets it has read, and its router remembers how fast each way of
/// running was on this computer.
pub struct Style {
    styler: Styler,
}

impl Default for Style {
    fn default() -> Self {
        Self::new()
    }
}

impl Style {
    /// A styler whose Beam Router picks, for each level of the page,
    /// whether to spread it over the cores, using the settings and timings
    /// saved for this computer.
    pub fn new() -> Self {
        let mut styler = Styler::new(true);
        styler.keep_sheets(true);
        Self { styler }
    }

    /// A styler that does all its work on the calling thread.
    pub fn one_thread() -> Self {
        let mut styler = Styler::new(false);
        styler.keep_sheets(true);
        Self { styler }
    }

    /// Sets the window size, for `vw`, `vh` and `@media`. Takes effect at
    /// the next [`Style::style`].
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        self.styler.set_viewport(width, height);
    }

    /// Reads the page's `<style>` sheets and styles every element. Sheets
    /// read for an earlier page at the same width are not read again.
    pub fn style(&mut self, dom: &mut Dom) -> Report {
        self.styler.style_page(dom)
    }

    /// Restyles only the elements an edit made stale, and the ones those
    /// changes reach, such as children that inherit a changed value. An
    /// unchanged page costs one look at the root. The change flags stay
    /// set for layout and paint: take them with [`Dom::take_changes`] once
    /// those stages are done.
    pub fn restyle(&mut self, dom: &mut Dom) -> Report {
        self.styler.restyle(dom)
    }

    /// An element's computed style, once styled. The record is shared
    /// with every element that has the same style, and nothing is copied.
    pub fn of(&self, dom: &Dom, node: NodeId) -> Option<Arc<ComputedStyle>> {
        self.styler.style_of(dom, node)
    }

    /// The styler underneath, for its router and its other settings.
    pub fn styler_mut(&mut self) -> &mut Styler {
        &mut self.styler
    }
}

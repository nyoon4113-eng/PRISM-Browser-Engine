// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fonts on Linux and other Unix systems, for building and testing PRISM
//! there. The fallback lists name the Noto and DejaVu families most
//! distributions ship. Serif and sans-serif text tries Liberation first:
//! Chrome on Linux draws them in Times New Roman and Arial, which
//! fontconfig maps to Liberation Serif and Liberation Sans, fonts made to
//! the same sizes, so lines come out the same height as Chrome's.

use std::path::PathBuf;

/// The folders fonts are kept in.
pub(crate) fn font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = [
        "/usr/share/fonts",
        "/usr/local/share/fonts",
        "/System/Library/Fonts",
        "/Library/Fonts",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.extend([home.join(".local/share/fonts"), home.join(".fonts")]);
    }
    dirs
}

const SERIF: &[&str] = &["liberation serif", "noto serif", "dejavu serif"];
const SANS: &[&str] = &["liberation sans", "noto sans", "dejavu sans"];

/// The families to try for each generic family, in the order of
/// `prism_css::GENERIC_FAMILIES`.
pub(crate) const GENERIC: [&[&str]; 7] = [
    SERIF,
    SANS,
    // Chrome on Ubuntu draws monospace in DejaVu Sans Mono.
    &["dejavu sans mono", "liberation mono", "noto sans mono"],
    // Cursive and fantasy are drawn in its default font, the serif one.
    SERIF,
    SERIF,
    // `system-ui` is the desktop's own font: Noto Sans where it is
    // installed, as in Chrome on Ubuntu.
    &["noto sans", "dejavu sans", "liberation sans"],
    &["noto sans math", "dejavu sans"],
];

/// Families fontconfig stands in for others, as Chrome finds them: the
/// Liberation fonts are made to the sizes of Arial, Helvetica, Times New
/// Roman and Courier New.
pub(crate) const ALIASES: &[(&str, &str)] = &[
    ("arial", "liberation sans"),
    ("helvetica", "liberation sans"),
    ("times new roman", "liberation serif"),
    ("times", "liberation serif"),
    ("courier new", "liberation mono"),
    ("courier", "liberation mono"),
];

/// Families that draw emoji in color.
pub(crate) const EMOJI: &[&str] = &["noto color emoji", "apple color emoji", "twemoji"];

/// Families to try, in order, for letters no font of the page has.
pub(crate) const FALLBACK: &[&str] = &[
    "noto sans",
    "dejavu sans",
    "noto sans cjk kr",
    "noto sans cjk jp",
    "noto sans cjk sc",
    "noto sans arabic",
    "noto naskh arabic",
    "noto sans hebrew",
    "noto sans devanagari",
    "noto sans thai",
    "noto sans symbols",
    "noto sans symbols 2",
    "dejavu sans mono",
];

/// The system's own pick of a family for `ch`. Unix systems leave this to
/// fontconfig, which PRISM does not use, so the lists above decide.
pub(crate) fn fallback(_ch: char) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::{ALIASES, GENERIC};

    #[test]
    fn serif_and_sans_try_the_fonts_chrome_uses_first() {
        // Chrome draws serif and sans-serif in fonts the size of Times New
        // Roman and Arial, which on Linux are the Liberation fonts.
        assert_eq!(GENERIC[0][0], "liberation serif");
        assert_eq!(GENERIC[1][0], "liberation sans");
        // `system-ui` is Noto Sans and monospace DejaVu Sans Mono, as on
        // Ubuntu.
        assert_eq!(GENERIC[5][0], "noto sans");
        assert_eq!(GENERIC[2][0], "dejavu sans mono");
        // Cursive and fantasy are the default serif font, as a probe page
        // laid out in Chrome on Ubuntu showed.
        assert_eq!(GENERIC[3][0], "liberation serif");
        assert_eq!(GENERIC[4][0], "liberation serif");
        // Courier New is drawn in the Liberation font made to its sizes.
        assert!(ALIASES.contains(&("courier new", "liberation mono")));
    }
}

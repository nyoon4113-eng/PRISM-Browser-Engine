// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fonts on Linux and other Unix systems, for building and testing PRISM
//! there. The fallback lists name the Liberation, Noto and DejaVu
//! families most distributions ship. Chrome on Linux sets `sans-serif` in
//! Arial and `serif` in Times New Roman, which Linux draws with their
//! Liberation twins, so those come first.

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

const SANS: &[&str] = &["liberation sans", "arimo", "noto sans", "dejavu sans"];

/// The families to try for each generic family, in the order of
/// `prism_css::GENERIC_FAMILIES`.
pub(crate) const GENERIC: [&[&str]; 7] = [
    &["liberation serif", "tinos", "noto serif", "dejavu serif"],
    SANS,
    &["dejavu sans mono", "liberation mono", "noto sans mono"],
    SANS,
    SANS,
    SANS,
    &["noto sans math", "dejavu sans"],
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

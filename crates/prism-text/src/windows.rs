// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Fonts on Windows. When no font of the page has a letter, DirectWrite,
//! Windows' own text system, picks the font from Windows' font list, the
//! same way Windows' own apps do.

use dwrote::{
    FontCollection, FontFallback, FontStretch, FontStyle, FontWeight, TextAnalysisSource,
    TextAnalysisSourceMethods,
};
use std::borrow::Cow;
use std::path::PathBuf;

/// The folders fonts are kept in: Windows' own, and the one fonts
/// installed for just this user go to.
pub(crate) fn font_dirs() -> Vec<PathBuf> {
    let windows =
        std::env::var_os("WINDIR").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let mut dirs = vec![windows.join("Fonts")];
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(local.join(r"Microsoft\Windows\Fonts"));
    }
    dirs
}

/// The families to try for each generic family, in the order of
/// `prism_css::GENERIC_FAMILIES`. These are the ones Chrome uses.
pub(crate) const GENERIC: [&[&str]; 7] = [
    &["times new roman"],
    &["arial"],
    &["consolas", "courier new"],
    &["comic sans ms"],
    &["impact"],
    &["segoe ui"],
    &["cambria math"],
];

/// Families that draw emoji in color.
pub(crate) const EMOJI: &[&str] = &["segoe ui emoji"];

/// Families to try in place of others; Windows has the real ones.
pub(crate) const ALIASES: &[(&str, &str)] = &[];

/// Families to try, in order, when DirectWrite has no pick.
pub(crate) const FALLBACK: &[&str] = &[
    "segoe ui",
    "segoe ui symbol",
    "malgun gothic",
    "microsoft yahei",
    "yu gothic",
    "nirmala ui",
    "ebrima",
];

/// What DirectWrite needs to know about the text besides its letters.
struct English;

impl TextAnalysisSourceMethods for English {
    fn get_locale_name(&self, _at: u32) -> (Cow<'_, str>, u32) {
        (Cow::Borrowed("en-us"), u32::MAX)
    }

    fn get_paragraph_reading_direction(&self) -> u32 {
        // DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
        0
    }
}

/// DirectWrite's pick of a family for `ch`.
pub(crate) fn fallback(ch: char) -> Option<String> {
    let fallback = FontFallback::get_system_fallback()?;
    let mut units = [0; 2];
    let units = ch.encode_utf16(&mut units);
    let len = units.len() as u32;
    let text = TextAnalysisSource::from_text(Box::new(English), Cow::Owned(units.to_vec()));
    let found = fallback.map_characters(
        &text,
        0,
        len,
        &FontCollection::system(),
        None,
        FontWeight::Regular,
        FontStyle::Normal,
        FontStretch::Normal,
    );
    found
        .mapped_font
        .map(|font| font.family_name().to_lowercase())
}

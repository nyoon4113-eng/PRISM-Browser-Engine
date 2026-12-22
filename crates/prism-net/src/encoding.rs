// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! From bytes to text: which encoding a file is in, the way the HTML and
//! CSS standards look for it.

use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_1252};

/// How far into a page its `<meta charset>` may be.
const LOOK: usize = 1024;

/// A file's bytes as text. The encoding is the one its first bytes mark;
/// else the one the server named; else the one the file itself names;
/// else UTF-8 if it reads as that, and Windows-1252 (old Western pages) if
/// not.
pub fn text(bytes: &[u8], charset: Option<&str>) -> String {
    let named = charset.and_then(|c| Encoding::for_label(c.as_bytes()));
    let encoding =
        match Encoding::for_bom(bytes) {
            Some((marked, _)) => marked,
            None => named.or_else(|| inside(bytes)).unwrap_or_else(|| {
                match std::str::from_utf8(bytes) {
                    Ok(_) => UTF_8,
                    Err(_) => WINDOWS_1252,
                }
            }),
        };
    encoding.decode(bytes).0.into_owned()
}

/// The encoding named in the file: `<meta charset=...>`,
/// `<meta ... content="...; charset=...">` or CSS's `@charset "..."`.
fn inside(bytes: &[u8]) -> Option<&'static Encoding> {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(LOOK)]).to_ascii_lowercase();
    let mut rest = match start.strip_prefix("@charset ") {
        Some(name) => return label(name),
        None => start.as_str(),
    };
    while let Some(at) = rest.find("<meta") {
        rest = &rest[at + 5..];
        let tag = &rest[..rest.find('>').unwrap_or(rest.len())];
        if let Some(at) = tag.find("charset")
            && let Some(name) = tag[at + 7..].trim_start().strip_prefix('=')
            && let Some(found) = label(name)
        {
            return Some(found);
        }
    }
    None
}

fn label(text: &str) -> Option<&'static Encoding> {
    let text = text.trim_start().trim_start_matches(['"', '\'']);
    let end = text
        .find(|c: char| c.is_whitespace() || "\"';/>".contains(c))
        .unwrap_or(text.len());
    let found = Encoding::for_label(&text.as_bytes()[..end])?;
    // A page whose bytes could be read this far is not really UTF-16.
    match found == UTF_16LE || found == UTF_16BE {
        true => Some(UTF_8),
        false => Some(found),
    }
}

#[cfg(test)]
mod tests {
    use super::text;

    #[test]
    fn the_encoding_is_found() {
        let e = b"<p>caf\xe9";
        assert_eq!(text(e, None), "<p>café");
        assert_eq!(text("<p>café".as_bytes(), None), "<p>café");
        assert_eq!(text(b"\xef\xbb\xbfcaf\xc3\xa9", Some("latin1")), "café");
        assert_eq!(text(b"\xe9", Some("windows-1251")), "й");
        let page = b"<html><meta name=x><META charset='windows-1251'>\xe9";
        assert!(text(page, None).ends_with('й'));
        let page =
            b"<meta http-equiv=content-type content=\"text/html; charset=Shift_JIS\">\x82\xa0";
        assert!(text(page, None).ends_with('あ'));
        assert!(text(b"<meta charset=utf-16>\xc3\xa9", None).ends_with('é'));
        assert_eq!(
            text(b"@charset \"windows-1251\";\xe9", None),
            "@charset \"windows-1251\";й"
        );
    }
}

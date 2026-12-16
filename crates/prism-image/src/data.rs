// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `data:` URLs, which hold a whole file inside the URL itself, like
//! `data:image/svg+xml,%3Csvg...` or `data:image/png;base64,iVBOR...`.
//!
//! The form is `data:` + a media type + `;base64` maybe + `,` + the
//! file. The file is written with `%` escapes, and after `;base64` it is
//! also in base64, which spells every three bytes as four letters.

/// What a `data:` URL holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataUrl {
    /// The media type, in lower case, like `image/png`; `text/plain` if
    /// none was given.
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Reads a `data:` URL, or gives `None` if `url` is not one.
pub fn parse(url: &str) -> Option<DataUrl> {
    let url = url.trim();
    let scheme = url.get(..5)?;
    if !scheme.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (head, body) = url[5..].split_once(',')?;
    let head = head.trim();
    let (head, base64) = match head.len().checked_sub(7) {
        Some(at) if head.is_char_boundary(at) && head[at..].eq_ignore_ascii_case(";base64") => {
            (&head[..at], true)
        }
        _ => (head, false),
    };
    let mime = head
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let mime = if mime.is_empty() {
        "text/plain".into()
    } else {
        mime
    };
    let text = unescape(body);
    let bytes = if base64 { from_base64(&text)? } else { text };
    Some(DataUrl { mime, bytes })
}

/// Turns `%xx` escapes into the bytes they stand for. A `%` that is not
/// followed by two hex digits stays as it is.
pub fn unescape(text: &str) -> Vec<u8> {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (
            b[i],
            b.get(i + 1).and_then(|&c| hex(c)),
            b.get(i + 2).and_then(|&c| hex(c)),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

/// Reads base64, as browsers do: spaces are skipped, the `=` padding at
/// the end may be left out, and anything else that is not a base64
/// letter makes the whole thing fail.
pub fn from_base64(text: &[u8]) -> Option<Vec<u8>> {
    let mut letters: Vec<u8> = Vec::with_capacity(text.len());
    for &c in text {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' => continue,
            b'=' => break,
            _ => return None,
        };
        letters.push(v);
    }
    // Four letters make three bytes; one letter left over is too few.
    if letters.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(letters.len() / 4 * 3 + 2);
    for chunk in letters.chunks(4) {
        let n = chunk.iter().fold(0u32, |n, &v| n << 6 | u32::from(v)) << (6 * (4 - chunk.len()));
        let bytes = [(n >> 16) as u8, (n >> 8) as u8, n as u8];
        out.extend_from_slice(&bytes[..chunk.len() - 1]);
    }
    Some(out)
}

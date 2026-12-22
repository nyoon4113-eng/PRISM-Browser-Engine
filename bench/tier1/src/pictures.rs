// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The natural sizes of the pictures written into a page as `data:` URLs.
//! Nothing else loads in the top-100 check, in Chrome either, so these are
//! the only pictures Chrome knows the size of there.

use prism_dom::{Dom, NodeId, NodeKind};
use prism_layout::Images;

/// Every `<img>` whose picture is in the page itself, with its size.
pub fn inline_pictures(dom: &Dom, viewport: [f32; 2]) -> Images {
    dom.descendants(Dom::ROOT)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "img")
        .filter_map(|n| Some((n, data_size(source(dom, n, viewport)?)?)))
        .collect()
}

/// The URL an `<img>` shows: that of the first `<source>` before it in its
/// `<picture>` whose `media` holds, else of its own `srcset` or `src`.
fn source(dom: &Dom, img: NodeId, viewport: [f32; 2]) -> Option<&str> {
    let first = |list| Some(str::split_whitespace(list).next()?.trim_end_matches(','));
    let picture = dom.parent(img).filter(|&p| dom.name(p) == "picture");
    let sources = picture.into_iter().flat_map(|p| dom.children(p));
    sources
        .take_while(|&n| n != img)
        .filter(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "source")
        .filter(|&n| {
            let media = dom.attr(n, "media");
            media.is_none_or(|m| prism_css::media_query_holds(m, viewport))
        })
        .find_map(|n| dom.attr(n, "srcset").and_then(first))
        .or_else(|| dom.attr(img, "srcset").and_then(first))
        .or_else(|| dom.attr(img, "src"))
}

/// The width and height a `data:` picture says it has.
fn data_size(url: &str) -> Option<[f32; 2]> {
    let (kind, data) = url.trim().strip_prefix("data:")?.split_once(',')?;
    let bytes = match kind.ends_with(";base64") {
        true => base64(data),
        false => percent(data),
    };
    let at = |i: usize| bytes.get(i).map(|&b| u32::from(b));
    let pair = |[a, b]: [u32; 2]| Some([a as f32, b as f32]);
    if bytes.starts_with(b"GIF8") {
        return pair([at(6)? | at(7)? << 8, at(8)? | at(9)? << 8]);
    }
    let be = |i: usize| Some(at(i)? << 24 | at(i + 1)? << 16 | at(i + 2)? << 8 | at(i + 3)?);
    if bytes.starts_with(b"\x89PNG") {
        return pair([be(16)?, be(20)?]);
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        // Segments up to the frame header, which holds the size.
        let mut i = 2;
        loop {
            let (marker, len) = (at(i + 1)?, at(i + 2)? << 8 | at(i + 3)?);
            if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                let size = be(i + 5)?;
                return pair([size & 0xffff, size >> 16]);
            }
            i += 2 + len as usize;
        }
    }
    if kind.starts_with("image/svg+xml") {
        let dom = Dom::from_html(&String::from_utf8_lossy(&bytes));
        let mut all = dom.descendants(Dom::ROOT);
        let svg = all.find(|&n| dom.kind(n) == NodeKind::Element && dom.name(n) == "svg")?;
        let side = |name| dom.attr(svg, name)?.trim_end_matches("px").parse().ok();
        return Some([side("width")?, side("height")?]);
    }
    None
}

fn base64(text: &str) -> Vec<u8> {
    let digits = percent(text).into_iter().filter_map(|b| {
        Some(match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        })
    });
    let digits: Vec<u8> = digits.collect();
    let group = |g: &[u8]| {
        let bits = g.iter().fold(0u32, |n, &d| n << 6 | u32::from(d)) << (6 * (4 - g.len()));
        bits.to_be_bytes()[1..g.len()].to_vec()
    };
    digits.chunks(4).flat_map(group).collect()
}

/// Text with its `%41` escapes read.
fn percent(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [b, tail @ ..] = rest {
        let hex = |t: &[u8]| u8::from_str_radix(std::str::from_utf8(t.get(..2)?).ok()?, 16).ok();
        rest = tail;
        match (b, hex(tail)) {
            (b'%', Some(byte)) => {
                out.push(byte);
                rest = &tail[2..];
            }
            _ => out.push(*b),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_pictures_say_their_sizes() {
        let gif = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
        assert_eq!(data_size(gif), Some([1.0, 1.0]));
        let png = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAUAAAAFCAYAAACNbyblAAAA";
        assert_eq!(data_size(png), Some([5.0, 5.0]));
        let svg = "data:image/svg+xml,%3Csvg width='30' height='20px'%3E%3C/svg%3E";
        assert_eq!(data_size(svg), Some([30.0, 20.0]));
        assert_eq!(data_size("https://example.com/a.png"), None);
    }

    #[test]
    fn a_picture_shows_the_first_source_that_holds() {
        let dom = Dom::from_html(
            "<picture><source media='(max-width: 10px)' srcset='a.png'>\
             <source media='(min-width: 0px)' srcset='b.png 2x, c.png'><img src=d.png></picture>\
             <img src=e.png>",
        );
        let imgs = prism_css::select(&dom, "img");
        assert_eq!(source(&dom, imgs[0], [1280.0, 800.0]), Some("b.png"));
        assert_eq!(source(&dom, imgs[1], [1280.0, 800.0]), Some("e.png"));
    }
}

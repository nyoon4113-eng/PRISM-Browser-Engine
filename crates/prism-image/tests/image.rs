// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests for `data:` URLs and the PNG and GIF decoders, and fuzz tests
//! that feed them random and damaged files.

mod fixtures;

use prism_image::{Format, data, decode, gif, inflate, png, sniff};

fn base64(text: &str) -> Vec<u8> {
    data::from_base64(text.as_bytes()).expect("base64")
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).unwrap())
        .collect()
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}

#[test]
fn data_urls_give_their_type_and_bytes() {
    let svg = data::parse("data:image/svg+xml;utf8,<svg fill=\"%23000\"/>").unwrap();
    assert_eq!(svg.mime, "image/svg+xml");
    assert_eq!(svg.bytes, b"<svg fill=\"#000\"/>");
    let png = data::parse(" DATA:image/PNG;base64,aGVs bG8= ").unwrap();
    assert_eq!(
        (png.mime.as_str(), png.bytes.as_slice()),
        ("image/png", &b"hello"[..])
    );
    assert_eq!(data::parse("data:,a%2").unwrap().mime, "text/plain");
    assert_eq!(data::parse("data:,a%2").unwrap().bytes, b"a%2");
    assert!(data::parse("data:image/png;base64").is_none());
    assert!(data::parse("http://example.com/a.png").is_none());
    assert!(data::parse("data:;base64,a").is_none());
    assert!(data::parse("data:;base64,a*b=").is_none());
    assert_eq!(data::from_base64(b"aGk"), Some(b"hi".to_vec()));
}

#[test]
fn pictures_are_known_by_how_they_start() {
    assert_eq!(sniff(b"\x89PNG\r\n\x1a\nrest", ""), Some(Format::Png));
    assert_eq!(sniff(b"GIF89a", ""), Some(Format::Gif));
    assert_eq!(sniff(b"<?xml?><SVG>", ""), Some(Format::Svg));
    assert_eq!(sniff(b"anything", "image/svg+xml"), Some(Format::Svg));
    assert_eq!(sniff(b"anything", "image/png"), None);
}

#[test]
fn stored_and_compressed_blocks_unpack() {
    // A stored block: "abc".
    let stored = [0x78, 0x01, 0x01, 0x03, 0x00, 0xfc, 0xff, b'a', b'b', b'c'];
    assert_eq!(inflate::zlib(&stored, 100), Some(b"abc".to_vec()));
    assert_eq!(inflate::zlib(&stored, 2), None);
    // Fixed codes with a copy: zlib.compress(b"hello hello hello").
    let fixed = hex("789ccb48cdc9c957c84090003a2e067d");
    assert_eq!(inflate::zlib(&fixed, 100).unwrap(), b"hello hello hello");
    assert_eq!(inflate::zlib(&[0x78, 0x9c], 100), None);
}

#[test]
fn the_pages_own_pictures_decode() {
    // Wikipedia's 1 by 1 placeholder: gray and alpha, clear.
    let wiki = base64(
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=",
    );
    let p = decode(&wiki).unwrap();
    assert_eq!(
        (p.width, p.height, p.pixels.clone()),
        (1, 1, vec![0, 0, 0, 0])
    );
    // GitHub's red dotted line under deleted code: 3 by 2.
    let github = base64(
        "iVBORw0KGgoAAAANSUhEUgAAAAMAAAACCAYAAACddGYaAAAAGUlEQVQI12M4Kyb2/6yY2H8GBgYGJgYkAABURgPz6Ks7wQAAAABJRU5ErkJggg==",
    );
    let p = decode(&github).unwrap();
    // Two red dots then a gap, on both rows.
    let row = [205, 22, 22, 255, 205, 22, 22, 255, 0, 0, 0, 0];
    assert_eq!(p.pixels, [row, row].concat());
    // python.org's clear 1 by 1 GIF.
    let gif = base64("R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7");
    assert_eq!(decode(&gif).unwrap().pixels, vec![0, 0, 0, 0]);
}

#[test]
fn every_kind_of_png_and_gif_decodes_as_pil_does() {
    for (name, file, pixels) in fixtures::SMALL {
        let p = decode(&base64(file)).unwrap_or_else(|| panic!("{name} did not decode"));
        assert_eq!((p.width, p.height), (7, 5), "{name}");
        assert_eq!(
            clear_to_zero(p.pixels),
            clear_to_zero(hex(pixels)),
            "{name}"
        );
    }
    for (name, file, len, hash) in fixtures::BIG {
        let p = decode(&base64(file)).unwrap_or_else(|| panic!("{name} did not decode"));
        assert_eq!((p.pixels.len(), fnv(&p.pixels)), (*len, *hash), "{name}");
    }
}

/// A small random number maker (xorshift), so the fuzz tests are the
/// same every run.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[test]
fn damaged_and_random_files_never_panic() {
    let mut rng = Random(0x9e3779b97f4a7c15);
    let files: Vec<Vec<u8>> = fixtures::SMALL
        .iter()
        .map(|f| f.1)
        .chain(fixtures::BIG.iter().map(|f| f.1))
        .map(base64)
        .collect();
    for round in 0..20_000 {
        let mut file = files[round % files.len()].clone();
        // Flip, change or cut a few bytes.
        for _ in 0..1 + rng.next() % 4 {
            let at = (rng.next() as usize) % file.len();
            match rng.next() % 3 {
                0 => file[at] ^= 1 << (rng.next() % 8),
                1 => file[at] = rng.next() as u8,
                _ => file.truncate(at.max(1)),
            }
        }
        let _ = png::decode(&file);
        let _ = gif::decode(&file);
        let _ = inflate::inflate(&file, 1 << 16);
    }
    for _ in 0..5_000 {
        let len = (rng.next() % 300) as usize;
        let mut file: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
        let _ = inflate::inflate(&file, 1 << 16);
        let _ = inflate::zlib(&file, 1 << 16);
        let _ = data::parse(&format!("data:;base64,{}", String::from_utf8_lossy(&file)));
        file.splice(0..0, b"GIF89a".iter().copied());
        let _ = gif::decode(&file);
    }
}

#[test]
fn a_huge_picture_is_refused_before_its_memory_is_taken() {
    // A PNG header that says 100000 by 100000 pixels.
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
    png.extend_from_slice(&100_000u32.to_be_bytes());
    png.extend_from_slice(&100_000u32.to_be_bytes());
    png.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(decode(&png), None);
    // A few bytes that unpack to 20000 zeros, far more than the limit.
    let bomb =
        hex("78daedc13101000000c2a0f54f6d0d0fa00000000000000000000000000000000000000078304e200001");
    assert_eq!(inflate::zlib(&bomb, 1000), None);
}

/// Pixels with every fully see-through one written as 0, 0, 0, 0, since
/// nothing of their color shows. PIL keeps a GIF's see-through palette
/// color there; PRISM leaves those pixels empty.
fn clear_to_zero(mut pixels: Vec<u8>) -> Vec<u8> {
    for px in pixels.as_chunks_mut::<4>().0 {
        if px[3] == 0 {
            *px = [0; 4];
        }
    }
    pixels
}

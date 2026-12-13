// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Finding the fonts on the computer. For each font file this reads only
//! the few tables that say its family names, weight and slant, a few
//! kilobytes, so looking through hundreds of fonts stays quick. The rest of
//! a file is read when text first needs it.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// One font face found in a file.
#[derive(Debug, Clone)]
pub(crate) struct Info {
    pub path: PathBuf,
    /// Its number in the file (a `.ttc` file holds several faces).
    pub index: u32,
    /// Its family names, lowercased: the plain and the typographic family,
    /// in every language the file gives.
    pub names: Vec<String>,
    /// 100 to 900.
    pub weight: u16,
    pub italic: bool,
}

/// The faces in every font file under `dirs`, in a fixed order.
pub(crate) fn scan(dirs: &[PathBuf]) -> Vec<Info> {
    let mut found = Vec::new();
    let mut todo = dirs.to_vec();
    while let Some(dir) = todo.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                todo.push(path);
            } else if is_font(&path) {
                // A file we cannot read is skipped, like one that is not a font.
                let _ = read_file(&path, &mut found);
            }
        }
    }
    found.sort_by(|a, b| (&a.path, a.index).cmp(&(&b.path, b.index)));
    found
}

fn is_font(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    ["ttf", "otf", "ttc", "otc"]
        .iter()
        .any(|e| ext.eq_ignore_ascii_case(e))
}

fn read_file(path: &Path, found: &mut Vec<Info>) -> io::Result<()> {
    let mut file = File::open(path)?;
    let head = read_at(&mut file, 0, 12)?;
    let starts: Vec<u32> = if &head[..4] == b"ttcf" {
        let count = be32(&head, 8).min(64);
        let list = read_at(&mut file, 12, count * 4)?;
        (0..count as usize).map(|i| be32(&list, i * 4)).collect()
    } else {
        vec![0]
    };
    for (index, start) in starts.into_iter().enumerate() {
        if let Some(info) = read_face(&mut file, start)? {
            found.push(Info {
                path: path.to_owned(),
                index: index as u32,
                ..info
            });
        }
    }
    Ok(())
}

/// Reads one face's names, weight and slant from its table directory at
/// `start`.
fn read_face(file: &mut File, start: u32) -> io::Result<Option<Info>> {
    let dir = read_at(file, start, 12)?;
    if !matches!(&dir[..4], [0, 1, 0, 0] | b"OTTO" | b"true") {
        return Ok(None);
    }
    let records = read_at(file, start + 12, u32::from(be16(&dir, 4)) * 16)?;
    let table = |tag: &[u8]| {
        records
            .as_chunks::<16>()
            .0
            .iter()
            .find(|r| &r[..4] == tag)
            .map(|r| (be32(r, 8), be32(r, 12).min(1 << 20)))
    };
    let Some((at, len)) = table(b"name") else {
        return Ok(None);
    };
    let names = family_names(&read_at(file, at, len)?);
    if names.is_empty() {
        return Ok(None);
    }
    let (mut weight, mut italic) = (400, false);
    if let Some((at, len)) = table(b"OS/2")
        && len >= 64
    {
        let os2 = read_at(file, at, 64)?;
        weight = be16(&os2, 4).clamp(1, 1000);
        // fsSelection: bit 0 is italic, bit 9 oblique.
        italic = be16(&os2, 62) & 0x201 != 0;
    }
    Ok(Some(Info {
        path: PathBuf::new(),
        index: 0,
        names,
        weight,
        italic,
    }))
}

/// The family (1) and typographic family (16) names in a `name` table.
/// Windows names come in UTF-16 in every language they are given in; old
/// Mac names are single bytes, read only when there are no Windows names.
fn family_names(name: &[u8]) -> Vec<String> {
    let count = usize::from(be16(name, 2));
    let strings = usize::from(be16(name, 4));
    let mut windows = Vec::new();
    let mut mac = Vec::new();
    for i in 0..count {
        let Some(r) = name.get(6 + i * 12..18 + i * 12) else {
            break;
        };
        let (platform, id) = (be16(r, 0), be16(r, 6));
        let (len, at) = (usize::from(be16(r, 8)), usize::from(be16(r, 10)));
        let Some(bytes) = name.get(strings + at..strings + at + len) else {
            continue;
        };
        if id != 1 && id != 16 {
            continue;
        }
        match platform {
            0 | 3 => {
                let units = bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&c| u16::from_be_bytes(c));
                windows.push(char::decode_utf16(units).filter_map(Result::ok).collect());
            }
            1 if be16(r, 2) == 0 => mac.push(bytes.iter().map(|&b| char::from(b)).collect()),
            _ => {}
        }
    }
    let mut names: Vec<String> = if windows.is_empty() { mac } else { windows };
    for n in &mut names {
        *n = n.trim().to_lowercase();
    }
    names.retain(|n| !n.is_empty());
    names.sort();
    names.dedup();
    names
}

fn read_at(file: &mut File, at: u32, len: u32) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(u64::from(at)))?;
    let mut bytes = vec![0; len as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn be16(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]))
}

fn be32(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4)
        .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `name` table with one Windows family name and one Mac name.
    fn name_table() -> Vec<u8> {
        let family: Vec<u8> = "Noto Sans"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        let mac = b"Ignored";
        let mut t = Vec::new();
        for v in [0u16, 2, 6 + 2 * 12] {
            t.extend(v.to_be_bytes());
        }
        let rec = |p: u16, e: u16, l: u16, id: u16, len: usize, at: usize| {
            [p, e, l, id, len as u16, at as u16]
                .into_iter()
                .flat_map(u16::to_be_bytes)
                .collect::<Vec<u8>>()
        };
        t.extend(rec(3, 1, 0x409, 1, family.len(), 0));
        t.extend(rec(1, 0, 0, 1, mac.len(), family.len()));
        t.extend(&family);
        t.extend(mac);
        t
    }

    #[test]
    fn reads_windows_family_names_over_mac_ones() {
        assert_eq!(family_names(&name_table()), ["noto sans"]);
    }

    #[test]
    fn a_short_table_gives_no_names() {
        assert!(family_names(&[0, 0, 0, 5]).is_empty());
    }
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Style sheets that were read, for all pages: reading one again gives the
//! same thing, and a site has the same ones on each of its pages.

use crate::sheet::Sheet;
use prism_core::Map;
use std::hash::{BuildHasher, RandomState};
use std::sync::{LazyLock, Mutex, MutexGuard};

/// How much text of sheets is kept read.
const MOST: usize = 8 << 20;

struct Kept {
    sheet: Sheet,
    bytes: usize,
    /// When it was last asked for.
    turn: u64,
}

#[derive(Default)]
struct Shelf {
    /// By two prints of the text and the window, and its length: no page
    /// can tell what another's sheet has to say to be taken for it.
    kept: Map<(u64, u64, usize), Kept>,
    bytes: usize,
    turn: u64,
}

static SHELF: LazyLock<Mutex<Shelf>> = LazyLock::new(Mutex::default);
static PRINTS: LazyLock<[RandomState; 2]> = LazyLock::new(Default::default);

fn shelf() -> MutexGuard<'static, Shelf> {
    SHELF.lock().unwrap_or_else(|e| e.into_inner())
}

/// The sheet `text` is, for a window that big. Any thread may read one a
/// page is about to need.
pub fn read(text: &str, width: f32, height: f32) -> Sheet {
    let what = (text, width.to_bits(), height.to_bits());
    let key = (
        PRINTS[0].hash_one(what),
        PRINTS[1].hash_one(what),
        text.len(),
    );
    {
        let mut shelf = shelf();
        shelf.turn += 1;
        let turn = shelf.turn;
        if let Some(kept) = shelf.kept.get_mut(&key) {
            kept.turn = turn;
            return kept.sheet.clone();
        }
    }
    let sheet = Sheet::parse_for(text, width, height);
    let mut shelf = shelf();
    let shelf = &mut *shelf;
    if text.len() > MOST {
        return sheet;
    }
    // Another thread may have read it meanwhile; one of the two stays.
    let turn = shelf.turn;
    let kept = shelf.kept.entry(key).or_insert_with(|| {
        shelf.bytes += text.len();
        Kept {
            sheet,
            bytes: text.len(),
            turn,
        }
    });
    let sheet = kept.sheet.clone();
    while shelf.bytes > MOST {
        let oldest = shelf.kept.iter().min_by_key(|(_, k)| k.turn);
        let Some(key) = oldest.map(|(k, _)| *k) else {
            break;
        };
        if let Some(old) = shelf.kept.remove(&key) {
            shelf.bytes -= old.bytes;
        }
    }
    sheet
}

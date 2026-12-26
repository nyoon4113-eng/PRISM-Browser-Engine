// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What a site's databases hold: tables of bytes, sorted by their keys.
//! What the tables mean, `prism-js/src/lib/page/data.js` knows.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The most one site may keep.
const MOST: usize = 512 << 20;

type Rows = BTreeMap<Vec<u8>, Arc<[u8]>>;

/// The databases of one site.
#[derive(Default)]
pub struct Base {
    tables: BTreeMap<String, Rows>,
    /// What each open transaction changed, to take it back.
    undo: HashMap<u32, Vec<Undo>>,
    /// The tables each of them is for, by how their names start, and
    /// whether it changes them.
    scopes: HashMap<u32, (Vec<String>, bool)>,
    next: u32,
    bytes: usize,
}

enum Undo {
    Row(String, Vec<u8>, Option<Arc<[u8]>>),
    Table(String, Rows),
}

impl Base {
    /// Starts a transaction on the tables whose names start like this, and
    /// gives its number. `None` if it has to wait for another.
    pub fn begin(&mut self, scope: Vec<String>, writes: bool) -> Option<u32> {
        let same = |a: &String, b: &String| a.starts_with(b.as_str()) || b.starts_with(a.as_str());
        let busy = self.scopes.values().any(|(other, wrote)| {
            (writes || *wrote) && other.iter().any(|a| scope.iter().any(|b| same(a, b)))
        });
        if busy {
            return None;
        }
        self.next += 1;
        self.undo.insert(self.next, Vec::new());
        self.scopes.insert(self.next, (scope, writes));
        Some(self.next)
    }

    /// Ends one; what it changed stays only if `keep`.
    pub fn end(&mut self, id: u32, keep: bool) {
        self.scopes.remove(&id);
        let done = self.undo.remove(&id).unwrap_or_default();
        if keep {
            return;
        }
        for undo in done.into_iter().rev() {
            match undo {
                Undo::Row(table, key, was) => {
                    self.set(&table, key, was);
                }
                Undo::Table(table, rows) => {
                    self.bytes += size(&rows);
                    self.tables.insert(table, rows);
                }
            }
        }
    }

    fn set(&mut self, table: &str, key: Vec<u8>, value: Option<Arc<[u8]>>) -> Option<Arc<[u8]>> {
        if !self.tables.contains_key(table) {
            self.tables.insert(table.into(), Rows::new());
        }
        let rows = self.tables.get_mut(table).expect("just made");
        let length = key.len();
        let new = value.as_ref().map(|v| v.len() + length);
        let was = match value {
            Some(value) => rows.insert(key, value),
            None => rows.remove(&key),
        };
        self.bytes += new.unwrap_or(0);
        self.bytes -= was.as_ref().map_or(0, |v| v.len() + length);
        was
    }

    /// Puts a row in a table. False if there is no room for it.
    pub fn put(&mut self, id: u32, table: &str, key: &[u8], value: &[u8]) -> bool {
        if self.bytes + key.len() + value.len() > MOST {
            return false;
        }
        let was = self.set(table, key.into(), Some(value.into()));
        if let Some(undo) = self.undo.get_mut(&id) {
            undo.push(Undo::Row(table.into(), key.into(), was));
        }
        true
    }

    pub fn get(&self, table: &str, key: &[u8]) -> Option<&[u8]> {
        self.tables.get(table)?.get(key).map(|v| &**v)
    }

    fn part<'a>(
        &'a self,
        table: &str,
        from: &[u8],
        to: &[u8],
    ) -> impl DoubleEndedIterator<Item = (&'a Vec<u8>, &'a Arc<[u8]>)> + use<'a> {
        let rows = self.tables.get(table).filter(|_| from < to);
        let range = (from.to_vec(), to.to_vec());
        rows.into_iter()
            .flat_map(move |r| r.range(range.0.clone()..range.1.clone()))
    }

    /// At most `most` rows with keys from `from` on and before `to`, or
    /// from the last of them if `back`.
    pub fn rows(
        &self,
        table: &str,
        [from, to]: [&[u8]; 2],
        back: bool,
        most: usize,
    ) -> Vec<(&[u8], &[u8])> {
        let part = self.part(table, from, to);
        let part: Box<dyn Iterator<Item = _>> = match back {
            true => Box::new(part.rev()),
            false => Box::new(part),
        };
        part.take(most).map(|(k, v)| (&k[..], &v[..])).collect()
    }

    pub fn count(&self, table: &str, [from, to]: [&[u8]; 2]) -> usize {
        self.part(table, from, to).count()
    }

    /// Takes rows out.
    pub fn remove(&mut self, id: u32, table: &str, [from, to]: [&[u8]; 2]) {
        let keys: Vec<Vec<u8>> = self.part(table, from, to).map(|r| r.0.clone()).collect();
        for key in keys {
            let was = self.set(table, key.clone(), None);
            if let Some(undo) = self.undo.get_mut(&id) {
                undo.push(Undo::Row(table.into(), key, was));
            }
        }
    }

    /// Takes out every table whose name starts like this.
    pub fn drop_tables(&mut self, id: u32, start: &str) {
        let names = self.tables.range(start.to_owned()..);
        let names = names
            .map(|t| t.0.clone())
            .take_while(|n| n.starts_with(start));
        for name in names.collect::<Vec<_>>() {
            let rows = self.tables.remove(&name).expect("just seen");
            self.bytes -= size(&rows);
            if let Some(undo) = self.undo.get_mut(&id) {
                undo.push(Undo::Table(name, rows));
            }
        }
    }
}

fn size(rows: &Rows) -> usize {
    rows.iter().map(|(k, v)| k.len() + v.len()).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_sorted_and_changes_taken_back() {
        let mut b = Base::default();
        for k in [b"b", b"a", b"c"] {
            assert!(b.put(0, "t", k, &[k[0], 1]));
        }
        let all: [&[u8]; 2] = [b"", &[255]];
        let keys = |b: &Base, back, most| -> Vec<u8> {
            b.rows("t", all, back, most)
                .iter()
                .map(|r| r.0[0])
                .collect()
        };
        assert_eq!(
            (keys(&b, false, 9), keys(&b, true, 2)),
            (b"abc".to_vec(), b"cb".to_vec())
        );
        let begin = |b: &mut Base, w| b.begin(vec!["t".into()], w);
        let id = begin(&mut b, true).unwrap();
        // Another waits for it, unless it is about other tables.
        assert_eq!(begin(&mut b, false), None);
        let other = b.begin(vec!["u".into()], true).unwrap();
        b.end(other, true);
        b.put(id, "t", b"a", b"new");
        b.put(id, "t", b"d", b"");
        b.remove(id, "t", [b"b", b"c"]);
        assert_eq!(
            (b.count("t", all), b.get("t", b"a")),
            (3, Some(&b"new"[..]))
        );
        b.drop_tables(id, "t");
        assert_eq!((b.count("t", all), b.bytes), (0, 0));
        b.end(id, false);
        assert_eq!(
            (keys(&b, false, 9), b.get("t", b"a")),
            (b"abc".to_vec(), Some(&b"a\x01"[..]))
        );
        assert_eq!(b.bytes, 9);
        let id = begin(&mut b, true).unwrap();
        b.remove(id, "t", all);
        b.end(id, true);
        assert_eq!((b.count("t", all), b.bytes), (0, 0));
    }
}

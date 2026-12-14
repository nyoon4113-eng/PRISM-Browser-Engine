// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The router's settings file: one `name value` line per [`Policy`] field.
//!
//! Calibrate writes it; every [`Router`](crate::Router) reads it when it is
//! made. It lives at `PRISM_SETTINGS` if that is set, and otherwise in
//! `%LOCALAPPDATA%\PRISM\router.txt` on Windows and
//! `~/.config/prism/router.txt` elsewhere.

use crate::router::Policy;
use std::path::PathBuf;

/// One field of [`Policy`] in the file, and the range Calibrate may try
/// for it (`None`: Calibrate leaves it alone).
pub struct Field {
    pub name: &'static str,
    pub get: fn(&Policy) -> f64,
    pub set: fn(&mut Policy, f64),
    pub tune: Option<(f64, f64)>,
}

/// Every field, in the order the file lists them.
pub const FIELDS: [Field; 7] = [
    Field {
        name: "beam_ns",
        get: |p| p.beam_ns,
        set: |p, v| p.beam_ns = v,
        tune: Some((25_000.0, 1_600_000.0)),
    },
    Field {
        name: "merge_below_ns",
        get: |p| p.merge_below_ns,
        set: |p, v| p.merge_below_ns = v,
        tune: Some((2_500.0, 160_000.0)),
    },
    Field {
        name: "gpu_min_items",
        get: |p| f64::from(p.gpu_min_items),
        set: |p, v| p.gpu_min_items = v as u32,
        tune: None,
    },
    Field {
        name: "max_split",
        get: |p| f64::from(p.max_split),
        set: |p, v| p.max_split = v as u32,
        tune: None,
    },
    Field {
        name: "subtree_share",
        get: |p| f64::from(p.subtree_share),
        set: |p, v| p.subtree_share = v as u32,
        tune: Some((1.0, 64.0)),
    },
    Field {
        name: "groups_per_lane",
        get: |p| f64::from(p.groups_per_lane),
        set: |p, v| p.groups_per_lane = v as u32,
        tune: Some((1.0, 32.0)),
    },
    Field {
        name: "fork_ns",
        get: |p| p.fork_ns,
        set: |p, v| p.fork_ns = v,
        tune: None,
    },
];

impl Policy {
    /// The settings Calibrate saved, or the defaults when there are none.
    pub fn saved() -> Policy {
        settings_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Policy::default, |text| Policy::parse(&text))
    }

    /// Writes these settings where [`Policy::saved`] reads them.
    pub fn save(&self) -> std::io::Result<PathBuf> {
        let path = settings_path().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "no place for settings")
        })?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, self.to_text())?;
        Ok(path)
    }

    /// Reads `name value` lines over the defaults. Lines it does not know,
    /// and values that are not positive numbers, are left out.
    pub fn parse(text: &str) -> Policy {
        let mut policy = Policy::default();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(name), Some(value)) = (words.next(), words.next()) else {
                continue;
            };
            let field = FIELDS.iter().find(|f| f.name == name);
            let value = value
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
            if let (Some(field), Some(value)) = (field, value) {
                (field.set)(&mut policy, value);
            }
        }
        policy
    }

    pub fn to_text(&self) -> String {
        let mut text = String::from("# PRISM router settings, written by Calibrate\n");
        for f in &FIELDS {
            text += &format!("{} {}\n", f.name, (f.get)(self));
        }
        text
    }
}

fn settings_path() -> Option<PathBuf> {
    use std::env::var_os;
    if let Some(path) = var_os("PRISM_SETTINGS") {
        return Some(path.into());
    }
    let dir = if cfg!(windows) {
        PathBuf::from(var_os("LOCALAPPDATA")?).join("PRISM")
    } else {
        var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?
            .join("prism")
    };
    Some(dir.join("router.txt"))
}

#[cfg(test)]
mod tests {
    use crate::Policy;

    #[test]
    fn the_file_reads_back_what_was_written() {
        let policy = Policy {
            beam_ns: 75_000.0,
            subtree_share: 16,
            ..Policy::default()
        };
        assert_eq!(Policy::parse(&policy.to_text()), policy);
    }

    #[test]
    fn bad_lines_keep_the_defaults() {
        let policy = Policy::parse("beam_ns -4\nmerge_below_ns lots\nspeed 9\n\nmax_split 64");
        let expected = Policy {
            max_split: 64,
            ..Policy::default()
        };
        assert_eq!(policy, expected);
    }
}

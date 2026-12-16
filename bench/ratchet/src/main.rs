// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The ratchet: compares what a CI run measured with `bench/baseline.txt`
//! and fails if anything got worse.
//!
//! `prism-ratchet <baseline file> <scores file>`
//!
//! The scores file is what the runners wrote, one `name value` line each
//! (they append to the file `PRISM_SCORES` names). The baseline has one
//! `kind name value` line per measurement, and the kind says which way is
//! better and how much room there is:
//!
//! - `score`: a correctness count, like tests passed. It must not drop.
//!   If it goes up, the run fails too, asking for the baseline to be
//!   raised, so the baseline always holds the best result so far.
//! - `speed`: CPU instructions a stage takes, counted exactly by
//!   callgrind. It may be at most 3% above the baseline.
//! - `memory`: bytes a stage keeps. At most 5% above the baseline.
//! - `info`: shown in the table, never checked (timings, which are too
//!   noisy on shared CI machines, and numbers kept for reference).
//!
//! Lines starting with `#` are comments. The table goes to standard
//! output and, on GitHub, to the run's summary page.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;

/// How much worse than the baseline a speed or memory number may be.
const SPEED_ROOM: f64 = 0.03;
const MEMORY_ROOM: f64 = 0.05;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Score,
    Speed,
    Memory,
    Info,
}

impl Kind {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "score" => Self::Score,
            "speed" => Self::Speed,
            "memory" => Self::Memory,
            "info" => Self::Info,
            _ => return None,
        })
    }
}

/// One baseline line.
#[derive(Debug, Clone, PartialEq)]
struct Line {
    kind: Kind,
    name: String,
    value: f64,
}

/// What a comparison found for one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    Ok,
    /// Worse than the baseline allows.
    Worse,
    /// A score went up: the baseline must be raised.
    Raise,
    /// The run didn't measure it.
    Missing,
}

fn read_baseline(text: &str) -> Result<Vec<Line>, String> {
    let mut lines = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        let bad = || format!("baseline line {}: {raw:?}", i + 1);
        let [kind, name, value] = words[..] else {
            return Err(bad());
        };
        lines.push(Line {
            kind: Kind::parse(kind).ok_or_else(bad)?,
            name: name.to_owned(),
            value: value.parse().map_err(|_| bad())?,
        });
    }
    Ok(lines)
}

/// Reads `name value` lines. A name given twice keeps its last value.
fn read_scores(text: &str) -> BTreeMap<String, f64> {
    text.lines()
        .filter_map(|l| {
            let (name, value) = l.trim().split_once(' ')?;
            Some((name.to_owned(), value.trim().parse().ok()?))
        })
        .collect()
}

fn judge(line: &Line, now: Option<f64>) -> Verdict {
    let Some(now) = now else {
        return if line.kind == Kind::Info {
            Verdict::Ok
        } else {
            Verdict::Missing
        };
    };
    let base = line.value;
    match line.kind {
        Kind::Score if now < base => Verdict::Worse,
        Kind::Score if now > base => Verdict::Raise,
        Kind::Speed if now > base * (1.0 + SPEED_ROOM) => Verdict::Worse,
        Kind::Memory if now > base * (1.0 + MEMORY_ROOM) => Verdict::Worse,
        _ => Verdict::Ok,
    }
}

fn number(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v}")
    } else {
        format!("{v:.2}")
    }
}

/// Compares and writes the table; gives the table and whether all passed.
fn compare(baseline: &[Line], scores: &BTreeMap<String, f64>) -> (String, bool) {
    let mut table = String::from(
        "| measurement | kind | baseline | now | change | verdict |\n|---|---|---|---|---|---|\n",
    );
    let mut ok = true;
    let mut raise = Vec::new();
    for line in baseline {
        let now = scores.get(&line.name).copied();
        let verdict = judge(line, now);
        let change = now
            .filter(|_| line.value != 0.0)
            .map(|n| format!("{:+.2}%", 100.0 * (n - line.value) / line.value))
            .unwrap_or_default();
        let word = match verdict {
            Verdict::Ok => "ok",
            Verdict::Worse => "WORSE",
            Verdict::Raise => "better: raise the baseline",
            Verdict::Missing => "NOT MEASURED",
        };
        ok &= verdict == Verdict::Ok;
        if verdict == Verdict::Raise {
            raise.push(format!(
                "score {} {}",
                line.name,
                number(now.unwrap_or(0.0))
            ));
        }
        let kind = format!("{:?}", line.kind).to_lowercase();
        let now = now.map(number).unwrap_or_else(|| "-".into());
        let _ = writeln!(
            table,
            "| {} | {kind} | {} | {now} | {change} | {word} |",
            line.name,
            number(line.value)
        );
    }
    if !raise.is_empty() {
        let _ = write!(
            table,
            "\nRaise these lines in bench/baseline.txt:\n\n```\n{}\n```\n",
            raise.join("\n")
        );
    }
    (table, ok)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [baseline, scores] = &args[..] else {
        eprintln!("usage: prism-ratchet <baseline file> <scores file>");
        return ExitCode::from(2);
    };
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let baseline = match read_baseline(&read(baseline)) {
        Ok(lines) => lines,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let (table, ok) = compare(&baseline, &read_scores(&read(scores)));
    println!("{table}");
    if let Some(summary) = std::env::var_os("GITHUB_STEP_SUMMARY") {
        let text = format!("## Tier 1 ratchet\n\n{table}\n");
        let _ = std::fs::OpenOptions::new()
            .append(true)
            .open(summary)
            .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        println!("The ratchet failed: see the rows not marked ok.");
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: Kind, value: f64) -> Line {
        Line {
            kind,
            name: "x".into(),
            value,
        }
    }

    #[test]
    fn scores_may_not_drop_and_must_be_raised() {
        assert_eq!(judge(&line(Kind::Score, 10.0), Some(10.0)), Verdict::Ok);
        assert_eq!(judge(&line(Kind::Score, 10.0), Some(9.0)), Verdict::Worse);
        assert_eq!(judge(&line(Kind::Score, 10.0), Some(11.0)), Verdict::Raise);
        assert_eq!(judge(&line(Kind::Score, 10.0), None), Verdict::Missing);
    }

    #[test]
    fn speed_has_three_percent_and_memory_five() {
        assert_eq!(judge(&line(Kind::Speed, 100.0), Some(103.0)), Verdict::Ok);
        assert_eq!(
            judge(&line(Kind::Speed, 100.0), Some(103.5)),
            Verdict::Worse
        );
        assert_eq!(judge(&line(Kind::Speed, 100.0), Some(50.0)), Verdict::Ok);
        assert_eq!(judge(&line(Kind::Memory, 100.0), Some(105.0)), Verdict::Ok);
        assert_eq!(
            judge(&line(Kind::Memory, 100.0), Some(106.0)),
            Verdict::Worse
        );
        assert_eq!(judge(&line(Kind::Info, 1.0), None), Verdict::Ok);
    }

    #[test]
    fn reads_both_files() {
        let base = read_baseline("# comment\nscore a 3\n\nspeed b 2.5 # note\n").unwrap();
        assert_eq!(base.len(), 2);
        assert_eq!(base[1].kind, Kind::Speed);
        assert!(read_baseline("score a").is_err());
        assert!(read_baseline("fast a 1").is_err());
        let scores = read_scores("a 1\nb 2\na 4\nnonsense\n");
        assert_eq!(scores.get("a"), Some(&4.0));
        let (table, ok) = compare(&base, &scores);
        assert!(!ok, "a went up from 3 to 4, so the baseline must be raised");
        assert!(table.contains("score a 4"));
    }
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Light Trail: a compact record of what a run did.
//!
//! PRISM JS runs are fully repeatable: `Math.random` is seeded and
//! nothing depends on the clock. So a run can be recorded as a trail of
//! small events (a function was entered or left, an instruction saw a
//! new type color) and replayed later. Replaying the same script must
//! give the same output and the same trail, event for event. A trail can
//! also be "scrubbed" like a video: [`scrub`] rebuilds the call stack at
//! any event.
//!
//! Events are written as variable-length integers, so most take two or
//! three bytes.

use crate::engine::Engine;
use crate::host::Answer;

/// How much Light Trail records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TrailLevel {
    /// Nothing. Costs one branch per call.
    Off,
    /// Function enter and leave, and each new type color.
    Summary,
    /// Everything in `Summary`, plus every instruction run.
    Full,
}

/// One trail event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A function started, at a light level (0 is Glow) on a lane.
    Enter { func: u32, level: u8, lane: u8 },
    /// A function returned or threw.
    Leave { func: u32 },
    /// A feedback slot saw a new color; `colors` is its full set now.
    /// Slot `2n` is slot `n`'s first value and `2n + 1` its second.
    Colors { func: u32, slot: u32, colors: u8 },
    /// An instruction at byte `pc` is about to run (only in `Full`).
    Step { func: u32, pc: u32 },
    /// The host answered a layout question about `node`. Replay feeds the
    /// same answers back, so a run that reads layout still repeats.
    /// `answer` is the number's bits (`f64::to_bits`), so events compare exactly.
    Refract { node: u32, answer: u64 },
    /// The page answered a question or made a change; replay gives the same
    /// answer back.
    Page(Answer),
}

const MAGIC: &[u8; 8] = b"PRISMTRL";
const VERSION: u8 = 5;

/// The recorder.
pub(crate) struct Trail {
    pub level: TrailLevel,
    pub bytes: Vec<u8>,
    pub output: String,
}

fn put(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn get(b: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut n = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *b.get(*pos).ok_or("the trail ends too early")?;
        *pos += 1;
        n |= ((byte & 0x7F) as u64) << shift;
        if byte < 0x80 {
            return Ok(n);
        }
    }
    Err("a number in the trail is too long".into())
}

impl Trail {
    pub fn new(level: TrailLevel) -> Trail {
        Trail { level, bytes: Vec::new(), output: String::new() }
    }

    #[inline]
    pub fn on(&self) -> bool {
        self.level != TrailLevel::Off
    }

    /// Writes one event. Each starts with one number: the kind in its low
    /// 3 bits and the function (or node) above them, so most events from a
    /// small script are one or two bytes.
    #[inline]
    pub fn push(&mut self, e: Event) {
        let b = &mut self.bytes;
        let head = |kind: u64, n: u32, b: &mut Vec<u8>| put(b, kind | (n as u64) << 3);
        match e {
            Event::Enter { func, level: 0, lane: 0 } => head(0, func, b),
            Event::Enter { func, level, lane } => {
                head(5, func, b);
                b.extend([level, lane]);
            }
            // The function left is always the innermost one, so it is not
            // written: reading the trail back works it out.
            Event::Leave { .. } => b.push(1),
            Event::Colors { func, slot, colors } => {
                head(2, func, b);
                put(b, slot as u64);
                b.push(colors);
            }
            Event::Step { func, pc } => {
                head(3, func, b);
                put(b, pc as u64);
            }
            Event::Refract { node, answer } => {
                head(4, node, b);
                b.extend(answer.to_le_bytes());
            }
            // The kind of answer takes the function's place.
            Event::Page(answer) => {
                let text = |b: &mut Vec<u8>, s: &str| {
                    put(b, s.len() as u64);
                    b.extend(s.as_bytes());
                };
                match answer {
                    Answer::Nothing => head(6, 0, b),
                    Answer::Number(n) => {
                        head(6, 1, b);
                        put(b, n as u64);
                    }
                    Answer::Text(s) => {
                        head(6, 2, b);
                        text(b, &s);
                    }
                    Answer::Node(n) => {
                        head(6, 3, b);
                        put(b, n as u64);
                    }
                    Answer::Nodes(list) => {
                        head(6, 4, b);
                        put(b, list.len() as u64);
                        list.iter().for_each(|&n| put(b, n as u64));
                    }
                    Answer::Error(name, what) => {
                        head(6, 5, b);
                        text(b, &name);
                        text(b, &what);
                    }
                }
            }
        }
    }
}

/// Reads events back from their bytes.
pub fn decode(b: &[u8]) -> Result<Vec<Event>, String> {
    let mut pos = 0;
    let mut out = Vec::new();
    let mut stack = Vec::new();
    let byte = |pos: &mut usize| -> Result<u8, String> {
        *pos += 1;
        b.get(*pos - 1).copied().ok_or_else(|| "the trail ends too early".to_string())
    };
    while pos < b.len() {
        let head = get(b, &mut pos)?;
        let (kind, func) = (head & 7, (head >> 3) as u32);
        out.push(match kind {
            0 => Event::Enter { func, level: 0, lane: 0 },
            5 => Event::Enter { func, level: byte(&mut pos)?, lane: byte(&mut pos)? },
            1 => Event::Leave {
                func: stack.pop().ok_or("the trail leaves a function it never entered")?,
            },
            2 => Event::Colors { func, slot: get(b, &mut pos)? as u32, colors: byte(&mut pos)? },
            3 => Event::Step { func, pc: get(b, &mut pos)? as u32 },
            4 => {
                let raw = b.get(pos..pos + 8).ok_or("the trail ends too early")?;
                pos += 8;
                Event::Refract {
                    node: func,
                    answer: u64::from_le_bytes(raw.try_into().expect("8")),
                }
            }
            6 => Event::Page(answer(b, &mut pos, func)?),
            _ => return Err(format!("unknown trail event {kind}")),
        });
        if let Some(Event::Enter { func, .. }) = out.last() {
            stack.push(*func);
        }
    }
    Ok(out)
}

/// Reads one answer of the page, of the kind numbered `kind`.
fn answer(b: &[u8], pos: &mut usize, kind: u32) -> Result<Answer, String> {
    let text = |pos: &mut usize| {
        let len = get(b, pos)? as usize;
        let end = pos.checked_add(len).ok_or("the trail ends too early")?;
        let part = b.get(*pos..end).ok_or("the trail ends too early")?.to_vec();
        *pos = end;
        String::from_utf8(part).map_err(|_| "the trail text is not UTF-8".to_string())
    };
    Ok(match kind {
        0 => Answer::Nothing,
        1 => Answer::Number(get(b, pos)? as u32),
        2 => Answer::Text(text(pos)?),
        3 => Answer::Node(get(b, pos)? as u32),
        4 => {
            let len = get(b, pos)?;
            Answer::Nodes((0..len).map(|_| Ok(get(b, pos)? as u32)).collect::<Result<_, String>>()?)
        }
        5 => Answer::Error(text(pos)?, text(pos)?),
        n => return Err(format!("unknown page answer {n}")),
    })
}

/// The call stack (function ids, outermost first) after the first `n` events.
pub fn scrub(events: &[Event], n: usize) -> Vec<u32> {
    let mut stack = Vec::new();
    for e in &events[..n.min(events.len())] {
        match e {
            Event::Enter { func, .. } => stack.push(*func),
            Event::Leave { .. } => {
                stack.pop();
            }
            _ => {}
        }
    }
    stack
}

/// A saved trail: the settings a run needs to repeat itself, its
/// output, and its events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrailFile {
    pub level: TrailLevel,
    pub seed: u64,
    pub feedback: bool,
    /// A hash of the script, so a trail is never replayed on another one.
    pub source_hash: u64,
    /// The limits the run had, so replay stops at the same point.
    pub fuel: u64,
    pub memory_limit: u64,
    pub max_depth: u64,
    /// How long functions record colors (decides which colors a run saw).
    pub warm_up: u64,
    pub output: String,
    /// How the run ended: empty if it finished, else the error it printed.
    pub ending: String,
    pub events: Vec<u8>,
}

/// A repeatable hash of the script text.
pub fn source_hash(source: &str) -> u64 {
    source.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

impl TrailFile {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = MAGIC.to_vec();
        b.extend([VERSION, self.level as u8, self.feedback as u8]);
        b.extend(self.seed.to_le_bytes());
        b.extend(self.source_hash.to_le_bytes());
        for n in [self.fuel, self.memory_limit, self.max_depth, self.warm_up] {
            put(&mut b, n);
        }
        for text in [&self.output, &self.ending] {
            put(&mut b, text.len() as u64);
            b.extend(text.as_bytes());
        }
        put(&mut b, self.events.len() as u64);
        b.extend(&self.events);
        b
    }

    pub fn from_bytes(b: &[u8]) -> Result<TrailFile, String> {
        if b.len() < 27 || &b[..8] != MAGIC {
            return Err("not a Light Trail file".into());
        }
        if b[8] != VERSION {
            return Err(format!("trail version {} is not supported", b[8]));
        }
        let level = match b[9] {
            0 => TrailLevel::Off,
            1 => TrailLevel::Summary,
            2 => TrailLevel::Full,
            n => return Err(format!("unknown trail level {n}")),
        };
        let word = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().expect("8 bytes"));
        let (seed, source_hash) = (word(11), word(19));
        let mut pos = 27;
        let (fuel, memory_limit, max_depth) =
            (get(b, &mut pos)?, get(b, &mut pos)?, get(b, &mut pos)?);
        let warm_up = get(b, &mut pos)?;
        let chunk = |pos: &mut usize| -> Result<Vec<u8>, String> {
            let len = get(b, pos)? as usize;
            let part = b.get(*pos..*pos + len).ok_or("the trail ends too early")?.to_vec();
            *pos += len;
            Ok(part)
        };
        let text = |pos: &mut usize| {
            String::from_utf8(chunk(pos)?).map_err(|_| "the trail text is not UTF-8".to_string())
        };
        let (output, ending) = (text(&mut pos)?, text(&mut pos)?);
        let events = chunk(&mut pos)?;
        let feedback = b[10] != 0;
        Ok(TrailFile {
            level,
            seed,
            feedback,
            source_hash,
            fuel,
            memory_limit,
            max_depth,
            warm_up,
            output,
            ending,
            events,
        })
    }
}

impl Engine {
    #[inline]
    pub(crate) fn trail_enter(&mut self, func: u32) {
        if self.trail.on() {
            // The usual case, written inline: one byte for one of the first
            // 16 functions (the byte must stay below 0x80, see `put`).
            if func < 16 {
                self.trail.bytes.push((func as u8) << 3);
            } else {
                self.trail.push(Event::Enter { func, level: 0, lane: 0 });
            }
        }
    }

    #[inline]
    pub(crate) fn trail_leave(&mut self) {
        if self.trail.on() {
            self.trail.push(Event::Leave { func: 0 }); // One byte: the function is implied.
        }
    }

    pub(crate) fn trail_step(&mut self, func: u32, pc: usize) {
        self.trail.push(Event::Step { func, pc: pc as u32 });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_round_trip() {
        let mut t = Trail::new(TrailLevel::Full);
        let events = vec![
            Event::Enter { func: 0, level: 0, lane: 0 },
            Event::Colors { func: 300, slot: 5, colors: 0b101 },
            Event::Step { func: 0, pc: 70_000 },
            Event::Refract { node: 3, answer: 12.5f64.to_bits() },
            Event::Page(Answer::Nothing),
            Event::Page(Answer::Number(300)),
            Event::Page(Answer::Text("a é".into())),
            Event::Page(Answer::Node(900)),
            Event::Page(Answer::Nodes(vec![1, 200])),
            Event::Page(Answer::Error("A".into(), "b".into())),
            Event::Leave { func: 0 },
        ];
        for e in &events {
            t.push(e.clone());
        }
        assert_eq!(decode(&t.bytes).unwrap(), events);
        assert_eq!(scrub(&events, 2), vec![0]);
        assert_eq!(scrub(&events, events.len()), Vec::<u32>::new());
        let f = TrailFile {
            level: TrailLevel::Full,
            seed: 9,
            feedback: true,
            source_hash: 7,
            fuel: 100,
            memory_limit: 1 << 20,
            max_depth: 50,
            warm_up: 10,
            output: "hi\n".into(),
            ending: String::new(),
            events: t.bytes,
        };
        assert_eq!(TrailFile::from_bytes(&f.to_bytes()).unwrap(), f);
        assert!(TrailFile::from_bytes(b"nope").is_err());
        assert!(decode(&[2, 1]).is_err());
    }
}

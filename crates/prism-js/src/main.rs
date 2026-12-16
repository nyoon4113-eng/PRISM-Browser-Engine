// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The `prism-js` command: runs a JavaScript file with Glow.

use prism_js::{Engine, Options, StdHost, TrailFile, TrailLevel};
use std::process::ExitCode;

const USAGE: &str = "usage: prism-js [options] file.js
  --bytecode       print the bytecode, with type colors, after running
  --trail FILE     record a Light Trail (summary) into FILE
  --trail-full     record every instruction in the trail too
  --replay FILE    replay a trail and check that it matches
  --seed N         seed for Math.random
  --no-feedback    turn Rainbow typing off
  --no-ray         run everything in Glow (no Ray blocks machine code)";

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(code) => code,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::from(2)
        }
    }
}

fn run(args: Vec<String>) -> Result<ExitCode, String> {
    let mut opts = Options::default();
    let (mut file, mut trail_out, mut replay, mut bytecode) = (None, None, None, false);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or_else(|| format!("{a} needs a value\n{USAGE}"));
        match a.as_str() {
            "--bytecode" => bytecode = true,
            "--trail" => {
                trail_out = Some(value()?);
                opts.trail = opts.trail.max(TrailLevel::Summary);
            }
            "--trail-full" => opts.trail = TrailLevel::Full,
            "--replay" => replay = Some(value()?),
            "--seed" => opts.seed = value()?.parse().map_err(|_| "--seed needs a number")?,
            "--no-feedback" => opts.feedback = false,
            "--no-ray" => opts.ray = false,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(ExitCode::SUCCESS);
            }
            _ if a.starts_with('-') => return Err(format!("unknown option {a}\n{USAGE}")),
            _ => file = Some(a),
        }
    }
    let file = file.ok_or(USAGE)?;
    let source = std::fs::read_to_string(&file).map_err(|e| format!("cannot read {file}: {e}"))?;
    if let Some(path) = replay {
        let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
        let saved = TrailFile::from_bytes(&bytes)?;
        prism_js::replay(&source, &saved)?;
        print!("{}", saved.output);
        println!("replay matches: same output and the same {} trail bytes", saved.events.len());
        return Ok(ExitCode::SUCCESS);
    }
    let mut vm = Engine::new(Box::new(StdHost), opts);
    let result = vm.run(&source);
    if let Err(e) = &result {
        eprintln!("{e}");
    }
    if bytecode {
        print!("{}", vm.disassemble());
    }
    if let Some(path) = trail_out {
        let t = vm.trail_file(&source);
        std::fs::write(&path, t.to_bytes()).map_err(|e| format!("cannot write {path}: {e}"))?;
        eprintln!("Light Trail: {} event bytes written to {path}", t.events.len());
    }
    // The process ends right after this and the system takes back all of
    // its memory at once, so freeing every string and object one by one
    // first would only waste time.
    std::mem::forget(vm);
    Ok(if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

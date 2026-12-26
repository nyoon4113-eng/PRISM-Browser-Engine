// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Dates: a number of milliseconds since 1970, and the calendar math to
//! read and make them. The library has the methods.

use crate::builtins::arg;
use crate::engine::{Engine, ErrKind, Throw};
use crate::heap::*;
use crate::value::Value;
use chrono::{Local, Offset, TimeZone};

type Got = Result<Value, Throw>;

const DAY: f64 = 86_400_000.0;

/// Days from 1970 to a day, by the calendar of today for all time.
fn days(year: f64, month: f64, day: f64) -> f64 {
    let y = year + (month / 12.0).floor();
    let m = month.rem_euclid(12.0) as i64;
    // Count years from March, so a leap day is a year's last.
    let (y, m) = if m < 2 { (y - 1.0, m + 10) } else { (y, m - 2) };
    let era = (y / 400.0).floor();
    let of_era = y - era * 400.0;
    let of_year = ((153 * m + 2) / 5) as f64 + day - 1.0;
    era * 146_097.0 + of_era * 365.0 + (of_era / 4.0).floor() - (of_era / 100.0).floor() + of_year
        - 719_468.0
}

/// The year, month and day that many days from 1970.
fn civil(days: f64) -> (f64, f64, f64) {
    let z = days + 719_468.0;
    let era = (z / 146_097.0).floor();
    let doe = (z - era * 146_097.0) as i64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 2 } else { mp - 10 };
    let y = yoe as f64 + era * 400.0 + f64::from(u8::from(m < 2));
    (y, m as f64, d as f64)
}

/// How far this computer's clock is from UTC at a time, in milliseconds.
fn offset(ms: f64) -> f64 {
    let at = Local.timestamp_millis_opt(ms as i64).single();
    at.map_or(0.0, |t| f64::from(t.offset().fix().local_minus_utc()) * 1000.0)
}

fn clip(ms: f64) -> f64 {
    if ms.abs() <= 8.64e15 { ms.trunc() + 0.0 } else { f64::NAN }
}

pub(crate) fn now() -> f64 {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    t.map_or(0.0, |t| t.as_millis() as f64)
}

/// For the library: the time now.
pub(crate) fn now_value(_: &mut Engine, _: Value, _: &[Value]) -> Got {
    Ok(Value::num(now()))
}

/// For the library: a date object of a time.
pub(crate) fn make(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let n = vm.to_number(arg(a, 0))?;
    Ok(vm.heap.new_obj(vm.intr.date, Kind::Date(clip(n))))
}

/// For the library: the time of a date object, which `a[1]` may set.
pub(crate) fn time(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let new = match a.get(1) {
        Some(&v) => Some(clip(vm.to_number(v)?)),
        None => None,
    };
    match arg(a, 0).as_obj().map(|i| &mut vm.heap.obj_mut(i).kind) {
        Some(Kind::Date(t)) => {
            *t = new.unwrap_or(*t);
            Ok(Value::num(*t))
        }
        _ => Err(vm.error(ErrKind::Type, "this is not a Date object.")),
    }
}

/// For the library: `[year, month, day, hours, minutes, seconds, ms,
/// weekday, minutes from UTC]` of a time, here or (with `a[1]`) in UTC.
pub(crate) fn fields(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let ms = vm.to_number(arg(a, 0))?;
    let shift = if vm.truthy(arg(a, 1)) || ms.is_nan() { 0.0 } else { offset(ms) };
    let t = ms + shift;
    let day = (t / DAY).floor();
    let rest = t - day * DAY;
    let (y, m, d) = civil(day);
    let part = |unit: f64, of: f64| (rest / unit).floor() % of;
    let week = (day + 4.0).rem_euclid(7.0);
    let list = [
        y,
        m,
        d,
        part(3_600_000.0, 24.0),
        part(60_000.0, 60.0),
        part(1000.0, 60.0),
        rest % 1000.0,
        week,
        -shift / 60_000.0,
    ];
    let list = list.map(|n| Value::num(if ms.is_nan() { f64::NAN } else { n })).to_vec();
    Ok(vm.new_array(list))
}

/// For the library: the time of seven numbers, here or (with an eighth) in
/// UTC.
pub(crate) fn from_fields(vm: &mut Engine, _: Value, a: &[Value]) -> Got {
    let mut n = [f64::NAN; 7];
    for (i, n) in n.iter_mut().enumerate() {
        *n = vm.to_number(arg(a, i))?.trunc();
    }
    let [y, m, d, h, min, s, ms] = n;
    let t = days(y, m, 1.0) * DAY + (d - 1.0) * DAY + h * 3.6e6 + min * 6e4 + s * 1e3 + ms;
    if !t.is_finite() || t.abs() > 9e15 {
        return Ok(Value::num(f64::NAN));
    }
    let utc = vm.truthy(arg(a, 7));
    // The offset at the time itself, which near a change of the clock is
    // not the one at the same numbers in UTC.
    let shift = if utc { 0.0 } else { offset(t - offset(t)) };
    Ok(Value::num(clip(t - shift)))
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Number rules from the JavaScript standard: printing numbers, reading
//! them from strings, and 32-bit integer math.

/// Prints a number the way JavaScript does: the shortest digits that
/// read back as the same number, with an exponent for very big or very
/// small numbers (`1e+21`, `1e-7`).
pub fn num_to_string(n: f64) -> String {
    if n.is_nan() {
        return "NaN".into();
    }
    if n == 0.0 {
        return "0".into();
    }
    if n.is_infinite() {
        return if n > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    // Whole numbers below 2^53 print exactly, so integer printing is enough.
    if n == n.trunc() && n.abs() < 9007199254740992.0 {
        return (n as i64).to_string();
    }
    let sign = if n < 0.0 { "-" } else { "" };
    // Rust's `{:e}` gives the shortest round-trip digits, like "1.2345e3".
    let sci = format!("{:e}", n.abs());
    let (mantissa, exp) = sci.split_once('e').expect("exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let point = exp.parse::<i32>().expect("number") + 1;
    let body = if k <= point && point <= 21 {
        format!("{digits}{}", "0".repeat((point - k) as usize))
    } else if 0 < point && point <= 21 {
        format!("{}.{}", &digits[..point as usize], &digits[point as usize..])
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat((-point) as usize))
    } else {
        let e = point - 1;
        let sign = if e < 0 { '-' } else { '+' };
        let rest = if k > 1 { format!(".{}", &digits[1..]) } else { String::new() };
        format!("{}{rest}e{sign}{}", &digits[..1], e.abs())
    };
    format!("{sign}{body}")
}

/// Writes a whole number below 2^53 (like `42` or `-7`) as UTF-16 digits
/// at the end of `buf` and returns them. This is the everyday case of
/// [`num_to_string`], done without making a Rust string first. Any other
/// number (a fraction, a huge number, NaN, Infinity) gives `None`.
pub fn whole_units(n: f64, buf: &mut [u16; 24]) -> Option<&[u16]> {
    if n != n.trunc() || n.abs() >= 9007199254740992.0 {
        return None;
    }
    let (mut m, mut i) = ((n as i64).unsigned_abs(), buf.len());
    loop {
        i -= 1;
        buf[i] = b'0' as u16 + (m % 10) as u16;
        m /= 10;
        if m == 0 {
            break;
        }
    }
    // `-0` is not below zero, so it prints as "0" like JavaScript wants.
    if n < 0.0 {
        i -= 1;
        buf[i] = b'-' as u16;
    }
    Some(&buf[i..])
}

/// Is this UTF-16 unit white space or a line break, by JavaScript's rules?
pub fn is_space(c: u16) -> bool {
    matches!(c, 9..=13 | 0x20 | 0xA0 | 0x1680 | 0x2000..=0x200A | 0x2028 | 0x2029 | 0x202F | 0x205F | 0x3000 | 0xFEFF)
}

fn trim(s: &[u16]) -> &[u16] {
    let start = s.iter().position(|&c| !is_space(c)).unwrap_or(s.len());
    let end = s.iter().rposition(|&c| !is_space(c)).map_or(start, |e| e + 1);
    &s[start..end]
}

/// Turns ASCII text into a Rust string, or `None` if it has other characters.
fn ascii(s: &[u16]) -> Option<String> {
    s.iter().map(|&c| (c < 128).then_some(c as u8 as char)).collect()
}

/// `Number(string)`: the whole string must be a number, apart from spaces.
pub fn str_to_num(s: &[u16]) -> f64 {
    let s = trim(s);
    if s.is_empty() {
        return 0.0;
    }
    let Some(t) = ascii(s) else { return f64::NAN };
    for (prefix, radix) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(rest) = t.strip_prefix(prefix) {
            return digits_value(rest, radix).filter(|_| !rest.is_empty()).unwrap_or(f64::NAN);
        }
    }
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(&t);
    if unsigned == "Infinity" {
        return if t.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    match decimal_prefix(&t) {
        Some(len) if len == t.len() => t.parse().unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

/// The value of digits in a radix, or `None` if one is not a digit.
fn digits_value(s: &str, radix: u32) -> Option<f64> {
    s.chars().try_fold(0.0, |acc, c| Some(acc * radix as f64 + c.to_digit(radix)? as f64))
}

/// The length of the longest decimal number (like `-1.5e3`) at the start
/// of `s`, or `None` if there is none.
fn decimal_prefix(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let int_end = digits(i);
    let mut seen = int_end > i;
    i = int_end;
    if b.get(i) == Some(&b'.') {
        let frac_end = digits(i + 1);
        seen |= frac_end > i + 1;
        i = frac_end;
    }
    if !seen {
        return None;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let j = i + 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        let end = digits(j);
        if end > j {
            i = end;
        }
    }
    Some(i)
}

/// `parseFloat`: reads the longest number at the start, ignoring the rest.
pub fn parse_float(s: &[u16]) -> f64 {
    let s = trim(s);
    let end = s.iter().position(|&c| c >= 128).unwrap_or(s.len());
    let t = ascii(&s[..end]).expect("ascii");
    let unsigned = t.strip_prefix(['+', '-']).unwrap_or(&t);
    if unsigned.starts_with("Infinity") {
        return if t.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    decimal_prefix(&t).map_or(f64::NAN, |len| t[..len].parse().unwrap_or(f64::NAN))
}

/// `parseInt`: reads whole-number digits in `radix` (0 means guess).
pub fn parse_int(s: &[u16], radix: i32) -> f64 {
    let mut s = trim(s);
    let neg = s.first() == Some(&(b'-' as u16));
    if matches!(s.first(), Some(&c) if c == b'-' as u16 || c == b'+' as u16) {
        s = &s[1..];
    }
    let mut radix = radix;
    if !(radix == 0 || (2..=36).contains(&radix)) {
        return f64::NAN;
    }
    let hex = s.len() >= 2 && s[0] == b'0' as u16 && (s[1] | 0x20) == b'x' as u16;
    if hex && (radix == 0 || radix == 16) {
        s = &s[2..];
        radix = 16;
    }
    if radix == 0 {
        radix = 10;
    }
    let n = s
        .iter()
        .take_while(|&&c| char::from_u32(c as u32).and_then(|c| c.to_digit(radix as u32)).is_some())
        .count();
    if n == 0 {
        return f64::NAN;
    }
    let text = ascii(&s[..n]).expect("ascii digits");
    // Base 10 goes through Rust's parser so long numbers round correctly.
    let v = if radix == 10 {
        text.parse().expect("digits")
    } else {
        digits_value(&text, radix as u32).expect("digits")
    };
    if neg { -v } else { v }
}

/// If the text is an array index ("0", "1", ... with no leading zeros),
/// returns it.
pub fn array_index(s: &[u16]) -> Option<u32> {
    if s.is_empty() || s.len() > 10 || (s.len() > 1 && s[0] == b'0' as u16) {
        return None;
    }
    let mut n: u64 = 0;
    for &c in s {
        if !(b'0' as u16..=b'9' as u16).contains(&c) {
            return None;
        }
        n = n * 10 + (c - b'0' as u16) as u64;
    }
    (n < u32::MAX as u64).then_some(n as u32)
}

/// Turns a number into a 32-bit integer, wrapping around like JavaScript.
pub fn to_i32(n: f64) -> i32 {
    if n.is_finite() && n.abs() < 2147483648.0 {
        return n as i32;
    }
    if !n.is_finite() {
        return 0;
    }
    (n.trunc().rem_euclid(4294967296.0) as u64) as u32 as i32
}

/// `x ** y`, with JavaScript's answers for the special cases.
pub fn pow(x: f64, y: f64) -> f64 {
    if y.is_nan() || (x.abs() == 1.0 && y.is_infinite()) {
        return f64::NAN;
    }
    x.powf(y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn prints_numbers() {
        let cases = [
            (0.0, "0"),
            (-0.0, "0"),
            (1.5, "1.5"),
            (-42.0, "-42"),
            (0.1 + 0.2, "0.30000000000000004"),
            (1e21, "1e+21"),
            (123456789012345680000.0, "123456789012345680000"),
            (1e-7, "1e-7"),
            (0.000001, "0.000001"),
            (1.5e-10, "1.5e-10"),
            (f64::INFINITY, "Infinity"),
            (f64::NAN, "NaN"),
        ];
        for (n, s) in cases {
            assert_eq!(num_to_string(n), s);
        }
    }

    #[test]
    fn whole_numbers_print_like_num_to_string() {
        let mut buf = [0u16; 24];
        for n in [0.0, -0.0, 7.0, -7.0, 10.0, 9007199254740991.0, -9007199254740991.0] {
            assert_eq!(whole_units(n, &mut buf), Some(&u(&num_to_string(n))[..]), "{n}");
        }
        for n in [9007199254740992.0, -9007199254740992.0, 0.5, 1e21, f64::NAN, f64::INFINITY] {
            assert_eq!(whole_units(n, &mut buf), None, "{n}");
        }
    }

    #[test]
    fn reads_numbers() {
        assert_eq!(str_to_num(&u("  12.5  ")), 12.5);
        assert_eq!(str_to_num(&u("")), 0.0);
        assert_eq!(str_to_num(&u("0x1F")), 31.0);
        assert_eq!(str_to_num(&u("-Infinity")), f64::NEG_INFINITY);
        assert_eq!(str_to_num(&u(".5e1")), 5.0);
        for bad in ["12px", "inf", "nan", "1e", "0x", "-0x5", "."] {
            assert!(str_to_num(&u(bad)).is_nan(), "{bad}");
        }
        assert_eq!(parse_float(&u("2.5abc")), 2.5);
        assert_eq!(parse_float(&u("1e5x")), 1e5);
        assert!(parse_float(&u("x1")).is_nan());
        assert_eq!(parse_int(&u(" 42px"), 0), 42.0);
        assert_eq!(parse_int(&u("-0x1A"), 0), -26.0);
        assert_eq!(parse_int(&u("101"), 2), 5.0);
        assert!(parse_int(&u("9"), 8).is_nan());
        assert!(parse_int(&u("1"), 1).is_nan());
    }

    #[test]
    fn integer_math() {
        assert_eq!(to_i32(4294967297.0), 1);
        assert_eq!(to_i32(-1.5), -1);
        assert_eq!(to_i32(2147483648.0), -2147483648);
        assert_eq!(to_i32(f64::NAN), 0);
        assert_eq!(array_index(&u("12")), Some(12));
        assert_eq!(array_index(&u("012")), None);
        assert_eq!(array_index(&u("4294967295")), None);
        assert!(pow(1.0, f64::INFINITY).is_nan());
        assert_eq!(pow(2.0, 10.0), 1024.0);
    }
}

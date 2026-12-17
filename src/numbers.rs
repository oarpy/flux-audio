//! Number parsing and formatting with the exact rules of the C library, which the control protocol, the
//! state file and the visualizer options have always followed: `strtof`/`strtod`/`strtol` in the C locale,
//! with the whole string consumed, and `%g`/`%.6f` output.

use std::ffi::{CString, c_char};

/// The part of `s` a C string would see: everything before the first NUL.
fn c_string(s: &str) -> CString {
    let end = s.find('\0').unwrap_or(s.len());
    CString::new(&s[..end]).expect("no NUL before the end")
}

/// Runs a `strto*` function and returns its value if it consumed the whole (non-empty) string.
fn parse_whole<T>(s: &str, parse: impl FnOnce(*const c_char, *mut *mut c_char) -> T) -> Option<T> {
    let c = c_string(s);
    let start = c.as_ptr();
    let mut end: *mut c_char = std::ptr::null_mut();
    let v = parse(start, &mut end);
    // SAFETY: `end` points into `c`, at or after `start`, and `c` is NUL-terminated.
    if end.cast_const() == start || unsafe { *end } != 0 {
        return None;
    }
    Some(v)
}

/// `strtof` that must consume the whole string and give a finite number.
pub fn parse_float(s: &str) -> Option<f32> {
    // SAFETY: both pointers come from `parse_whole` and are valid for the call.
    parse_whole(s, |p, e| unsafe { libc::strtof(p, e) }).filter(|v| v.is_finite())
}

/// `strtod` that must consume the whole string and give a finite number.
pub fn parse_double(s: &str) -> Option<f64> {
    // SAFETY: both pointers come from `parse_whole` and are valid for the call.
    parse_whole(s, |p, e| unsafe { libc::strtod(p, e) }).filter(|v| v.is_finite())
}

/// `strtol` in base 10 that must consume the whole string and stay within ±10⁹.
pub fn parse_int(s: &str) -> Option<i32> {
    let parsed = parse_whole(s, |p, e| {
        // SAFETY: errno is thread-local, and both pointers come from `parse_whole`.
        unsafe {
            *libc::__errno_location() = 0;
            let v = libc::strtol(p, e, 10);
            (v, *libc::__errno_location())
        }
    })?;
    match parsed {
        (v, 0) if (-1_000_000_000..=1_000_000_000).contains(&v) => Some(v as i32),
        _ => None,
    }
}

/// The leading decimal number of `s` the way `strtoull` reads it: optional blanks and sign, digits up to the
/// first other character, 0 when there are none, saturated on overflow and negated in two's complement.
pub fn leading_u64(s: &str) -> u64 {
    let t = s.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut value: u64 = 0;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        match value.checked_mul(10).and_then(|v| v.checked_add(u64::from(b - b'0'))) {
            Some(v) => value = v,
            None => return u64::MAX,
        }
    }
    if negative { value.wrapping_neg() } else { value }
}

/// `atoi`: the leading decimal number of `s`, 0 when there is none, saturated to the `int` range.
pub fn leading_i32(s: &str) -> i32 {
    let t = s.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut value: i64 = 0;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        value = (value * 10 + i64::from(b - b'0')).min(i64::from(i32::MAX) + 1);
    }
    let value = if negative { -value } else { value };
    value.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// `printf("%g", v)`: six significant digits, trailing zeros removed, exponent form outside 1e-4..1e6.
pub fn format_g(v: f64) -> String {
    const PRECISION: i32 = 6;
    if v.is_nan() {
        return if v.is_sign_negative() { "-nan" } else { "nan" }.into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf" } else { "inf" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0" } else { "0" }.into();
    }
    // The exponent after rounding to the precision decides the style, as C specifies.
    let sci = format!("{:.*e}", (PRECISION - 1) as usize, v);
    let (mantissa, exponent) = sci.split_once('e').expect("exponent form");
    let exponent: i32 = exponent.parse().expect("integer exponent");
    if (-4..PRECISION).contains(&exponent) {
        let fixed = format!("{:.*}", (PRECISION - 1 - exponent) as usize, v);
        strip_fraction_zeros(&fixed).to_string()
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", strip_fraction_zeros(mantissa), exponent.abs())
    }
}

fn strip_fraction_zeros(s: &str) -> &str {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_g_matches_printf() {
        for v in [
            0.0,
            -0.0,
            1.0,
            7.0,
            -0.35,
            0.1,
            1e-5,
            1e-4,
            0.0001234567,
            123456.0,
            999999.4,
            999999.5,
            1234567.0,
            -24.0,
            2.5e10,
            1e-30,
            3.0517578125e-05,
            0.30000001192092896,
            1e100,
        ] {
            let c = CString::new("%g").unwrap();
            let mut buf = [0 as c_char; 64];
            // SAFETY: the buffer is large enough for any %g output and the format takes one double.
            let n = unsafe { libc::snprintf(buf.as_mut_ptr(), buf.len(), c.as_ptr(), v) };
            let want = String::from_utf8(buf[..n as usize].iter().map(|&b| b as u8).collect()).unwrap();
            assert_eq!(format_g(v), want, "{v:e}");
        }
    }

    #[test]
    fn parsing_follows_the_c_library() {
        assert_eq!(parse_float("-4.5"), Some(-4.5));
        assert_eq!(parse_float("0x10"), Some(16.0));
        assert_eq!(parse_float(" 1"), Some(1.0));
        assert_eq!(parse_float("1 "), None);
        assert_eq!(parse_float(""), None);
        assert_eq!(parse_float("nan"), None);
        assert_eq!(parse_float("1e50"), None);
        assert_eq!(parse_float("2\0junk"), Some(2.0));
        assert_eq!(parse_int("48"), Some(48));
        assert_eq!(parse_int("4.8"), None);
        assert_eq!(parse_int("2000000000"), None);
        assert_eq!(parse_int("99999999999999999999"), None);
        assert_eq!(parse_double("1,"), None);
        assert_eq!(leading_u64("42abc"), 42);
        assert_eq!(leading_u64(""), 0);
        assert_eq!(leading_i32(" -7x"), -7);
    }
}

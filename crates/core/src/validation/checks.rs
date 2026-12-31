//! The checks behind the rules on text, numbers, lists and image sizes.

use super::rules::{Files, Measure, Presence, Scalars, UploadedFile};
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::OnceLock;

fn text_of(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), str::to_owned)
}

/// Every text or number in the field passes `check`. An empty field passes.
pub fn every(value: &impl Scalars, check: impl Fn(&str) -> bool) -> bool {
    value.scalars().iter().all(|v| check(&text_of(v)))
}

/// Both fields hold the same.
pub fn same(a: &impl Scalars, b: &impl Scalars) -> bool {
    a.scalars() == b.scalars()
}

/// The fields differ. An empty field passes.
pub fn different(a: &impl Scalars, b: &impl Scalars) -> bool {
    let a = a.scalars();
    a.is_empty() || a != b.scalars()
}

/// No value is in the list twice.
pub fn distinct(value: &impl Scalars) -> bool {
    let mut seen = HashSet::new();
    value.scalars().iter().all(|v| seen.insert(v.to_string()))
}

/// The answers that count as "yes".
pub const YES: &[&str] = &["true", "1", "on", "yes"];
/// The answers that count as "no".
pub const NO: &[&str] = &["false", "0", "off", "no"];

fn matches(cell: &'static OnceLock<Regex>, pattern: &str, s: &str) -> bool {
    cell.get_or_init(|| Regex::new(pattern).expect("a valid pattern")).is_match(s)
}

/// Only letters, of any language.
pub fn alpha(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    matches(&RE, r"^[\p{L}\p{M}]+$", s)
}
/// Only letters and digits, of any language.
pub fn alpha_num(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    matches(&RE, r"^[\p{L}\p{M}\p{N}]+$", s)
}
/// Only letters, digits, `-` and `_`.
pub fn alpha_dash(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    matches(&RE, r"^[\p{L}\p{M}\p{N}_-]+$", s)
}
/// Only the letters, digits and signs of an English keyboard.
pub fn ascii(s: &str) -> bool {
    s.is_ascii()
}
/// No capital letters.
pub fn lowercase(s: &str) -> bool {
    s == s.to_lowercase()
}
/// No small letters.
pub fn uppercase(s: &str) -> bool {
    s == s.to_uppercase()
}
/// An IPv4 or IPv6 address.
pub fn ip(s: &str) -> bool {
    s.parse::<std::net::IpAddr>().is_ok()
}
/// An address like `192.168.1.1`.
pub fn ipv4(s: &str) -> bool {
    s.parse::<std::net::Ipv4Addr>().is_ok()
}
/// An address like `2001:db8::1`.
pub fn ipv6(s: &str) -> bool {
    s.parse::<std::net::Ipv6Addr>().is_ok()
}
/// An address like `00:1a:2b:3c:4d:5e`, also with `-`.
pub fn mac_address(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    matches(&RE, r"^[0-9A-Fa-f]{2}((:[0-9A-Fa-f]{2}){5}|(-[0-9A-Fa-f]{2}){5})$", s)
}
/// A color like `#fff` or `#1a2b3c`, also with transparency.
pub fn hex_color(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    matches(&RE, r"^#([0-9A-Fa-f]{3,4}|[0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$", s)
}
/// An id like `0190a5d2-7b3c-7def-8a1b-2c3d4e5f6071`.
pub fn uuid(s: &str) -> bool {
    s.len() == 36 && uuid::Uuid::try_parse(s).is_ok()
}
/// An id like `01ARZ3NDEKTSV4RRFFQ69G5FAV`.
pub fn ulid(s: &str) -> bool {
    s.parse::<crate::str::Ulid>().is_ok()
}
/// Text that is JSON.
pub fn json(s: &str) -> bool {
    serde_json::from_str::<serde::de::IgnoredAny>(s).is_ok()
}

/// Only the digits 0 to 9, between `min` and `max` of them.
pub fn digits(s: &str, min: usize, max: usize) -> bool {
    s.bytes().all(|b| b.is_ascii_digit()) && (min..=max).contains(&s.len())
}

/// The pattern is valid and `s` doesn't match it.
pub fn regex_avoided(cell: &'static OnceLock<Option<Regex>>, pattern: &str, s: &str) -> bool {
    !super::rules::regex_match(cell, pattern, s) && cell.get().is_some_and(Option::is_some)
}

/// The rules of `password(...)` that a password breaks, as message keys.
pub fn weak_password(password: &str, min: usize, letters: bool, mixed_case: bool, numbers: bool, symbols: bool) -> Vec<&'static str> {
    let has = |test: fn(char) -> bool| password.chars().any(test);
    let mut broken = Vec::new();
    if password.trim().is_empty() {
        return broken;
    }
    if password.chars().count() < min {
        broken.push("min.characters");
    }
    if letters && !has(char::is_alphabetic) {
        broken.push("password.letters");
    }
    if mixed_case && !(has(char::is_lowercase) && has(char::is_uppercase)) {
        broken.push("password.mixed_case");
    }
    if numbers && !has(char::is_numeric) {
        broken.push("password.numbers");
    }
    if symbols && !has(|c| !c.is_alphanumeric() && !c.is_whitespace()) {
        broken.push("password.symbols");
    }
    broken
}

/// Numbers, also in an `Option`.
#[diagnostic::on_unimplemented(
    message = "the rules `gt`, `gte`, `lt`, `lte` and `multiple_of` don't work with `{Self}`",
    note = "they need a number like `i64` or `f64`, also in an `Option`; compare dates with `after` and `before`"
)]
pub trait Number: Measure {}
impl<T: Number> Number for Option<T> {}

/// Numbers, and texts holding one.
#[diagnostic::on_unimplemented(message = "the rule `max_decimals` doesn't work with `{Self}`", note = "it needs a number or a text")]
pub trait Numeral {
    /// The number as text; `None` for an empty field.
    fn numeral(&self) -> Option<String>;
}
impl Numeral for String {
    fn numeral(&self) -> Option<String> {
        (!self.trim().is_empty()).then(|| self.clone())
    }
}
impl<T: Numeral> Numeral for Option<T> {
    fn numeral(&self) -> Option<String> {
        self.as_ref().and_then(Numeral::numeral)
    }
}
impl<T: Numeral> Numeral for &T {
    fn numeral(&self) -> Option<String> {
        (**self).numeral()
    }
}
macro_rules! numbers {
    ($($t:ty),*) => { $(
        impl Number for $t {}
        impl Numeral for $t {
            fn numeral(&self) -> Option<String> { Some(self.to_string()) }
        }
    )* };
}
numbers!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize, f32, f64);

/// Whether `a` compares to `b` as `ok` says. An empty field passes.
pub fn compare_numbers(a: &impl Number, b: &impl Number, ok: fn(f64, f64) -> bool) -> bool {
    match (a.measure(), b.measure()) {
        (Some(a), Some(b)) => ok(a, b),
        _ => true,
    }
}

/// `value` is `step` some whole number of times.
pub fn multiple_of(value: &impl Number, step: f64) -> bool {
    value.measure().is_none_or(|n| {
        if n.fract() == 0.0 && step.fract() == 0.0 {
            return n % step == 0.0;
        }
        let times = n / step;
        // 0.3 / 0.1 is 2.9999999999999996.
        (times - times.round()).abs() <= 4.0 * f64::EPSILON * times.abs().max(1.0)
    })
}

/// A number with at most `max` digits after the point.
pub fn max_decimals(value: &impl Numeral, max: usize) -> bool {
    let Some(text) = value.numeral() else { return true };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let number = text.strip_prefix('-').unwrap_or(&text);
    match number.split_once('.') {
        Some((whole, decimals)) => digits(whole) && digits(decimals) && decimals.len() <= max,
        None => digits(number),
    }
}

/// Whether every one of these fields is filled in.
pub fn all_present(fields: &[&dyn Presence]) -> bool {
    fields.iter().all(|f| f.is_present())
}
/// Whether at least one of these fields is filled in.
pub fn any_present(fields: &[&dyn Presence]) -> bool {
    fields.iter().any(|f| f.is_present())
}

/// Lists, for the `each` rule.
#[diagnostic::on_unimplemented(message = "the rule `each` needs a list, not `{Self}`", note = "use it on a `Vec` or an `Option<Vec>`")]
pub trait Items {
    /// The type of an item.
    type Item;
    /// The items, none for `None`.
    fn items(&self) -> &[Self::Item];
}
impl<T> Items for Vec<T> {
    type Item = T;
    fn items(&self) -> &[T] {
        self
    }
}
impl<T> Items for Option<Vec<T>> {
    type Item = T;
    fn items(&self) -> &[T] {
        self.as_deref().unwrap_or_default()
    }
}

/// The limits of a `dimensions(...)` rule, in pixels.
#[derive(Debug, Clone, Copy, Default)]
pub struct Dimensions {
    /// Exactly this wide.
    pub width: Option<usize>,
    /// Exactly this high.
    pub height: Option<usize>,
    /// At least this wide.
    pub min_width: Option<usize>,
    /// At least this high.
    pub min_height: Option<usize>,
    /// At most this wide.
    pub max_width: Option<usize>,
    /// At most this high.
    pub max_height: Option<usize>,
    /// Width to height, like 16 to 9.
    pub ratio: Option<(usize, usize)>,
}

/// Every file is an image within the limits.
pub fn dimensions(value: &impl Files, limits: Dimensions) -> bool {
    value.files().into_iter().all(|file| fits(file, limits))
}

fn fits(file: &UploadedFile, l: Dimensions) -> bool {
    if !file.is_image() {
        return false;
    }
    let Ok(size) = imagesize::blob_size(file.bytes()) else { return false };
    let (w, h) = (size.width, size.height);
    let ratio = l.ratio.is_none_or(|(a, b)| {
        // One pixel of rounding is fine: 1366x768 counts as 16/9.
        (w as f64 - h as f64 * a as f64 / b as f64).abs() <= 1.0
    });
    ratio
        && l.width.is_none_or(|n| w == n)
        && l.height.is_none_or(|n| h == n)
        && l.min_width.is_none_or(|n| w >= n)
        && l.min_height.is_none_or(|n| h >= n)
        && l.max_width.is_none_or(|n| w <= n)
        && l.max_height.is_none_or(|n| h <= n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_rules() {
        type Case<'a> = (fn(&str) -> bool, &'a [&'a str], &'a [&'a str]);
        let cases: &[Case] = &[
            (alpha, &["Ann", "Zoë", "प्रकाश"], &["Ann1", "a b", "a-b"]),
            (alpha_num, &["Ann1", "प्र२"], &["a_b", "a b"]),
            (alpha_dash, &["my-post_1"], &["a b", "a.b"]),
            (ascii, &["a b!"], &["é"]),
            (lowercase, &["abc-1"], &["Abc"]),
            (uppercase, &["ABC-1"], &["ABc"]),
            (ip, &["127.0.0.1", "::1"], &["256.1.1.1", "localhost"]),
            (ipv4, &["127.0.0.1"], &["::1"]),
            (ipv6, &["2001:db8::1"], &["127.0.0.1"]),
            (mac_address, &["00:1a:2B:3c:4d:5e", "00-1a-2b-3c-4d-5e"], &["00:1a:2b:3c:4d", "00:1a-2b:3c:4d:5e", "001a2b3c4d5e"]),
            (hex_color, &["#fff", "#1a2B3c", "#1a2b3cff"], &["fff", "#ff", "#ggg", "#12345"]),
            (uuid, &["0190a5d2-7b3c-7def-8a1b-2c3d4e5f6071"], &["0190a5d2", "0190a5d27b3c7def8a1b2c3d4e5f6071"]),
            (ulid, &["01ARZ3NDEKTSV4RRFFQ69G5FAV"], &["01ARZ3"]),
            (json, &["{\"a\":[1]}", "3"], &["{a:1}", "{} x"]),
        ];
        for (i, (rule, good, bad)) in cases.iter().enumerate() {
            good.iter().for_each(|s| assert!(rule(s), "rule {i} refused {s}"));
            bad.iter().for_each(|s| assert!(!rule(s), "rule {i} allowed {s}"));
        }
        assert!(digits("012345", 6, 6) && !digits("12345", 6, 6) && !digits("-1234", 5, 5) && !digits("१२", 1, 9));
    }

    #[test]
    fn numbers() {
        assert!(multiple_of(&0.3, 0.1) && multiple_of(&15, 5.0) && multiple_of(&None::<i64>, 5.0) && multiple_of(&-10, 5.0));
        assert!(!multiple_of(&0.35, 0.1) && !multiple_of(&12, 5.0));
        assert!(max_decimals(&19.99, 2) && max_decimals(&5, 0) && max_decimals(&"-1.50".to_string(), 2) && max_decimals(&0.1f32, 1));
        for bad in ["1.234", "abc", "1.", ".5", "1.2.3", "+1"] {
            assert!(!max_decimals(&bad.to_string(), 2), "{bad}");
        }
        assert!(!max_decimals(&f64::NAN, 2));
    }

    #[test]
    fn passwords() {
        assert!(weak_password("Str0ng-pass", 8, true, true, true, true).is_empty());
        assert_eq!(
            weak_password("abc", 8, true, true, true, true),
            ["min.characters", "password.mixed_case", "password.numbers", "password.symbols"]
        );
        assert_eq!(weak_password("12345678", 8, true, false, false, false), ["password.letters"]);
    }

    #[test]
    fn an_invalid_pattern_never_passes() {
        static BAD: OnceLock<Option<Regex>> = OnceLock::new();
        static GOOD: OnceLock<Option<Regex>> = OnceLock::new();
        assert!(!regex_avoided(&BAD, "(", "x"));
        assert!(regex_avoided(&GOOD, "[0-9]", "x") && !regex_avoided(&GOOD, "[0-9]", "1"));
    }

    #[test]
    fn image_sizes() {
        let png = |w: u32, h: u32| {
            let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
            data.extend([w.to_be_bytes(), h.to_be_bytes()].concat());
            data.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
            UploadedFile::new("a.png", data)
        };
        let wide = Dimensions { ratio: Some((16, 9)), min_width: Some(1000), ..Default::default() };
        assert!(dimensions(&png(1366, 768), wide) && dimensions(&None::<UploadedFile>, wide));
        assert!(!dimensions(&png(1366, 800), wide) && !dimensions(&png(160, 90), wide));
        assert!(!dimensions(&UploadedFile::new("a.png", "text"), Dimensions::default()));
    }
}

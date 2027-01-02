//! Numbers as people write them: the [`Num`] trait adds methods to every
//! number.
//!
//! ```
//! use chyabrung_core::number::Num;
//!
//! assert_eq!(1250000.comma(), "1,250,000");
//! assert_eq!(1250000.lakh_comma(), "12,50,000");
//! assert_eq!(1250000.in_words(), "one million two hundred fifty thousand");
//! assert_eq!(1250000.in_lakh_words(), "twelve lakh fifty thousand");
//! assert_eq!(1250000.in_nepali_words(), "बाह्र लाख पचास हजार");
//! assert_eq!(1250000.money("NPR"), "Rs. 12,50,000.00");
//! ```

const ENGLISH: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", "thirteen",
    "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

#[rustfmt::skip]
const NEPALI: [&str; 100] = [
    "शून्य", "एक", "दुई", "तीन", "चार", "पाँच", "छ", "सात", "आठ", "नौ",
    "दश", "एघार", "बाह्र", "तेह्र", "चौध", "पन्ध्र", "सोह्र", "सत्र", "अठार", "उन्नाइस",
    "बीस", "एक्काइस", "बाइस", "तेइस", "चौबीस", "पच्चीस", "छब्बीस", "सत्ताइस", "अट्ठाइस", "उनन्तीस",
    "तीस", "एकतीस", "बत्तीस", "तेत्तीस", "चौँतीस", "पैँतीस", "छत्तीस", "सैँतीस", "अठतीस", "उनन्चालीस",
    "चालीस", "एकचालीस", "बयालीस", "त्रिचालीस", "चवालीस", "पैँतालीस", "छयालीस", "सतचालीस", "अठचालीस", "उनन्चास",
    "पचास", "एकाउन्न", "बाउन्न", "त्रिपन्न", "चउन्न", "पचपन्न", "छपन्न", "सन्ताउन्न", "अन्ठाउन्न", "उनन्साठी",
    "साठी", "एकसट्ठी", "बयसट्ठी", "त्रिसट्ठी", "चौँसट्ठी", "पैँसट्ठी", "छयसट्ठी", "सतसट्ठी", "अठसट्ठी", "उनन्सत्तरी",
    "सत्तरी", "एकहत्तर", "बहत्तर", "त्रिहत्तर", "चौहत्तर", "पचहत्तर", "छयहत्तर", "सतहत्तर", "अठहत्तर", "उनासी",
    "असी", "एकासी", "बयासी", "त्रियासी", "चौरासी", "पचासी", "छयासी", "सतासी", "अठासी", "उनान्नब्बे",
    "नब्बे", "एकान्नब्बे", "बयान्नब्बे", "त्रियान्नब्बे", "चौरान्नब्बे", "पन्चान्नब्बे", "छयान्नब्बे", "सन्तान्नब्बे", "अन्ठान्नब्बे", "उनान्सय",
];

/// The units above a hundred, largest first.
type Units = [(u128, &'static str)];
const MILLIONS: &Units =
    &[(1_000_000_000_000, "trillion"), (1_000_000_000, "billion"), (1_000_000, "million"), (1_000, "thousand"), (100, "hundred")];
const LAKHS: &Units = &[
    (100_000_000_000, "kharab"),
    (1_000_000_000, "arab"),
    (10_000_000, "crore"),
    (100_000, "lakh"),
    (1_000, "thousand"),
    (100, "hundred"),
];
const NEPALI_UNITS: &Units =
    &[(100_000_000_000, "खर्ब"), (1_000_000_000, "अर्ब"), (10_000_000, "करोड"), (100_000, "लाख"), (1_000, "हजार"), (100, "सय")];

fn spell(n: u128, units: &Units, small: fn(usize) -> String) -> String {
    let Some(&(size, name)) = units.iter().find(|(size, _)| n >= *size) else { return small(n as usize) };
    let mut out = format!("{} {name}", spell(n / size, units, small));
    if !n.is_multiple_of(size) {
        out = format!("{out} {}", spell(n % size, units, small));
    }
    out
}

fn small_english(n: usize) -> String {
    match (n / 10, n % 10) {
        _ if n < 20 => ENGLISH[n].into(),
        (tens, 0) => TENS[tens].into(),
        (tens, ones) => format!("{}-{}", TENS[tens], ENGLISH[ones]),
    }
}
fn small_nepali(n: usize) -> String {
    NEPALI[n].into()
}

fn english(n: u128) -> String {
    spell(n, MILLIONS, small_english)
}
pub(crate) fn nepali(n: u128) -> String {
    spell(n, NEPALI_UNITS, small_nepali)
}

/// `twenty-one` to `twenty-first`.
fn ordinal(words: &str) -> String {
    let (start, last) = words.split_at(words.rfind([' ', '-']).map_or(0, |i| i + 1));
    let last = match last {
        "one" => "first".into(),
        "two" => "second".into(),
        "three" => "third".into(),
        "five" => "fifth".into(),
        "eight" => "eighth".into(),
        "nine" => "ninth".into(),
        "twelve" => "twelfth".into(),
        w => w.strip_suffix('y').map_or_else(|| format!("{w}th"), |tens| format!("{tens}ieth")),
    };
    format!("{start}{last}")
}

/// A day in English: `fifth October two thousand twenty-six`.
pub(crate) fn day_in_words(year: i32, month: &str, day: i32) -> String {
    let before = if year < 0 { "minus " } else { "" };
    format!("{} {month} {before}{}", ordinal(&english(day.unsigned_abs().into())), english(year.unsigned_abs().into()))
}

/// The digits of `text` in Nepali: `2083` to `२०८३`.
pub fn nepali_digits(text: &str) -> String {
    text.chars().map(|c| c.to_digit(10).and_then(|n| char::from_u32('०' as u32 + n)).unwrap_or(c)).collect()
}

/// The Nepali digits of `text` as `0` to `9`: `२०८३` to `2083`.
pub fn plain_digits(text: &str) -> String {
    text.chars().map(|c| if ('०'..='९').contains(&c) { char::from(b'0' + (c as u32 - '०' as u32) as u8) } else { c }).collect()
}

/// A number written out, in its parts.
#[doc(hidden)]
pub struct Parts {
    negative: bool,
    whole: String,
    fraction: String,
}

impl Parts {
    /// Reads `-12.5`. Nothing for `NaN` and infinity.
    fn read(text: &str) -> Option<Self> {
        let (negative, text) = text.strip_prefix('-').map_or((false, text), |t| (true, t));
        let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        let zero = text.bytes().all(|b| matches!(b, b'0' | b'.'));
        (!whole.is_empty() && digits(whole) && digits(fraction))
            .then(|| Self { negative: negative && !zero, whole: whole.into(), fraction: fraction.into() })
    }
    fn minus(&self) -> &'static str {
        if self.negative {
            "-"
        } else {
            ""
        }
    }
    /// With commas: the last three digits, then groups of `size`.
    fn grouped(&self, size: usize) -> String {
        let (start, end) = self.whole.split_at(self.whole.len().saturating_sub(3));
        let mut out = String::new();
        for (i, c) in start.chars().enumerate() {
            out.push(c);
            if (start.len() - i - 1) % size == 0 {
                out.push(',');
            }
        }
        out.push_str(end);
        if !self.fraction.is_empty() {
            out = format!("{out}.{}", self.fraction);
        }
        out
    }
    fn words(&self, units: &Units, small: fn(usize) -> String, minus: &str, point: &str) -> Option<String> {
        let mut out = if self.negative { format!("{minus} ") } else { String::new() };
        out.push_str(&spell(self.whole.parse().ok()?, units, small));
        if !self.fraction.is_empty() {
            out = format!("{out} {point}");
            for digit in self.fraction.bytes() {
                out = format!("{out} {}", small(usize::from(digit - b'0')));
            }
        }
        Some(out)
    }
    /// Rupees and paisa, from a number with two decimals.
    fn rupees(&self) -> Option<(u128, u128)> {
        Some((self.whole.parse().ok()?, self.fraction.parse().ok()?))
    }
}

/// The currencies that don't have two decimals (ISO 4217).
const NO_DECIMALS: &[&str] =
    &["BIF", "CLP", "DJF", "GNF", "ISK", "JPY", "KMF", "KRW", "PYG", "RWF", "UGX", "UYI", "VND", "VUV", "XAF", "XOF", "XPF"];
const THREE_DECIMALS: &[&str] = &["BHD", "IQD", "JOD", "KWD", "LYD", "OMR", "TND"];
const FOUR_DECIMALS: &[&str] = &["CLF", "UYW"];

fn decimals(code: &str) -> usize {
    match code {
        c if NO_DECIMALS.contains(&c) => 0,
        c if THREE_DECIMALS.contains(&c) => 3,
        c if FOUR_DECIMALS.contains(&c) => 4,
        _ => 2,
    }
}

/// How a currency is written: its sign, whether it counts in lakhs, and its decimals.
fn currency(code: &str) -> (String, bool, usize) {
    let code = code.trim().to_ascii_uppercase();
    let (sign, lakhs) = match code.as_str() {
        "NPR" => ("Rs. ", true),
        "INR" => ("₹", true),
        "USD" => ("$", false),
        "EUR" => ("€", false),
        "GBP" => ("£", false),
        "JPY" => ("¥", false),
        "" => ("", false),
        other => return (format!("{other} "), false, decimals(other)),
    };
    (sign.into(), lakhs, decimals(&code))
}

/// Methods for every number: `125000.money("NPR")`.
pub trait Num {
    /// The number as text, rounded to `decimals` if given.
    #[doc(hidden)]
    fn text(&self, decimals: Option<usize>) -> String;

    /// With commas: `1250000.comma()` is `1,250,000`.
    fn comma(&self) -> String {
        let text = self.text(None);
        Parts::read(&text).map_or(text, |p| format!("{}{}", p.minus(), p.grouped(3)))
    }
    /// With commas the way Nepal and India write them: `1250000.lakh_comma()`
    /// is `12,50,000`.
    fn lakh_comma(&self) -> String {
        let text = self.text(None);
        Parts::read(&text).map_or(text, |p| format!("{}{}", p.minus(), p.grouped(2)))
    }
    /// In Nepali digits: `2083.nepali_digits()` is `२०८३`.
    fn nepali_digits(&self) -> String {
        nepali_digits(&self.text(None))
    }

    /// In words: `1250000.in_words()` is `one million two hundred fifty thousand`.
    fn in_words(&self) -> String {
        let text = self.text(None);
        Parts::read(&text).and_then(|p| p.words(MILLIONS, small_english, "minus", "point")).unwrap_or(text)
    }
    /// In words with lakh and crore: `1250000.in_lakh_words()` is
    /// `twelve lakh fifty thousand`.
    fn in_lakh_words(&self) -> String {
        let text = self.text(None);
        Parts::read(&text).and_then(|p| p.words(LAKHS, small_english, "minus", "point")).unwrap_or(text)
    }
    /// In Nepali words: `1250000.in_nepali_words()` is `बाह्र लाख पचास हजार`.
    fn in_nepali_words(&self) -> String {
        let text = self.text(None);
        Parts::read(&text).and_then(|p| p.words(NEPALI_UNITS, small_nepali, "माइनस", "दशमलव")).unwrap_or(text)
    }

    /// An amount of money: `125000.money("NPR")` is `Rs. 1,25,000.00`. It takes
    /// any currency code; `NPR`, `INR`, `USD`, `EUR`, `GBP` and `JPY` have a sign.
    /// Each has its own decimals: `KRW 5,000`, `KWD 1.250`.
    fn money(&self, code: &str) -> String {
        let (sign, lakhs, decimals) = currency(code);
        let text = self.text(Some(decimals));
        let Some(p) = Parts::read(&text) else { return format!("{sign}{text}") };
        format!("{}{sign}{}", p.minus(), p.grouped(if lakhs { 2 } else { 3 }))
    }
    /// Rupees in Nepali: `125000.nepali_money()` is `रु. १,२५,०००.००`.
    fn nepali_money(&self) -> String {
        nepali_digits(&self.money("NPR")).replacen("Rs.", "रु.", 1)
    }
    /// Rupees in words, for bills and cheques: `1250.5.rupees_in_words()` is
    /// `one thousand two hundred fifty rupees and fifty paisa only`.
    fn rupees_in_words(&self) -> String {
        let text = self.text(Some(2));
        let Some((p, (rupees, paisa))) = Parts::read(&text).and_then(|p| p.rupees().map(|r| (p, r))) else { return text };
        let minus = if p.negative { "minus " } else { "" };
        let unit = if rupees == 1 { "rupee" } else { "rupees" };
        if rupees == 0 && paisa > 0 {
            return format!("{minus}{} paisa only", english(paisa));
        }
        let paisa = if paisa > 0 { format!(" and {} paisa", english(paisa)) } else { String::new() };
        format!("{minus}{} {unit}{paisa} only", spell(rupees, LAKHS, small_english))
    }
    /// Rupees in Nepali words: `1250.5.rupees_in_nepali_words()` is
    /// `एक हजार दुई सय पचास रुपैयाँ पचास पैसा मात्र`.
    fn rupees_in_nepali_words(&self) -> String {
        let text = self.text(Some(2));
        let Some((p, (rupees, paisa))) = Parts::read(&text).and_then(|p| p.rupees().map(|r| (p, r))) else { return text };
        let minus = if p.negative { "माइनस " } else { "" };
        if rupees == 0 && paisa > 0 {
            return format!("{minus}{} पैसा मात्र", nepali(paisa));
        }
        let paisa = if paisa > 0 { format!(" {} पैसा", nepali(paisa)) } else { String::new() };
        format!("{minus}{} रुपैयाँ{paisa} मात्र", nepali(rupees))
    }
}

macro_rules! whole {
    ($($t:ty),*) => {$(
        impl Num for $t {
            fn text(&self, decimals: Option<usize>) -> String {
                match decimals {
                    Some(n) if n > 0 => format!("{self}.{}", "0".repeat(n)),
                    _ => self.to_string(),
                }
            }
        }
    )*};
}
whole!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

macro_rules! decimal {
    ($($t:ty),*) => {$(
        impl Num for $t {
            fn text(&self, decimals: Option<usize>) -> String {
                let text = self.to_string();
                match decimals {
                    Some(n) => round(&text, n).unwrap_or(text),
                    None => text,
                }
            }
        }
    )*};
}
decimal!(f32, f64);

/// Rounds `2.675` to `2.68` the way people do, half away from zero, on the
/// digits as written. `format!("{:.2}")` gives `2.67`, because the closest
/// `f64` is a little less. Nothing if `text` is not a plain number.
fn round(text: &str, decimals: usize) -> Option<String> {
    let p = Parts::read(text)?;
    let kept = p.fraction.get(..decimals).unwrap_or(&p.fraction);
    let up = p.fraction.as_bytes().get(decimals).is_some_and(|d| *d >= b'5');
    let mut digits = format!("{}{kept:0<decimals$}", p.whole).into_bytes();
    if up {
        match digits.iter().rposition(|d| *d != b'9') {
            Some(i) => {
                digits[i] += 1;
                digits[i + 1..].fill(b'0');
            }
            None => {
                digits.fill(b'0');
                digits.insert(0, b'1');
            }
        }
    }
    let digits: String = digits.into_iter().map(char::from).collect();
    let (whole, fraction) = digits.split_at(digits.len() - decimals);
    let point = if decimals > 0 { "." } else { "" };
    Some(format!("{}{whole}{point}{fraction}", p.minus()))
}

/// A decimal number as text, such as a `DECIMAL` column: every digit counts,
/// also those an `f64` has no room for.
pub(crate) struct DecimalText(String);

impl DecimalText {
    /// Reads `-1250.50`. Nothing for other text.
    pub(crate) fn read(text: &str) -> Option<Self> {
        let p = Parts::read(text)?;
        let whole = p.whole.trim_start_matches('0');
        let whole = if whole.is_empty() { "0" } else { whole };
        let fraction = p.fraction.trim_end_matches('0');
        let point = if fraction.is_empty() { "" } else { "." };
        Some(Self(format!("{}{whole}{point}{fraction}", p.minus())))
    }
}

impl Num for DecimalText {
    fn text(&self, decimals: Option<usize>) -> String {
        decimals.and_then(|n| round(&self.0, n)).unwrap_or_else(|| self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_and_commas() {
        for (n, comma, lakh) in [
            (0, "0", "0"),
            (999, "999", "999"),
            (1_000, "1,000", "1,000"),
            (12_345, "12,345", "12,345"),
            (123_456, "123,456", "1,23,456"),
            (12_345_678, "12,345,678", "1,23,45,678"),
            (-123_456, "-123,456", "-1,23,456"),
        ] {
            assert_eq!((n.comma().as_str(), n.lakh_comma().as_str()), (comma, lakh));
        }
        assert_eq!(1234567.5.comma(), "1,234,567.5");
        assert_eq!(f64::NAN.comma(), "NaN");
        assert_eq!(2083.nepali_digits(), "२०८३");
        assert_eq!(plain_digits("२०८३-०६"), "2083-06");
    }

    #[test]
    fn words() {
        for (n, english, lakh, nepali) in [
            (0, "zero", "zero", "शून्य"),
            (21, "twenty-one", "twenty-one", "एक्काइस"),
            (100, "one hundred", "one hundred", "एक सय"),
            (2083, "two thousand eighty-three", "two thousand eighty-three", "दुई हजार त्रियासी"),
            (1_250_000, "one million two hundred fifty thousand", "twelve lakh fifty thousand", "बाह्र लाख पचास हजार"),
            (30_000_007, "thirty million seven", "three crore seven", "तीन करोड सात"),
            (-5, "minus five", "minus five", "माइनस पाँच"),
        ] {
            assert_eq!((n.in_words(), n.in_lakh_words(), n.in_nepali_words()), (english.into(), lakh.into(), nepali.into()));
        }
        assert_eq!(12.05.in_words(), "twelve point zero five");
        assert_eq!(12.5.in_nepali_words(), "बाह्र दशमलव पाँच");
        assert!(u128::MAX.in_words().ends_with("four hundred fifty-five"));
        assert!(NEPALI.iter().enumerate().all(|(i, w)| !NEPALI[..i].contains(w)));
        for (n, want) in [(1, "first"), (2, "second"), (12, "twelfth"), (20, "twentieth"), (23, "twenty-third"), (32, "thirty-second")] {
            assert_eq!(ordinal(&english(n)), want);
        }
    }

    #[test]
    fn money() {
        assert_eq!(125000.money("NPR"), "Rs. 1,25,000.00");
        assert_eq!((-1234.567).money("usd"), "-$1,234.57");
        assert_eq!((-0.001).money("USD"), "$0.00");
        assert_eq!(125000.money("JPY"), "¥125,000");
        assert_eq!(125000.money("AED"), "AED 125,000.00");
        assert_eq!(125000.5.nepali_money(), "रु. १,२५,०००.५०");
        assert_eq!(1.rupees_in_words(), "one rupee only");
        assert_eq!(125000.75.rupees_in_words(), "one lakh twenty-five thousand rupees and seventy-five paisa only");
        assert_eq!(125000.75.rupees_in_nepali_words(), "एक लाख पच्चीस हजार रुपैयाँ पचहत्तर पैसा मात्र");
        assert_eq!(19.999.rupees_in_words(), "twenty rupees only");
        assert_eq!((0.5.rupees_in_words(), 0.5.rupees_in_nepali_words()), ("fifty paisa only".into(), "पचास पैसा मात्र".into()));
        assert_eq!((0.rupees_in_words(), (-0.01).rupees_in_words()), ("zero rupees only".into(), "minus one paisa only".into()));
        for (code, want) in [("KRW", "KRW 1,235"), ("kwd", "KWD 1,234.568"), ("CLF", "CLF 1,234.5678"), ("AED", "AED 1,234.57"), ("", "1,234.57")] {
            assert_eq!(1234.5678.money(code), want);
        }
    }

    #[test]
    fn money_rounds_half_up() {
        for (n, usd, jpy) in [
            (1.005, "$1.01", "¥1"),
            (2.675, "$2.68", "¥3"),
            (0.125, "$0.13", "¥0"),
            (0.5, "$0.50", "¥1"),
            (2.5, "$2.50", "¥3"),
            (1.004999, "$1.00", "¥1"),
            (999.995, "$1,000.00", "¥1,000"),
            (-1.005, "-$1.01", "-¥1"),
            (-0.004, "$0.00", "¥0"),
            (1e21, "$1,000,000,000,000,000,000,000.00", "¥1,000,000,000,000,000,000,000"),
        ] {
            assert_eq!((n.money("USD").as_str(), n.money("JPY").as_str()), (usd, jpy), "{n}");
        }
        assert_eq!(1.005_f32.money("USD"), "$1.01");
        assert_eq!(f64::NAN.money("USD"), "$NaN");
    }

    #[test]
    fn decimal_text_keeps_every_digit() {
        let read = |s| DecimalText::read(s).unwrap();
        assert_eq!(read("12345678901234567890.125").money("USD"), "$12,345,678,901,234,567,890.13");
        assert_eq!(read("9007199254740993.10").comma(), "9,007,199,254,740,993.1");
        assert_eq!(read("10.00").in_words(), "ten");
        assert_eq!(read("-0.00").money("USD"), "$0.00");
        assert_eq!(read("007.50").comma(), "7.5");
        for bad in ["", "-", "1e3", "x", "1.2.3", ".5"] {
            assert!(DecimalText::read(bad).is_none(), "{bad}");
        }
    }
}

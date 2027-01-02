//! AD dates written in Nepali.

use super::bs::{DAYS_NE, SHORT_DAYS_NE};
use super::{expand, write_format, Result};
use crate::number;
use jiff::Zoned;

const MONTHS: [&str; 12] =
    ["जनवरी", "फेब्रुअरी", "मार्च", "अप्रिल", "मे", "जुन", "जुलाई", "अगस्ट", "सेप्टेम्बर", "अक्टोबर", "नोभेम्बर", "डिसेम्बर"];

fn month(z: &Zoned) -> &'static str {
    MONTHS[z.month() as usize - 1]
}

pub(super) fn format(pattern: &str, z: &Zoned) -> Result<String> {
    write_format(pattern, z)?;
    let weekday = z.weekday().to_sunday_zero_offset() as usize;
    let mut out = String::new();
    let pattern = expand(pattern);
    let mut rest = pattern.as_str();
    while let Some(at) = rest.find('%') {
        out.push_str(&rest[..at]);
        // A directive is `%`, its options such as `-` or `3`, and a letter.
        let end = rest[at + 1..].find(|c: char| c.is_ascii_alphabetic() || c == '%').map_or(rest.len(), |i| at + i + 2);
        let directive = &rest[at..end];
        rest = &rest[end..];
        match directive.chars().last() {
            Some('B' | 'b' | 'h') => out.push_str(month(z)),
            Some('A') => out.push_str(DAYS_NE[weekday]),
            Some('a') => out.push_str(SHORT_DAYS_NE[weekday]),
            Some('p' | 'P') => out.push_str(if z.hour() < 12 { "पूर्वाह्न" } else { "अपराह्न" }),
            _ => out.push_str(&number::nepali_digits(&write_format(directive, z)?)),
        }
    }
    out.push_str(rest);
    Ok(out)
}

pub(super) fn in_words(z: &Zoned) -> String {
    let words = |n: i32| number::nepali(n.unsigned_abs().into());
    let era = if z.year() < 0 { "सन् माइनस" } else { "सन्" };
    format!("{era} {} {} {}", words(z.year().into()), month(z), words(z.day().into()))
}

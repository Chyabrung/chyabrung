//! Bikram Sambat, the calendar of Nepal.

mod years;

use super::{Date, Result, Span, TimeError, Timestamp, Weekday, ZonedDateTime};
use crate::number::{self, nepali_digits, plain_digits};
use crate::openapi::{Components, ToSchema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use years::{FIRST, MONTHS};

const LAST: i32 = FIRST + MONTHS.len() as i32 - 1;
const NEPAL: &str = "Asia/Kathmandu";

const MONTHS_EN: [&str; 12] =
    ["Baisakh", "Jestha", "Ashadh", "Shrawan", "Bhadra", "Ashwin", "Kartik", "Mangsir", "Poush", "Magh", "Falgun", "Chaitra"];
const MONTHS_NE: [&str; 12] = ["वैशाख", "जेठ", "असार", "साउन", "भदौ", "असोज", "कात्तिक", "मंसिर", "पुस", "माघ", "फागुन", "चैत"];
const DAYS_EN: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
pub(super) const DAYS_NE: [&str; 7] = ["आइतबार", "सोमबार", "मंगलबार", "बुधबार", "बिहीबार", "शुक्रबार", "शनिबार"];
const SHORT_DAYS_EN: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
pub(super) const SHORT_DAYS_NE: [&str; 7] = ["आइत", "सोम", "मंगल", "बुध", "बिही", "शुक्र", "शनि"];

/// A day in Bikram Sambat (BS), the calendar of Nepal. Written `2083-06-19`.
///
/// ```
/// use chyabrung_core::prelude::*;
///
/// # fn main() -> Result<()> {
/// let day = civil::date(2026, 10, 5).to_bs()?;
/// assert_eq!(day.to_string(), "2083-06-19");
/// assert_eq!(day.format("%-d %B %Y"), "19 Ashwin 2083");
/// assert_eq!(day.format_nepali("%Y %B %-d, %A"), "२०८३ असोज १९, सोमबार");
/// assert_eq!(day.to_ad(), civil::date(2026, 10, 5));
/// # Ok(()) }
/// ```
///
/// It knows the years 1975 to 2099. `today()`, `is_today()` and the like use
/// the day in Nepal.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BsDate {
    year: i32,
    month: i32,
    day: i32,
}

fn out_of_range() -> TimeError {
    TimeError(format!("the date is outside the BS years {FIRST} to {LAST}"))
}

/// The first day in the table, 1 Baisakh 1975.
fn first_day() -> jiff::civil::Date {
    jiff::civil::date(1918, 4, 13)
}

fn months_of(year: i32) -> Option<&'static [u8; 12]> {
    MONTHS.get(usize::try_from(year - FIRST).ok()?)
}

/// The number at the start of `text`, of at most `most` digits.
fn take_number(text: &mut &str, most: usize) -> Option<i32> {
    let len = text.bytes().take(most).take_while(u8::is_ascii_digit).count();
    let (number, rest) = text.split_at(len);
    *text = rest;
    number.parse().ok()
}

impl BsDate {
    /// The day `year`-`month`-`day`, or an error if there is no such day:
    /// `BsDate::new(2083, 6, 19)?`.
    pub fn new(year: i32, month: i32, day: i32) -> Result<Self> {
        let months = months_of(year).ok_or_else(out_of_range)?;
        let days = usize::try_from(month - 1).ok().and_then(|m| months.get(m));
        match days {
            Some(days) if (1..=i32::from(*days)).contains(&day) => Ok(Self { year, month, day }),
            _ => Err(TimeError(format!("there is no day {year:04}-{month:02}-{day:02} in BS"))),
        }
    }
    /// Today in Nepal.
    ///
    /// # Panics
    ///
    /// If the clock is outside the BS years 1975 to 2099.
    #[track_caller]
    pub fn today() -> Self {
        match super::now().to_bs() {
            Ok(d) => d,
            Err(e) => panic!("{e}"),
        }
    }
    /// The same day in the international calendar (AD).
    pub fn to_ad(&self) -> Date {
        let years = &MONTHS[..(self.year - FIRST) as usize];
        let days = years.iter().flatten().chain(&self.months()[..self.month as usize - 1]).map(|d| i64::from(*d)).sum::<i64>();
        Date(first_day().saturating_add(jiff::Span::new().days(days + i64::from(self.day) - 1)))
    }
    fn from_ad(date: Date) -> Result<Self> {
        let mut left = super::days_between(first_day(), date.0);
        if left < 0 {
            return Err(out_of_range());
        }
        for (year, months) in (FIRST..).zip(&MONTHS) {
            for (month, days) in (1..).zip(months) {
                if left < i64::from(*days) {
                    return Ok(Self { year, month, day: left as i32 + 1 });
                }
                left -= i64::from(*days);
            }
        }
        Err(out_of_range())
    }

    fn months(&self) -> &'static [u8; 12] {
        &MONTHS[(self.year - FIRST) as usize]
    }
    /// The year.
    pub fn year(&self) -> i32 {
        self.year
    }
    /// The month, 1 (Baisakh) to 12 (Chaitra).
    pub fn month(&self) -> i32 {
        self.month
    }
    /// The day of the month, 1 to 32.
    pub fn day(&self) -> i32 {
        self.day
    }
    /// The day of the week.
    pub fn weekday(&self) -> Weekday {
        self.to_ad().weekday()
    }
    /// How many days its month has, 29 to 32.
    pub fn days_in_month(&self) -> i32 {
        self.months()[self.month as usize - 1].into()
    }

    /// Format with `%` directives: `format("%-d %B %Y")` gives
    /// `19 Ashwin 2083`. There are `%Y` year, `%m` month, `%d` day, `%B`
    /// month name, `%A` / `%a` weekday name; `%-m` and `%-d` leave out the zero.
    ///
    /// # Panics
    ///
    /// If the pattern has another directive.
    #[track_caller]
    pub fn format(&self, pattern: &str) -> String {
        match self.try_format(pattern) {
            Ok(s) => s,
            Err(e) => panic!("{e}"),
        }
    }
    /// [`format`](Self::format) for a pattern from outside, with an error instead of a panic.
    pub fn try_format(&self, pattern: &str) -> Result<String> {
        self.write(pattern, false)
    }
    /// [`format`](Self::format) in Nepali: `format_nepali("%Y %B %-d")` gives
    /// `२०८३ असोज १९`.
    ///
    /// # Panics
    ///
    /// Like [`format`](Self::format).
    #[track_caller]
    pub fn format_nepali(&self, pattern: &str) -> String {
        match self.try_format_nepali(pattern) {
            Ok(s) => s,
            Err(e) => panic!("{e}"),
        }
    }
    /// [`format_nepali`](Self::format_nepali) for a pattern from outside, with an error instead of a panic.
    pub fn try_format_nepali(&self, pattern: &str) -> Result<String> {
        self.write(pattern, true)
    }
    fn write(&self, pattern: &str, nepali: bool) -> Result<String> {
        let number = |text: String| if nepali { nepali_digits(&text) } else { text };
        let (months, days, short_days) = if nepali { (MONTHS_NE, DAYS_NE, SHORT_DAYS_NE) } else { (MONTHS_EN, DAYS_EN, SHORT_DAYS_EN) };
        let weekday = self.weekday().to_sunday_zero_offset() as usize;
        let mut out = String::new();
        read_pattern(pattern, |part| {
            match part {
                Part::Text(c) => out.push(c),
                Part::Year => out.push_str(&number(format!("{:04}", self.year))),
                Part::Month(true) => out.push_str(&number(format!("{:02}", self.month))),
                Part::Month(false) => out.push_str(&number(self.month.to_string())),
                Part::Day(true) => out.push_str(&number(format!("{:02}", self.day))),
                Part::Day(false) => out.push_str(&number(self.day.to_string())),
                Part::MonthName => out.push_str(months[self.month as usize - 1]),
                Part::Weekday => out.push_str(days[weekday]),
                Part::ShortWeekday => out.push_str(short_days[weekday]),
            }
            Some(())
        })?;
        Ok(out)
    }
    /// In words: `nineteenth Ashwin two thousand eighty-three`.
    pub fn in_words(&self) -> String {
        number::day_in_words(self.year, MONTHS_EN[self.month as usize - 1], self.day)
    }
    /// In Nepali words: `दुई हजार त्रियासी साल असोज उन्नाइस गते`.
    pub fn in_nepali_words(&self) -> String {
        let words = |n: i32| number::nepali(n.unsigned_abs().into());
        format!("{} साल {} {} गते", words(self.year), MONTHS_NE[self.month as usize - 1], words(self.day))
    }
    /// Read a day written in your own format, in English or Nepali:
    /// `BsDate::strptime("%d/%m/%Y", "19/06/2083")?`. A weekday in it must be
    /// the right one.
    pub fn strptime(pattern: &str, text: &str) -> Result<Self> {
        let plain = plain_digits(text.trim());
        let mut rest = plain.as_str();
        let (mut year, mut month, mut day) = (None, None, None);
        let mut weekdays = Vec::new();
        let mut wrong = false;
        read_pattern(pattern, |part| {
            let read = match part {
                Part::Text(c) => rest.strip_prefix(c).map(|r| rest = r),
                Part::Year => take_number(&mut rest, 4).map(|n| year = Some(n)),
                Part::Month(_) => take_number(&mut rest, 2).map(|n| month = Some(n)),
                Part::Day(_) => take_number(&mut rest, 2).map(|n| day = Some(n)),
                Part::MonthName => take_name(&mut rest, &[MONTHS_EN, MONTHS_NE]).map(|n| month = Some(n as i32 + 1)),
                Part::Weekday => take_name(&mut rest, &[DAYS_EN, DAYS_NE]).map(|n| weekdays.push(n)),
                Part::ShortWeekday => take_name(&mut rest, &[SHORT_DAYS_EN, SHORT_DAYS_NE]).map(|n| weekdays.push(n)),
            };
            wrong |= read.is_none();
            read
        })?;
        let read = match (year, month, day) {
            (Some(y), Some(m), Some(d)) if !wrong && rest.is_empty() => Self::new(y, m, d)?,
            _ => return Err(TimeError(format!("`{text}` is not a BS date written like `{pattern}`"))),
        };
        let weekday = read.weekday().to_sunday_zero_offset() as usize;
        if weekdays.iter().any(|w| *w != weekday) {
            return Err(TimeError(format!("`{text}` has the wrong weekday: {read} is a {}", DAYS_EN[weekday])));
        }
        Ok(read)
    }

    /// This much later: `plus(1.week())`, `plus(1.month())`. Months and years
    /// are those of BS; a month after the 32nd is the last day of the next month.
    ///
    /// # Panics
    ///
    /// If the result is after the BS year 2099. For lengths of time from
    /// outside use [`checked_add`](Self::checked_add).
    #[track_caller]
    pub fn plus(&self, time: impl Into<Span>) -> Self {
        match self.checked_add(time) {
            Ok(d) => d,
            Err(e) => panic!("{e}"),
        }
    }
    /// This much earlier: `minus(3.days())`. Panics like [`plus`](Self::plus).
    #[track_caller]
    pub fn minus(&self, time: impl Into<Span>) -> Self {
        match self.checked_sub(time) {
            Ok(d) => d,
            Err(e) => panic!("{e}"),
        }
    }
    /// [`plus`](Self::plus) with an error instead of a panic.
    pub fn checked_add(&self, time: impl Into<Span>) -> Result<Self> {
        self.shift(time.into(), 1)
    }
    /// [`minus`](Self::minus) with an error instead of a panic.
    pub fn checked_sub(&self, time: impl Into<Span>) -> Result<Self> {
        self.shift(time.into(), -1)
    }
    fn shift(&self, time: Span, sign: i64) -> Result<Self> {
        let day = self.add_months(time.months.saturating_mul(sign))?;
        let days = time.days.saturating_add(time.secs / 86_400).saturating_mul(sign);
        let span = jiff::Span::new().try_days(days).map_err(|_| out_of_range())?;
        Self::from_ad(Date(day.to_ad().0.checked_add(span).map_err(|_| out_of_range())?))
    }
    fn add_months(&self, months: i64) -> Result<Self> {
        let total = self.month_number().checked_add(months).ok_or_else(out_of_range)?;
        let year = i32::try_from(total.div_euclid(12)).ok().filter(|y| (FIRST..=LAST).contains(y)).ok_or_else(out_of_range)?;
        let first = Self { year, month: total.rem_euclid(12) as i32 + 1, day: 1 };
        Ok(Self { day: self.day.min(first.days_in_month()), ..first })
    }
    fn month_number(&self) -> i64 {
        i64::from(self.year) * 12 + i64::from(self.month) - 1
    }
    /// The first day of the month.
    pub fn first_of_month(&self) -> Self {
        Self { day: 1, ..*self }
    }
    /// The last day of the month.
    pub fn last_of_month(&self) -> Self {
        Self { day: self.days_in_month(), ..*self }
    }

    /// The first year of its fiscal year, which starts on 1 Shrawan.
    fn fiscal_start(&self) -> i32 {
        self.year - i32::from(self.month < 4)
    }
    /// The fiscal year of Nepal it is in, from Shrawan to Ashadh: `2083/84`.
    pub fn fiscal_year(&self) -> String {
        let start = self.fiscal_start();
        format!("{start}/{:02}", (start + 1) % 100)
    }
    /// The first day of the fiscal year, 1 Shrawan.
    pub fn first_of_fiscal_year(&self) -> Result<Self> {
        Self::new(self.fiscal_start(), 4, 1)
    }
    /// The last day of the fiscal year, at the end of Ashadh.
    pub fn last_of_fiscal_year(&self) -> Result<Self> {
        Ok(Self::new(self.fiscal_start() + 1, 3, 1)?.last_of_month())
    }

    fn days_from_today(&self) -> i64 {
        super::days_between(nepal_today().0, self.to_ad().0)
    }
    /// Whether it is today.
    pub fn is_today(&self) -> bool {
        self.days_from_today() == 0
    }
    /// Whether it is tomorrow.
    pub fn is_tomorrow(&self) -> bool {
        self.days_from_today() == 1
    }
    /// Whether it is yesterday.
    pub fn is_yesterday(&self) -> bool {
        self.days_from_today() == -1
    }
    /// Whether it is before today.
    pub fn is_past(&self) -> bool {
        self.days_from_today() < 0
    }
    /// Whether it is after today.
    pub fn is_future(&self) -> bool {
        self.days_from_today() > 0
    }
    /// Whether it is from `start` to `end`, both included.
    pub fn is_between(&self, start: impl Into<BsDate>, end: impl Into<BsDate>) -> bool {
        start.into() <= *self && *self <= end.into()
    }
    /// Whole BS years until `other`; negative if `other` is earlier. An age:
    /// `birthday.diff_in_years(BsDate::today())`.
    pub fn diff_in_years(&self, other: impl Into<BsDate>) -> i64 {
        self.diff_in_months(other) / 12
    }
    /// Whole BS months until `other`; negative if `other` is earlier.
    pub fn diff_in_months(&self, other: impl Into<BsDate>) -> i64 {
        let other = other.into();
        let months = other.month_number() - self.month_number();
        // The same day in the month of `other`, or its last day.
        let day = self.day.min(other.days_in_month());
        match months {
            m if m > 0 && day > other.day => m - 1,
            m if m < 0 && day < other.day => m + 1,
            m => m,
        }
    }
    /// Days until `other`; negative if `other` is earlier.
    pub fn diff_in_days(&self, other: impl Into<BsDate>) -> i64 {
        super::days_between(self.to_ad().0, other.into().to_ad().0)
    }

    /// In words: `today`, `tomorrow`, `3 days ago`, `in 4 weeks`.
    pub fn for_humans(&self) -> String {
        self.on_the_utc_clock().for_humans()
    }
    /// In short: `today`, `3d ago`, `in 4w`.
    pub fn compact_for_humans(&self) -> String {
        self.on_the_utc_clock().compact_for_humans()
    }
    /// As far from today in UTC as this is from today in Nepal.
    fn on_the_utc_clock(&self) -> Date {
        Date(super::today().0.saturating_add(jiff::Span::new().days(self.days_from_today())))
    }
}

fn nepal_today() -> Date {
    super::now().in_tz(NEPAL).map_or_else(|_| super::today(), |t| t.date())
}

/// One piece of a pattern; `true` is a number with its zero.
enum Part {
    Text(char),
    Year,
    Month(bool),
    Day(bool),
    MonthName,
    Weekday,
    ShortWeekday,
}

/// Give each piece of `pattern` to `each`, until it returns `None`.
fn read_pattern(pattern: &str, mut each: impl FnMut(Part) -> Option<()>) -> Result<()> {
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        let part = match c {
            '%' => match chars.next() {
                Some('%') => Part::Text('%'),
                Some('Y') => Part::Year,
                Some('m') => Part::Month(true),
                Some('d') => Part::Day(true),
                Some('B') => Part::MonthName,
                Some('A') => Part::Weekday,
                Some('a') => Part::ShortWeekday,
                Some('-') => match chars.next() {
                    Some('m') => Part::Month(false),
                    Some('d') => Part::Day(false),
                    _ => return Err(bad_pattern(pattern)),
                },
                _ => return Err(bad_pattern(pattern)),
            },
            c => Part::Text(c),
        };
        if each(part).is_none() {
            break;
        }
    }
    Ok(())
}

fn bad_pattern(pattern: &str) -> TimeError {
    TimeError(format!("`{pattern}` is not a BS date format (it can have %Y, %m, %-m, %d, %-d, %B, %A and %a)"))
}

/// The place of the name at the start of `text` in its list.
fn take_name<const N: usize>(text: &mut &str, lists: &[[&str; N]]) -> Option<usize> {
    for list in lists {
        for (i, name) in list.iter().enumerate() {
            if text.get(..name.len()).is_some_and(|start| start.eq_ignore_ascii_case(name)) {
                *text = &text[name.len()..];
                return Some(i);
            }
        }
    }
    None
}

impl FromStr for BsDate {
    type Err = TimeError;

    /// Reads `2083-06-19`, also with `/`, without the zeros or in Nepali
    /// digits (`२०८३/६/१९`).
    fn from_str(s: &str) -> Result<Self> {
        let s = s.trim();
        let pattern = if s.contains('/') { "%Y/%m/%d" } else { "%Y-%m-%d" };
        Self::strptime(pattern, s).map_err(|_| TimeError(format!("`{s}` is not a BS date (expected e.g. 2083-06-19)")))
    }
}

impl fmt::Display for BsDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}
impl fmt::Debug for BsDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
impl Serialize for BsDate {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}
impl<'de> Deserialize<'de> for BsDate {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = BsDate;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a BS date like 2083-06-19")
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<BsDate, E> {
                v.parse().map_err(E::custom)
            }
        }
        d.deserialize_any(V)
    }
}
impl ToSchema for BsDate {
    fn schema(_: &mut Components) -> serde_json::Value {
        serde_json::json!({ "type": "string", "description": "A day in Bikram Sambat", "example": "2083-06-19" })
    }
}
impl From<&BsDate> for BsDate {
    fn from(v: &BsDate) -> Self {
        *v
    }
}
impl From<BsDate> for Date {
    fn from(v: BsDate) -> Self {
        v.to_ad()
    }
}

impl Date {
    /// The same day in Bikram Sambat, the calendar of Nepal. An error outside
    /// the BS years 1975 to 2099 (AD 1918 to 2043).
    pub fn to_bs(&self) -> Result<BsDate> {
        BsDate::from_ad(*self)
    }
}
impl Timestamp {
    /// The day it is in Nepal at this moment, in Bikram Sambat.
    pub fn to_bs(&self) -> Result<BsDate> {
        self.in_tz(NEPAL)?.date().to_bs()
    }
}
impl ZonedDateTime {
    /// The day it is in Nepal at this moment, in Bikram Sambat. For the day on
    /// this one's own clocks: `date().to_bs()?`.
    pub fn to_bs(&self) -> Result<BsDate> {
        self.timestamp().to_bs()
    }
}

#[cfg(test)]
mod tests;

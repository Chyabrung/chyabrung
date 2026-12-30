//! Which minutes a task runs in, as in a cron expression.

use chyabrung_core::time::ZonedDateTime;

/// Every weekday, one bit each, Sunday first.
pub(super) const ALL_DAYS: u8 = 0b111_1111;
const ALL_MINUTES: u64 = (1 << 60) - 1;
const ALL_HOURS: u32 = (1 << 24) - 1;
const ALL_DATES: u32 = u32::MAX - 1;
const ALL_MONTHS: u16 = 0b1_1111_1111_1110;

/// One bit for each number that is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cron {
    pub minutes: u64,
    pub hours: u32,
    /// Days of the month, from bit 1.
    pub days: u32,
    /// Also the last day of the month.
    pub last_day: bool,
    /// From bit 1.
    pub months: u16,
    pub weekdays: u8,
    /// In a cron expression with both, a day or a weekday is enough.
    either_day: bool,
}

impl Default for Cron {
    fn default() -> Self {
        Self { minutes: ALL_MINUTES, hours: ALL_HOURS, days: ALL_DATES, last_day: false, months: ALL_MONTHS, weekdays: ALL_DAYS, either_day: false }
    }
}

const MONTHS: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
const WEEKDAYS: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

/// One field: `*`, `5`, `1-5`, `*/10`, `8-18/2`, `MON,WED`.
fn field(text: &str, min: u32, max: u32, names: &[&str]) -> Result<u64, String> {
    let number = |t: &str| {
        let named = names.iter().position(|n| n.eq_ignore_ascii_case(t)).map(|i| i as u32 + min);
        let n = named.or_else(|| t.parse().ok()).ok_or_else(|| format!("`{t}` is not a number"))?;
        if (min..=max).contains(&n) {
            Ok(n)
        } else {
            Err(format!("{n} is not between {min} and {max}"))
        }
    };
    let mut bits = 0;
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, step.parse::<u32>().ok().filter(|n| *n > 0).ok_or_else(|| format!("`{step}` is not a step"))?),
            None => (part, 1),
        };
        let (from, to) = match range.split_once('-') {
            _ if range == "*" => (min, max),
            Some((from, to)) => (number(from)?, number(to)?),
            None if part.contains('/') => (number(range)?, max),
            None => (number(range)?, number(range)?),
        };
        if from > to {
            return Err(format!("`{range}` goes backwards"));
        }
        bits = (from..=to).step_by(step as usize).fold(bits, |bits, n| bits | 1 << n);
    }
    Ok(bits)
}

impl Cron {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let fields: Vec<&str> = text.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = fields[..] else {
            return Err(format!("it needs 5 fields (minute, hour, day, month, weekday) and has {}", fields.len()));
        };
        let days = field(weekday, 0, 7, &WEEKDAYS)?;
        Ok(Self {
            minutes: field(minute, 0, 59, &[])?,
            hours: field(hour, 0, 23, &[])? as u32,
            days: field(day, 1, 31, &[])? as u32,
            last_day: false,
            months: field(month, 1, 12, &MONTHS)? as u16,
            // Sunday is 0 and 7.
            weekdays: (days as u8 & ALL_DAYS) | (days >> 7) as u8,
            either_day: !day.starts_with('*') && !weekday.starts_with('*'),
        })
    }

    pub(super) fn matches_day(&self, t: &ZonedDateTime) -> bool {
        let last = self.last_day && t.last_of_month().is_ok_and(|last| last.day() == t.day());
        let date = self.days >> t.day() & 1 == 1 || last;
        let weekday = self.weekdays >> t.weekday().to_sunday_zero_offset() & 1 == 1;
        let day = if self.either_day { date || weekday } else { date && weekday };
        day && self.months >> t.month() & 1 == 1
    }

    pub(super) fn matches_hour(&self, t: &ZonedDateTime) -> bool {
        self.hours >> t.hour() & 1 == 1
    }

    pub(super) fn matches(&self, t: &ZonedDateTime) -> bool {
        self.matches_day(t) && self.matches_hour(t) && self.minutes >> t.minute() & 1 == 1
    }
}

/// The bits as a field: `*`, `*/5` or `1-5,10`.
fn show(bits: u64, min: u32, max: u32) -> String {
    let every = |n: u32| (min..=max).step_by(n as usize).fold(0u64, |b, i| b | 1 << i);
    if bits == every(1) {
        return "*".into();
    }
    if let Some(n) = (2..=(max - min) / 2).find(|n| bits == every(*n)) {
        return format!("*/{n}");
    }
    let mut parts = Vec::new();
    let mut n = min;
    while n <= max {
        let from = n;
        while n <= max && bits >> n & 1 == 1 {
            n += 1;
        }
        match n - from {
            0 => {}
            1 => parts.push(from.to_string()),
            2 => parts.push(format!("{from},{}", n - 1)),
            _ => parts.push(format!("{from}-{}", n - 1)),
        }
        n += 1;
    }
    parts.join(",")
}

impl std::fmt::Display for Cron {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let days = if self.last_day { "L".into() } else { show(self.days.into(), 1, 31) };
        write!(
            f,
            "{} {} {days} {} {}",
            show(self.minutes, 0, 59),
            show(self.hours.into(), 0, 23),
            show(self.months.into(), 1, 12),
            show(self.weekdays.into(), 0, 6)
        )
    }
}

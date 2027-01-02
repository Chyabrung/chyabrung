use super::*;
use crate::clock::travel_to;
use crate::duration::{DurationExt, DurationParts};

fn ts(s: &str) -> Timestamp {
    s.parse().unwrap()
}

/// Run with the clock at Monday 2026-10-05, 12:00 UTC.
async fn at_noon(f: impl FnOnce()) {
    crate::test_run::scope(async {
        travel_to(ts("2026-10-05T12:00:00Z"));
        f()
    })
    .await
}

#[test]
fn reads_database_formats() {
    let want = ts("2024-05-01T10:00:00Z");
    for s in [
        "2024-05-01T12:00:00+02:00",
        "2024-05-01 10:00:00",
        "2024-05-01 10:00:00.000",
        "2024-05-01 10:00:00+00",
        "2024-05-01 10:00:00.000+00",
        "2024-05-01 10:00:00+00:00",
        "2024-05-01T10:00",
        "2024-05-01 10:00",
    ] {
        assert_eq!(ts(s), want, "{s}");
    }
    assert_eq!(ts("2024-05-01").format("%H:%M"), "00:00");
    assert_eq!(
        "yesterday".parse::<Timestamp>().unwrap_err().to_string(),
        "`yesterday` is not a date and time (expected e.g. 2024-05-01T10:00:00Z)"
    );
    assert_eq!("2026-10-05 00:00:00".parse::<Date>().unwrap(), civil::date(2026, 10, 5));
    for s in ["2026-10-05T00:00", "2026-10-05T00:00:00.000Z", "2026-10-05 00:00:00+00", "2026-10-05 00:00:00+00:00"] {
        assert_eq!(s.parse::<Date>().unwrap(), civil::date(2026, 10, 5), "{s}");
    }
    for bad in ["2026-10-05T", "2026-10-05ZZZ", "2026-10-05TT00:00", "2026-10-05 00:00:00:::...", "2026-10-05x"] {
        assert!(bad.parse::<Date>().is_err(), "{bad}");
    }
    for bad in ["2026-10-05T10:00:00Z", "2026-02-30", "05/10/2026", "20261005", "", "नमस्ते दुनिया"] {
        assert!(bad.parse::<Date>().is_err(), "{bad}");
    }
}

#[test]
fn json_round_trips() {
    let t = ts("2024-05-01T10:00:00Z");
    assert_eq!(serde_json::to_value(t).unwrap(), "2024-05-01T10:00:00Z");
    assert_eq!(serde_json::from_value::<Timestamp>(serde_json::json!(t.as_second())).unwrap(), t);
    let z = t.in_tz("America/Chicago").unwrap();
    assert_eq!(serde_json::to_value(&z).unwrap(), "2024-05-01T05:00:00-05:00[America/Chicago]");
    assert_eq!(serde_json::from_value::<ZonedDateTime>(serde_json::to_value(&z).unwrap()).unwrap(), z);
    assert_eq!(ZonedDateTime::from(t).to_string(), "2024-05-01T10:00:00Z");
    for (text, zone) in [("2026-10-05T14:30:00+05:45[+05:45]", "+05:45"), ("2026-10-05T14:30:00-05:00[America/Chicago]", "America/Chicago")] {
        let fixed: ZonedDateTime = text.parse().unwrap();
        assert_eq!((fixed.to_string().as_str(), fixed.timezone().as_str()), (text, zone));
    }
    assert_eq!(now().timezone(), "UTC");
    let d = civil::date(2026, 10, 5);
    assert_eq!(serde_json::to_value(d).unwrap(), "2026-10-05");
    assert_eq!(serde_json::from_value::<Date>("2026-10-05".into()).unwrap(), d);
}

#[test]
fn calendar_math() {
    let jan31 = civil::date(2026, 1, 31);
    assert_eq!(jan31.plus(1.month()), civil::date(2026, 2, 28));
    assert_eq!(jan31.plus(1.year()), civil::date(2027, 1, 31));
    assert_eq!(jan31.minus(1.week()), civil::date(2026, 1, 24));
    assert_eq!(ts("2026-01-31T10:00:00Z").plus(1.month().days(1)), ts("2026-03-01T10:00:00Z"));
    assert_eq!(ts("2026-01-31T10:00:00Z").plus(2.hours().minutes(30)), ts("2026-01-31T12:30:00Z"));
    // The clocks in Chicago go forward on March 8: a day later is the same time on the clock.
    let before = civil::date(2026, 3, 7).at(9, 0, 0, 0).in_tz("America/Chicago").unwrap();
    let after = before.plus(1.day());
    assert_eq!(after.format("%F %R"), "2026-03-08 09:00");
    assert_eq!(before.diff_in_hours(&after), 23);
    assert_eq!(before.diff_in_days(&after), 1);
    assert_eq!(after.first_of_month().unwrap().format("%F %R"), "2026-03-01 09:00");
    assert_eq!(after.end_of_day().unwrap().format("%F %T"), "2026-03-08 23:59:59");
    assert_eq!(ts("2026-01-31T10:00:31Z").round(Unit::Minute).unwrap(), ts("2026-01-31T10:01:00Z"));
    assert!(ts("2026-01-31").checked_add(99_999.years()).is_err());
    assert!(ts("2026-01-31").checked_add(u64::MAX.weeks()).is_err());
    assert!(civil::date(2026, 1, 1).checked_sub(u64::MAX.years()).is_err());
}

#[test]
fn differences() {
    let (a, b) = (ts("2026-10-01T00:00:00Z"), ts("2026-10-04T05:06:07Z"));
    assert_eq!((a.diff_in_days(b), b.diff_in_days(a)), (3, -3));
    assert_eq!((a.diff_in_hours(b), a.diff_in_minutes(b), a.diff_in_seconds(b)), (77, 4626, 277_567));
    let left = a.until(b);
    assert_eq!((left.get_days(), left.get_hours(), left.get_minutes(), left.get_seconds()), (3, 5, 6, 7));
    assert_eq!(a.since(b).get_days(), -3);
    assert_eq!(b.minus(b.since(a)), a);
    assert_eq!(civil::date(2000, 6, 15).diff_in_years(civil::date(2026, 6, 14)), 25);
    assert_eq!(civil::date(2026, 1, 15).diff_in_months(civil::date(2026, 4, 14)), 2);
}

#[test]
fn months_count_the_way_they_are_added() {
    let jan31 = civil::date(2026, 1, 31);
    assert_eq!(jan31.diff_in_months(civil::date(2026, 2, 27)), 0);
    assert_eq!((jan31.diff_in_months(civil::date(2026, 2, 28)), jan31.diff_in_months(civil::date(2026, 3, 30))), (1, 1));
    assert_eq!(civil::date(2000, 2, 29).diff_in_years(civil::date(2026, 2, 28)), 26);
    assert_eq!(ts("2026-01-31T10:00:00Z").diff_in_months(ts("2026-02-28T09:59:59Z")), 0);
    assert_eq!(ts("2026-01-31T10:00:00Z").diff_in_months(ts("2026-02-28T10:00:00Z")), 1);
    let start = civil::date(2024, 1, 1);
    for from in (0..800).map(|n: i32| start.plus(n.days())) {
        for n in 1..=13 {
            let (later, earlier) = (from.plus(n.months()), from.minus(n.months()));
            let n = i64::from(n);
            assert_eq!((from.diff_in_months(later), from.diff_in_months(earlier)), (n, -n), "{from}");
            assert_eq!(from.diff_in_months(later.minus(1.day())), n - 1, "{from}");
            assert_eq!(from.diff_in_months(earlier.plus(1.day())), 1 - n, "{from}");
        }
    }
}

#[test]
fn the_last_day_of_the_calendar() {
    let never = civil::date(9999, 12, 31);
    assert_eq!((never.day(), never.weekday(), never.format("%d %B %Y, %A")), (31, Weekday::Friday, "31 December 9999, Friday".into()));
    assert!(never.is_future() && never.for_humans().ends_with("years"));
    assert_eq!(civil::date(-9999, 1, 1).day(), 1);
}

#[tokio::test]
async fn compared_with_now() {
    at_noon(|| {
        assert_eq!(today(), civil::date(2026, 10, 5));
        assert_eq!(now().weekday(), Weekday::Monday);
        let t = now().timestamp();
        assert!(t.is_today() && t.is_weekday() && !t.is_past() && !t.is_future());
        assert!(t.minus(1.second()).is_past() && t.plus(1.day()).is_tomorrow() && t.minus(1.day()).is_yesterday());
        assert!(!t.is_same_day(t.plus(12.hours())));
        // Already the 6th in Auckland.
        assert!(t.in_tz("Pacific/Auckland").unwrap().is_today());
        assert_eq!(t.in_tz("Pacific/Auckland").unwrap().date(), civil::date(2026, 10, 6));
        assert!(t.is_between(t, now().plus(1.hour())));
        assert!(t < now().plus(1.second()) && now() >= t && t == now());
        assert!(today().is_today() && !today().is_past() && today().minus(1.day()).is_past());
        assert!(today().is_between(civil::date(2026, 10, 1), civil::date(2026, 10, 5)));
    })
    .await;
}

#[tokio::test]
async fn in_words() {
    at_noon(|| {
        let n = now();
        for (t, long, short) in [
            (n.clone(), "just now", "now"),
            (n.minus(1.minute()), "1 minute ago", "1m ago"),
            (n.minus(61.seconds()), "1 minute ago", "1m ago"),
            (n.minus(3.minutes()), "3 minutes ago", "3m ago"),
            (n.plus(2.hours()), "in 2 hours", "in 2h"),
            (n.minus(6.days()), "6 days ago", "6d ago"),
            (n.plus(4.weeks()), "in 4 weeks", "in 4w"),
            (n.plus(1.month()), "in 1 month", "in 1mo"),
            (n.minus(11.months()), "11 months ago", "11mo ago"),
            (n.minus(2.years()), "2 years ago", "2y ago"),
        ] {
            assert_eq!((t.for_humans(), t.compact_for_humans()), (long.into(), short.into()));
        }
        assert_eq!(today().for_humans(), "today");
        assert_eq!(today().plus(1.day()).for_humans(), "tomorrow");
        assert_eq!(today().minus(3.days()).for_humans(), "3 days ago");
        assert_eq!(today().minus(3.days()).compact_for_humans(), "3d ago");
    })
    .await;
    // The clock moves on between the two calls.
    let soon = now().plus(2.hours());
    std::thread::sleep(3.milliseconds());
    assert_eq!(soon.for_humans(), "in 2 hours");
}

#[test]
fn formats_and_errors() {
    let t = ts("2026-10-05T19:30:00Z");
    assert_eq!(t.format("%B %-d, %Y"), "October 5, 2026");
    assert_eq!(civil::date(2026, 10, 5).format("%d/%m/%Y %H:%M"), "05/10/2026 00:00");
    assert_eq!(Date::strptime("%d/%m/%Y", "05/10/2026").unwrap(), civil::date(2026, 10, 5));
    assert_eq!(Timestamp::strptime("%d/%m/%Y %H:%M", "05/10/2026 19:30").unwrap(), t);
    assert_eq!(
        Date::strptime("%d/%m/%Y", "2026-10-05").unwrap_err().to_string(),
        "`2026-10-05` is not a date written like `%d/%m/%Y`"
    );
    assert_eq!(t.try_format("%").unwrap_err().to_string(), "`%` is not a date format (expected e.g. `%d %b %Y`)");
    assert_eq!(t.in_tz("Mars").unwrap_err().to_string(), "`Mars` is not a timezone (expected a name like Asia/Kathmandu or UTC)");
    assert_eq!(Date::new(2026, 2, 30).unwrap_err().to_string(), "there is no day 2026-02-30");
}

#[test]
fn in_nepali_and_in_full_words() {
    let day = civil::date(2026, 10, 5);
    assert_eq!(day.format_nepali("%Y %B %-d, %A (%a) 1%%"), "२०२६ अक्टोबर ५, सोमबार (सोम) 1%");
    assert_eq!(ts("2026-10-05T14:05:00Z").format_nepali("%Y-%m-%d %H:%M, %-I:%M %p"), "२०२६-१०-०५ १४:०५, २:०५ अपराह्न");
    assert!(day.try_format_nepali("%").is_err());
    let time = ts("2026-10-05T14:05:00Z");
    assert_eq!(time.format("%c | %x | %r | %%c"), "Mon, 05 Oct 2026 14:05:00 | 05 Oct 2026 | 2:05:00 PM | %c");
    assert_eq!(time.format_nepali("%c | %x | %r"), "सोम, ०५ अक्टोबर २०२६ १४:०५:०० | ०५ अक्टोबर २०२६ | २:०५:०० अपराह्न");
    assert_eq!(day.in_words(), "fifth October two thousand twenty-six");
    assert_eq!(day.in_nepali_words(), "सन् दुई हजार छब्बीस अक्टोबर पाँच");
}

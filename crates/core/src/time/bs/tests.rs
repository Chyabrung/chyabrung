use super::*;
use crate::clock::travel_to;
use crate::duration::DurationExt;
use crate::time::civil;

fn bs(s: &str) -> BsDate {
    s.parse().unwrap()
}

#[test]
fn converts_known_days() {
    for (nepali, (y, m, d)) in [
        ("1975-01-01", (1918, 4, 13)),
        ("2000-01-01", (1943, 4, 14)),
        ("2007-11-07", (1951, 2, 18)),
        ("2063-01-11", (2006, 4, 24)),
        ("2072-01-12", (2015, 4, 25)),
        ("2072-06-03", (2015, 9, 20)),
        ("2081-01-01", (2024, 4, 13)),
        ("2083-01-01", (2026, 4, 14)),
    ] {
        let ad = civil::date(y, m, d);
        assert_eq!((bs(nepali).to_ad(), ad.to_bs().unwrap()), (ad, bs(nepali)));
    }
}

#[test]
fn every_day_converts_back() {
    let mut day = Date(first_day());
    let mut before: Option<BsDate> = None;
    while let Ok(b) = day.to_bs() {
        assert_eq!(b.to_ad(), day);
        assert_eq!(BsDate::new(b.year, b.month, b.day).unwrap(), b);
        assert!(before.is_none_or(|p| p < b));
        before = Some(b);
        day = day.plus(1.day());
    }
    assert_eq!(before.unwrap().last_of_month(), before.unwrap());
    assert_eq!(before.unwrap().to_string(), "2099-12-30");
    assert!(civil::date(1918, 4, 12).to_bs().is_err());
    assert!(MONTHS.iter().flatten().all(|d| (29..=32).contains(d)));
}

#[test]
fn reads_and_writes() {
    let day = bs("2083-06-09");
    for text in ["2083/6/9", "२०८३-०६-०९", " 2083-6-9 "] {
        assert_eq!(bs(text), day);
    }
    for text in ["", "2083-06", "2083-13-01", "2083-06-32", "2083-06-00", "2083-06-09x", "2200-01-01", "83-06-09", "soon", "१"] {
        assert_eq!(text.parse::<BsDate>().unwrap_err().to_string(), format!("`{text}` is not a BS date (expected e.g. 2083-06-19)"));
    }
    assert_eq!(day.format("%A, %-d %B %Y | %d/%m | %-m | %a | 100%%"), "Friday, 9 Ashwin 2083 | 09/06 | 6 | Fri | 100%");
    assert_eq!(day.format_nepali("%Y %B %-d, %A (%a) 1"), "२०८३ असोज ९, शुक्रबार (शुक्र) 1");
    assert!(day.try_format("%H:%M").is_err() && day.try_format("%").is_err());
    assert_eq!(BsDate::strptime("%d/%m/%Y", "09/06/2083").unwrap(), day);
    assert_eq!(BsDate::strptime("%-d %B %Y", "9 ashwin 2083").unwrap(), day);
    assert_eq!(BsDate::strptime("%Y %B %-d, %A", "२०८३ असोज ९, शुक्रबार").unwrap(), day);
    assert!(BsDate::strptime("%d/%m", "09/06").is_err());
    for text in ["2083-06-09 Fri", "2083-06-09 शुक्र"] {
        assert_eq!(BsDate::strptime("%Y-%m-%d %a", text).unwrap(), day);
    }
    assert_eq!(
        BsDate::strptime("%Y-%m-%d %A", "2083-06-19 Friday").unwrap_err().to_string(),
        "`2083-06-19 Friday` has the wrong weekday: 2083-06-19 is a Monday"
    );
    assert_eq!(serde_json::to_string(&day).unwrap(), "\"2083-06-09\"");
    assert_eq!(serde_json::from_str::<BsDate>("\"2083-06-09\"").unwrap(), day);
}

#[test]
fn calendar_math() {
    assert_eq!(bs("2083-02-31").days_in_month(), 31);
    assert_eq!(bs("2083-03-32").plus(1.month()), bs("2083-04-31"));
    assert_eq!(bs("2083-12-30").plus(1.day()), bs("2084-01-01"));
    assert_eq!(bs("2083-01-15").minus(1.month()), bs("2082-12-15"));
    assert_eq!(bs("2083-01-15").plus(1.year()), bs("2084-01-15"));
    assert_eq!(bs("2083-06-19").last_of_month(), bs("2083-06-31"));
    assert_eq!(bs("2083-06-19").first_of_month(), bs("2083-06-01"));
    assert!(bs("2099-12-01").checked_add(1.month()).is_err());
    assert!(bs("1975-01-01").checked_sub(1.day()).is_err());
    assert!(bs("2083-01-01").checked_add(u64::MAX.months()).is_err());
    assert!(bs("2083-01-01").checked_add(u64::MAX.days()).is_err());

    assert_eq!(bs("2050-06-20").diff_in_years(bs("2083-06-19")), 32);
    assert_eq!(bs("2050-06-19").diff_in_years(bs("2083-06-19")), 33);
    assert_eq!(bs("2083-06-19").diff_in_years(bs("2050-06-20")), -32);
    assert_eq!(bs("2083-01-15").diff_in_months(bs("2083-03-14")), 1);
    assert_eq!(bs("2083-03-14").diff_in_months(bs("2083-01-15")), -1);
    assert_eq!(bs("2083-03-32").diff_in_months(bs("2083-04-31")), 1);
    assert_eq!(bs("2083-01-01").diff_in_days(bs("2084-01-01")), 365);
    assert!(bs("2083-01-05").is_between(bs("2083-01-05"), bs("2083-01-06")));
}

#[tokio::test]
async fn today_is_the_day_in_nepal() {
    crate::test_run::scope(async {
        // 00:15 on October 6 in Nepal.
        travel_to("2026-10-05T18:30:00Z".parse::<Timestamp>().unwrap());
        assert_eq!(BsDate::today(), bs("2083-06-20"));
        assert_eq!(super::super::now().to_bs().unwrap(), bs("2083-06-20"));
        assert_eq!(super::super::now().date().to_bs().unwrap(), bs("2083-06-19"));
        assert!(bs("2083-06-20").is_today() && bs("2083-06-21").is_tomorrow() && bs("2083-06-19").is_yesterday());
        assert!(bs("2083-06-19").is_past() && bs("2083-06-21").is_future());
        assert_eq!(bs("2083-06-20").for_humans(), "today");
        assert_eq!(bs("2083-06-17").for_humans(), "3 days ago");
        assert_eq!(bs("2083-06-23").compact_for_humans(), "in 3d");
    })
    .await
}

#[test]
fn words_and_fiscal_years() {
    let day = bs("2083-06-19");
    assert_eq!(day.in_words(), "nineteenth Ashwin two thousand eighty-three");
    assert_eq!(day.in_nepali_words(), "दुई हजार त्रियासी साल असोज उन्नाइस गते");
    assert_eq!((day.fiscal_year(), bs("2083-03-32").fiscal_year(), bs("2099-04-01").fiscal_year()), ("2083/84".into(), "2082/83".into(), "2099/00".into()));
    assert_eq!((day.first_of_fiscal_year().unwrap(), day.last_of_fiscal_year().unwrap().month()), (bs("2083-04-01"), 3));
    assert!(bs("1975-01-01").first_of_fiscal_year().is_err() && bs("2099-04-01").last_of_fiscal_year().is_err());
}

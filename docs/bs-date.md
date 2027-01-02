# Nepali dates (BS)

Bikram Sambat (BS) is the calendar of Nepal. It is built in, next to
[`Date` and `Timestamp`](time.md):

```rust
use chyabrung::prelude::*;

let today = BsDate::today();            // 2083-06-19

today.format("%-d %B %Y");              // "19 Ashwin 2083"
today.format_nepali("%Y %B %-d, %A");   // "२०८३ असोज १९, सोमबार"
today.to_ad();                          // the Date 2026-10-05
```

`BsDate` is a day without a time. "Today" is the day in Nepal, not in UTC.

## Between AD and BS

```rust
civil::date(2026, 10, 5).to_bs()?;      // 2083-06-19
BsDate::new(2083, 6, 19)?.to_ad();      // 2026-10-05

order.paid_at.to_bs()?;                 // a Timestamp: the day it was in Nepal
```

`to_bs` returns an error for a day outside the
[years it knows](#years).

## Making dates

```rust
let day = BsDate::new(2083, 6, 19)?;
let day: BsDate = "2083-06-19".parse()?;
let day: BsDate = "२०८३/६/१९".parse()?;
let day = BsDate::strptime("%d/%m/%Y", "19/06/2083")?;
```

A day that doesn't exist, like `2083-06-32`, is an error. So is a wrong weekday in a
text read with `%A` or `%a`.

## Formatting

`format` writes English and `format_nepali` writes Nepali:

| Write | `format` | `format_nepali` |
|---|---|---|
| `%Y`, `%m`, `%d` | `2083`, `06`, `09` | `२०८३`, `०६`, `०९` |
| `%-m`, `%-d` | `6`, `9` | `६`, `९` |
| `%B` | `Ashwin` | `असोज` |
| `%A` | `Friday` | `शुक्रबार` |
| `%a` | `Fri` | `शुक्र` |

Both panic for anything else after a `%`. For a format that comes from outside,
`try_format` and `try_format_nepali` return an error instead.

In words:

```rust
day.in_words();                         // "nineteenth Ashwin two thousand eighty-three"
day.in_nepali_words();                  // "दुई हजार त्रियासी साल असोज उन्नाइस गते"
```

The months are Baisakh, Jestha, Ashadh, Shrawan, Bhadra, Ashwin, Kartik, Mangsir,
Poush, Magh, Falgun and Chaitra.

## In views

`bs_date` shows a normal date (`Date` or `Timestamp`) in BS:

```html
{{ post.created_at|bs_date }}                                 19 Ashwin 2083
{{ post.created_at|bs_date("%Y-%m-%d") }}                     2083-06-19
{{ post.created_at|bs_date("%Y %B %-d", nepali=true) }}       २०८३ असोज १९
```

Both filters write the day in words with `words=true`, also together with `nepali=true`.

`bs_format` formats a `BsDate`, which already is in BS:

```html
{{ bill.due_on }}                                             2083-06-19
{{ bill.due_on|bs_format("%-d %B %Y") }}                      19 Ashwin 2083
{{ bill.due_on|bs_format("%B %-d, %A", nepali=true) }}        असोज १९, सोमबार
```

## Adding and comparing

Months and years are those of BS:

```rust
day.plus(1.month());                    // 2083-07-19
day.minus(3.days());                    // 2083-06-16
day.first_of_month();                   // 2083-06-01
day.last_of_month();                    // 2083-06-31
day.days_in_month();                    // 31

day < BsDate::today();
day.is_today();     day.is_past();     day.is_future();
day.is_between(start, end);             // both ends included

birthday.diff_in_years(BsDate::today()); // an age
day.diff_in_days(due_on);
day.for_humans();                       // "today", "3 days ago", "in 2 weeks"
```

There are also `year`, `month`, `day`, `weekday`, `is_tomorrow`, `is_yesterday`,
`diff_in_months` and `compact_for_humans`. `plus` and `minus` panic outside the
[years it knows](#years); `checked_add` and `checked_sub` return an error instead.

## Fiscal year

The fiscal year of Nepal runs from 1 Shrawan to the end of Ashadh:

```rust
day.fiscal_year();                      // "2083/84"
day.first_of_fiscal_year()?;            // 2083-04-01
day.last_of_fiscal_year()?;             // the last day of Ashadh 2084
```

## In models and requests

For most apps, store a normal `Date` and show it in BS. Databases can then calculate
with it, and it stays right if the [calendar of a later year](#years) changes.

When the BS day itself is what matters, such as a date printed on a document, use a
`BsDate` with a `string` column:

```rust
#[model]
pub struct Bill {
    pub id: i64,
    pub due_on: BsDate,
}

table.string("due_on");                 // in the migration

let late = Bill::query().where_op("due_on", "<", BsDate::today()).get().await?;
```

Don't use a `date` column for it: that holds AD dates and refuses days such as
`2083-02-31`. For the same reason, compare a `Date` column with `day.to_ad()`.

`chy make:resource Bill --fields "due_on:bs_date"` writes all of it for you.

A request takes a `BsDate` too, for example from a Nepali date picker. In JSON it is
`"2083-06-19"`, and the [date rules](validation.md#dates) work:

```rust
#[derive(Deserialize, Validate)]
struct StoreLeave {
    #[validate(required, today_or_after)]
    starts_on: BsDate,
    #[validate(required, after_or_equal(starts_on))]
    ends_on: BsDate,
}
```

To store such a day as a normal `Date`, use `input.starts_on.to_ad()`.

> The text `2026-10-05` is a real day in both calendars. Chyabrung reads it as BS for a
> `BsDate` and as AD for a `Date`, so make clear in your form or API which one you want.

## Years

`BsDate` knows the BS years 1975 to 2099, which is April 1918 to April 2043.

No formula gives the length of a BS month: Nepal publishes the calendar for each year.
The years after 2083 are the expected calendar, and a day in them can turn out to be
one off. Store dates that far ahead as a `Date`.

Published calendars don't agree on Kartik and Mangsir 1989 and on Jestha and Ashadh
1993 (AD 1932 and 1936), so a day there can be one off too.

## Testing

`BsDate::today()` follows the [test clock](time.md#testing):

```rust
travel_to(civil::date(2026, 10, 5).in_tz("Asia/Kathmandu")?);
assert_eq!(BsDate::today().to_string(), "2083-06-19");
```

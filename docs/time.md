# Dates and times

```rust
use chyabrung::prelude::*;

let trial_ends = now().plus(2.weeks());

trial_ends.is_future();                 // true
trial_ends.for_humans();                // "in 2 weeks"
trial_ends.format("%B %-d, %Y");        // "October 19, 2026"
```

`now()` is the current time and `today()` is today's date, both in UTC.
Always use them instead of `SystemTime::now()`, so tests can
[move the clock](#testing).

There are three types, all in the prelude:

| Type | For | Example |
|---|---|---|
| `Timestamp` | a moment, the same everywhere | `created_at`, `expires_at` |
| `Date` | a day without a time | a birthday, a due date |
| `ZonedDateTime` | a moment on the clocks of one timezone | what `now()` returns |

Use `Timestamp` and `Date` for the fields of models and requests. The methods
below work on all three, except those about hours, minutes and seconds: a
`Date` has no time.

For the Nepali calendar there is [`BsDate`](bs-date.md): `today().to_bs()?`.

## Formatting

```rust
let t = now();

t.format("%d %b %Y");                   // "05 Oct 2026"
t.format("%A at %H:%M");                // "Monday at 14:30"
```

| Write | Gives |
|---|---|
| `%Y`, `%m`, `%d` | year, month, day: `2026`, `10`, `05` |
| `%-m`, `%-d` | without the zero: `10`, `5` |
| `%b`, `%B` | month name: `Oct`, `October` |
| `%a`, `%A` | weekday: `Mon`, `Monday` |
| `%H:%M:%S` | time: `14:30:00` |
| `%I:%M %p` | time: `02:30 PM` |
| `%Z` | timezone: `UTC`, `CDT` |
| `%x`, `%c` | the day, or day and time: `05 Oct 2026`, `Mon, 05 Oct 2026 14:30:00` |

`format` panics if a directive doesn't exist. For a format that comes from
outside, `try_format` returns an error instead.

For Nepali text, or the day in words:

```rust
t.format_nepali("%Y %B %-d, %A");       // "२०२६ अक्टोबर ५, सोमबार"
t.in_words();                           // "fifth October two thousand twenty-six"
t.in_nepali_words();                    // "सन् दुई हजार छब्बीस अक्टोबर पाँच"
```

In [views](views.md):

```html
{{ post.created_at|date }}                                   05 Oct 2026
{{ post.created_at|date("%b %-d, %H:%M") }}                  Oct 5, 14:30
{{ post.created_at|date("%H:%M", tz="Asia/Kathmandu") }}     20:15
{{ post.created_at|for_humans }}                             3 minutes ago
```

## Compared with now

```rust
t.for_humans();                         // "just now", "3 minutes ago", "in 4 weeks"
t.compact_for_humans();                 // "now", "3m ago", "in 4w"
due_on.for_humans();                    // a Date: "today", "tomorrow", "3 days ago"
```

## Timezones

Everything is stored and compared in UTC. Convert when you show a time to someone:

```rust
let local = post_time.in_tz("Asia/Kathmandu")?;
local.format("%H:%M");
```

`in_tz` returns an error for a name that doesn't exist. Check names that
users pick with the `timezone` [validation rule](validation.md#dates).

For someone's own day, convert first: `now().in_tz(&user.timezone)?.date()`.

## Adding and subtracting

```rust
now().plus(1.week());
now().minus(3.days());
now().plus(2.hours().minutes(30));
now().plus(1.month());                  // January 31 → February 28
today().plus(1.year());
```

Every unit from `seconds` to `years` works, in singular and plural. A length
can't be negative: `(-3).days()` panics, so write `minus(3.days())`. Check a
number that comes from outside first.

In a timezone, days, weeks, months and years keep the time on the clock, also
when daylight saving time starts or ends in between. A whole number of days
counts as days, so `24.hours()` is the same as `1.day()`.

`plus` and `minus` panic if the result is outside the years -9999 to 9999.
For a length of time that a user typed, use `checked_add` and `checked_sub`,
which return an error.

```rust
now().start_of_day()?;
now().end_of_day()?;
now().first_of_month()?;                // same time, first day
now().last_of_month()?;
now().round(Unit::Minute)?;             // use chyabrung::time::Unit;
```

On a `Date`, `first_of_month()` and `last_of_month()` need no `?`, and the other
three don't exist.

## Comparing

```rust
post.published_at < now()               // <, >, == work between Timestamp and ZonedDateTime

t.is_past();      t.is_future();
t.is_today();     t.is_tomorrow();     t.is_yesterday();
t.is_weekend();   t.is_weekday();

t.is_same_day(&other);                  // not on a Date: compare with ==
t.is_between(&start, &end);             // both ends included
```

## Differences

```rust
now().diff_in_days(&trial_ends_at);     // 14, or -14 if it has passed
birthday.diff_in_years(today());        // an age
```

There are `diff_in_years`, `_months`, `_days`, `_hours`, `_minutes` and
`_seconds`. They count whole units. A `Date` has the first three.

Months and years count the way `plus` adds them: January 31 to February 28 is one
month, and someone born on February 29 turns a year older on February 28 in other
years.

For a countdown between two moments:

```rust
let left = now().until(&sale_ends_at);
format!("{} days, {} hours, {} minutes", left.get_days(), left.get_hours(), left.get_minutes());
```

## Making dates

```rust
let birthday = civil::date(2000, 6, 15);
let meeting = civil::date(2026, 10, 5).at(14, 30, 0, 0).in_tz("America/Chicago")?;

let day: Date = "2026-10-05".parse()?;
let time: Timestamp = "2026-10-05T19:30:00Z".parse()?;
let typed = Date::strptime("%d/%m/%Y", "05/10/2026")?;
```

A weekday in the text (`%A` or `%a`) must be the right one for the day.

`civil::date` panics if there is no such day. For numbers from outside use
`Date::new(year, month, day)?`.

## In models, requests and JSON

```rust
#[model]
pub struct Invoice {
    pub id: i64,
    pub due_on: Date,
    pub paid_at: Option<Timestamp>,
    pub created_at: Option<Timestamp>,
    pub updated_at: Option<Timestamp>,
}

let late = Invoice::query().where_op("due_on", "<", today()).get().await?;
let recent = Invoice::query().where_op("created_at", ">", now().minus(7.days())).get().await?;
```

A `Date` fits a `table.date(...)` column and a `Timestamp` fits
`table.timestamp(...)`. In JSON they are `"2026-10-05"` and
`"2026-10-05T14:30:00Z"`. A `Timestamp` is stored and sent to the second.

For something that never ends, use an `Option` that is `None`. The last day of a
`Date` is 9999-12-31, but a `Timestamp` ends a day earlier.

`chy make:resource Invoice --fields "due_on:date,paid_at:timestamp?"` writes
all of it for you. To check dates in a request, see
[date rules](validation.md#dates).

## How long to keep or wait

The [cache](cache.md), [jobs](jobs.md) and [temporary file links](storage.md)
take a length of time or the moment it ends:

```rust
Cache::put("report", &report, 10.minutes()).await?;
Cache::put("report", &report, now().end_of_day()?).await?;

queue.dispatch_later(SendReminder { id: 7 }, 1.month()).await?;
```

## Testing

In a `#[chyabrung::test]` you control the clock:

```rust
use chyabrung_testing::travel;

#[chyabrung::test]
async fn trials_end() {
    let trial_ends = now().plus(30.days());
    travel(31.days());
    assert!(trial_ends.is_past());
}
```

| Call | Does |
|---|---|
| `travel(31.days())` | moves the clock forward |
| `travel_to(time)` | moves it to a `Timestamp` or `ZonedDateTime` |
| `freeze_time()` | stops it |
| `freeze_second()` | stops it at a whole second, so a stored time equals `now()` |
| `travel_back()` | returns to the present |

After `travel`, `travel_to` and the freezes, time stands still until
`travel_back()`. Models, the cache, rate limits, sessions, JWTs, jobs and
temporary links all follow this clock. Each test has its own.

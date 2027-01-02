# Numbers and money

The prelude adds methods to every number:

```rust
use chyabrung::prelude::*;

1250000.comma();                        // "1,250,000"
1250000.lakh_comma();                   // "12,50,000"
1250000.in_words();                     // "one million two hundred fifty thousand"
125000.money("NPR");                    // "Rs. 1,25,000.00"
```

Without the prelude: `use chyabrung::number::Num;`.

## In digits

| Write | Gives |
|---|---|
| `1250000.comma()` | `1,250,000` |
| `1250000.lakh_comma()` | `12,50,000` |
| `2083.nepali_digits()` | `२०८३` |

For a text, use the functions:

```rust
use chyabrung::number;

number::nepali_digits("98-4100");       // "९८-४१००"
number::plain_digits("९८-४१००");        // "98-4100"
```

`plain_digits` helps when people may type Nepali digits in a form.

## In words

| Write | Gives |
|---|---|
| `1250000.in_words()` | `one million two hundred fifty thousand` |
| `1250000.in_lakh_words()` | `twelve lakh fifty thousand` |
| `1250000.in_nepali_words()` | `बाह्र लाख पचास हजार` |
| `12.5.in_words()` | `twelve point five` |

## Money

```rust
125000.money("NPR");                    // "Rs. 1,25,000.00"
1250.5.money("USD");                    // "$1,250.50"
125000.nepali_money();                  // "रु. १,२५,०००.००"
```

`money` takes any currency code. `NPR`, `INR`, `USD`, `EUR`, `GBP` and `JPY` have their
sign, others their code: `AED 1,250.00`. Each currency has its own decimals:
`KRW 5,000`, `KWD 1.250`. Amounts round half up: `2.675` is `$2.68`.

For bills and cheques in rupees:

```rust
1250.5.rupees_in_words();               // "one thousand two hundred fifty rupees and fifty paisa only"
1250.5.rupees_in_nepali_words();        // "एक हजार दुई सय पचास रुपैयाँ पचास पैसा मात्र"
```

To add up money exactly, keep it in paisa or cents as an `i64`, and divide only to show
it: `(paisa as f64 / 100.0).money("NPR")`.

## Dates

Dates have the same two ways, in AD and in BS:

| | `Date`, `Timestamp` (AD) | [`BsDate`](bs-date.md) (BS) |
|---|---|---|
| `format("%Y-%m-%d")` | `2026-10-05` | `2083-06-19` |
| `format_nepali("%Y-%m-%d")` | `२०२६-१०-०५` | `२०८३-०६-१९` |
| `format_nepali("%Y %B %-d")` | `२०२६ अक्टोबर ५` | `२०८३ असोज १९` |
| `in_words()` | `fifth October two thousand twenty-six` | `nineteenth Ashwin two thousand eighty-three` |
| `in_nepali_words()` | `सन् दुई हजार छब्बीस अक्टोबर पाँच` | `दुई हजार त्रियासी साल असोज उन्नाइस गते` |

## In views

The methods are filters with the same names:

```html
{{ order.total|money("NPR") }}                        Rs. 1,25,000.00
{{ order.total|rupees_in_words }}                     one lakh twenty-five thousand rupees only
{{ visitors|comma }}                                  1,250,000
{{ visitors|lakh_comma|nepali_digits }}               १२,५०,०००
```

A `DECIMAL` column given to a view as text keeps all its digits, however large it is.

For dates, add `nepali=true`, `words=true` or both:

```html
{{ post.created_at|date("%Y-%m-%d", nepali=true) }}   २०२६-१०-०५
{{ post.created_at|date(words=true) }}                fifth October two thousand twenty-six
{{ post.created_at|bs_date(words=true) }}             nineteenth Ashwin two thousand eighty-three
{{ post.created_at|bs_date(words=true, nepali=true) }}
```

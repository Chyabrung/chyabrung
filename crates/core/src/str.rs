//! Working with text: the [`Str`] trait adds methods to every string.
//!
//! ```
//! use chyabrung_core::str::{self, Str};
//!
//! assert_eq!("Hello World!".slug(), "hello-world");
//! assert_eq!("BlogPost".snake().plural(), "blog_posts");
//! assert_eq!("The quick brown fox".limit(9), "The quick...");
//! assert_eq!("app/Http/Kernel".after_last("/"), "Kernel");
//!
//! let token = str::random(40);
//! let id = str::uuid7();
//! ```
//!
//! The prelude has [`Str`]. Lengths and positions count characters as people
//! see them, not bytes: `कि` is one, and so is `é` or a family emoji.

mod inflect;
mod ulid;

pub use ulid::{Ulid, UlidError};
pub use uuid::Uuid;

use crate::openapi::{Components, ToSchema};
use rand::rngs::OsRng;
use rand::seq::SliceRandom;
use rand::Rng;
use regex::Regex;
use std::ops::{Bound, RangeBounds};
use std::sync::OnceLock;
use unicode_segmentation::UnicodeSegmentation;

/// A random text of letters and digits, safe to use as a secret token:
/// `str::random(40)`.
pub fn random(length: usize) -> String {
    OsRng.sample_iter(&rand::distributions::Alphanumeric).take(length).map(char::from).collect()
}

/// A random password of letters, digits and symbols: `str::password(16)`.
/// From 3 characters on it has at least one of each.
pub fn password(length: usize) -> String {
    const KINDS: [&[u8]; 3] =
        [b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ", b"0123456789", b"~!#$%^&*()-_.,<>?/{}[]|:;"];
    let all = KINDS.concat();
    let mut out: Vec<u8> = (0..length)
        .map(|i| {
            let from = if length >= KINDS.len() { KINDS.get(i).copied().unwrap_or(&all) } else { &all };
            from[OsRng.gen_range(0..from.len())]
        })
        .collect();
    out.shuffle(&mut OsRng);
    out.into_iter().map(char::from).collect()
}

/// A random unique id (UUID version 4).
pub fn uuid() -> Uuid {
    Uuid::new_v4()
}

/// A unique id that sorts by the time it was made (UUID version 7), which
/// databases store faster than random ones.
pub fn uuid7() -> Uuid {
    let ms = u64::try_from(crate::clock::now_ms()).unwrap_or(0);
    Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, ms / 1_000, (ms % 1_000) as u32 * 1_000_000))
}

/// A unique id that sorts by the time it was made, in 26 letters and digits:
/// `01K7XRWX0E4CMFRGZ8F5T0XFJN`.
pub fn ulid() -> Ulid {
    Ulid::new()
}

impl ToSchema for Uuid {
    fn schema(_: &mut Components) -> serde_json::Value {
        serde_json::json!({ "type": "string", "format": "uuid" })
    }
}

/// Methods for every string: `"Hello World!".slug()`.
///
/// Methods that cut (`after`, `take`) return a part of the text. The others
/// return a new `String`.
pub trait Str {
    /// `BlogPost` or `blog post` → `blog_post`.
    fn snake(&self) -> String;
    /// `BlogPost` → `blog-post`.
    fn kebab(&self) -> String;
    /// `blog_post` → `BlogPost`.
    fn studly(&self) -> String;
    /// `blog_post` → `blogPost`.
    fn camel(&self) -> String;
    /// `a nice title` → `A Nice Title`.
    fn title(&self) -> String;
    /// A name from code as a title: `EmailNotificationSent` → `Email Notification Sent`.
    fn headline(&self) -> String;
    /// The first letter in upper case: `ann lee` → `Ann lee`.
    fn upper_first(&self) -> String;
    /// The first letter in lower case: `Ann` → `ann`.
    fn lower_first(&self) -> String;
    /// Split before every upper case letter: `blogPost` → `["blog", "Post"]`.
    fn split_upper(&self) -> Vec<&str>;
    /// For URLs: `Hello World!` → `hello-world`. Letters of every language
    /// are kept (`Café` → `café`); for plain ones use `.ascii().slug()`.
    fn slug(&self) -> String;
    /// A [`slug`](Str::slug) with another separator: `slug_with("_")`.
    fn slug_with(&self, separator: &str) -> String;
    /// The nearest plain letters: `Ünïcödé` → `Unicode`.
    fn ascii(&self) -> String;

    /// English plural: `category` → `categories`, `child` → `children`,
    /// `BlogPost` → `BlogPosts`.
    fn plural(&self) -> String;
    /// English singular: `blog_posts` → `blog_post`, `people` → `person`.
    fn singular(&self) -> String;

    /// What follows the first `search`; everything if it isn't there.
    fn after(&self, search: &str) -> &str;
    /// What follows the last `search`; everything if it isn't there.
    fn after_last(&self, search: &str) -> &str;
    /// What comes before the first `search`; everything if it isn't there.
    fn before(&self, search: &str) -> &str;
    /// What comes before the last `search`; everything if it isn't there.
    fn before_last(&self, search: &str) -> &str;
    /// From the first `start` to the last `end`: `[a] and [b]` → `a] and [b`.
    fn between(&self, start: &str, end: &str) -> &str;
    /// The shortest first match: `[a] and [b]` → `a`.
    fn between_first(&self, start: &str, end: &str) -> &str;
    /// Without `prefix`, if it starts with it.
    fn chop_start(&self, prefix: &str) -> &str;
    /// Without `suffix`, if it ends with it.
    fn chop_end(&self, suffix: &str) -> &str;
    /// The first `n` characters.
    fn take(&self, n: usize) -> &str;

    /// With `prefix` in front, added only if missing: `"docs".start("/")` → `/docs`.
    fn start(&self, prefix: &str) -> String;
    /// With `suffix` at the end, added only if missing.
    fn finish(&self, suffix: &str) -> String;
    /// Replace the last `search`.
    fn replace_last(&self, search: &str, replacement: &str) -> String;
    /// Replace `search` if the text starts with it.
    fn replace_start(&self, search: &str, replacement: &str) -> String;
    /// Replace `search` if the text ends with it.
    fn replace_end(&self, search: &str, replacement: &str) -> String;
    /// Replace several texts at once: `swap(&[("Tacos", "Burritos"), ("great", "fantastic")])`.
    /// What was put in is not replaced again.
    fn swap(&self, pairs: &[(&str, &str)]) -> String;

    /// At most `n` characters, then `...` if something was cut.
    fn limit(&self, n: usize) -> String;
    /// [`limit`](Str::limit) with your own ending.
    fn limit_with(&self, n: usize, end: &str) -> String;
    /// At most `n` words, then `...` if something was cut.
    fn words(&self, n: usize) -> String;
    /// [`words`](Str::words) with your own ending.
    fn words_with(&self, n: usize, end: &str) -> String;
    /// The first place `phrase` is found (in any case), with up to `radius`
    /// characters on each side: `"This is my name".excerpt("my", 3)` →
    /// `Some("...is my na...")`.
    fn excerpt(&self, phrase: &str, radius: usize) -> Option<String>;
    /// Break lines at spaces so they fit `width` characters. Longer words stay whole.
    fn word_wrap(&self, width: usize) -> String;
    /// How many words there are.
    fn word_count(&self) -> usize;

    /// Fill up to `width` characters at the start: `"42".pad_start(5, '0')` → `00042`.
    fn pad_start(&self, width: usize, with: char) -> String;
    /// Fill up to `width` characters at the end.
    fn pad_end(&self, width: usize, with: char) -> String;
    /// Fill up to `width` characters on both sides.
    fn pad_both(&self, width: usize, with: char) -> String;
    /// Hide the characters in a range: `"ann@example.com".mask('*', 3..)` →
    /// `ann************`, `card.mask('*', ..12)`.
    fn mask(&self, with: char, range: impl RangeBounds<usize>) -> String;
    /// No space around the text and single spaces inside it.
    fn squish(&self) -> String;
    /// Repeats of a character as one: `"a//b".deduplicate('/')` → `a/b`.
    fn deduplicate(&self, repeated: char) -> String;
    /// Only the digits: `(555) 123-4567` → `5551234567`.
    fn digits(&self) -> String;

    /// Whether the whole text fits a pattern where `*` stands for anything:
    /// `"posts/1/edit".resembles("posts/*")`.
    fn resembles(&self, pattern: &str) -> bool;
}

/// Whether an upper case letter after `prev` and before `rest` starts a new word
/// after an acronym: the `K` of `APIKey`, not the `D` of `IDs`.
fn ends_acronym(prev: Option<char>, rest: &str) -> bool {
    let mut rest = rest.chars();
    let (next, after) = (rest.next(), rest.next());
    let only_an_s = next == Some('s') && !after.is_some_and(char::is_lowercase);
    prev.is_some_and(char::is_uppercase) && next.is_some_and(char::is_lowercase) && !only_an_s
}

/// The words of a name in any style: `BlogPost`, `blog_post`, `blog post`, `HTTPServer`.
fn name_words(s: &str) -> Vec<&str> {
    let mut words = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (i, c) in s.char_indices() {
        if c == '_' || c == '-' || c.is_whitespace() {
            words.push(&s[start..i]);
            start = i + c.len_utf8();
        } else if c.is_uppercase() {
            let after_word = prev.is_some_and(|p| p.is_lowercase() || p.is_numeric());
            if after_word || ends_acronym(prev, &s[i + c.len_utf8()..]) {
                words.push(&s[start..i]);
                start = i;
            }
        }
        prev = Some(c);
    }
    words.push(&s[start..]);
    words.retain(|w| !w.is_empty());
    words
}

fn join_lower(s: &str, separator: &str) -> String {
    name_words(s).iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join(separator)
}

/// The byte position of character `n`, or the end.
fn position(s: &str, n: usize) -> usize {
    s.grapheme_indices(true).nth(n).map_or(s.len(), |(i, _)| i)
}

/// How many characters people see: `कि` is one.
fn letters(s: &str) -> usize {
    s.graphemes(true).count()
}

/// Without upper and lower case, one letter for one letter.
fn fold(s: &str) -> String {
    fn only(mut letters: impl Iterator<Item = char>) -> Option<char> {
        let first = letters.next()?;
        letters.next().is_none().then_some(first)
    }
    let fold = |c: char| {
        let upper = only(c.to_uppercase()).unwrap_or(c);
        only(upper.to_lowercase()).unwrap_or(upper)
    };
    s.chars().map(fold).collect()
}

fn fill(with: char, n: usize) -> impl Iterator<Item = char> {
    std::iter::repeat_n(with, n)
}

impl Str for str {
    fn snake(&self) -> String {
        join_lower(self, "_")
    }
    fn kebab(&self) -> String {
        join_lower(self, "-")
    }
    fn studly(&self) -> String {
        name_words(self).iter().map(|w| w.upper_first()).collect()
    }
    fn camel(&self) -> String {
        let words = name_words(self);
        words.iter().enumerate().map(|(i, w)| if i == 0 { w.to_lowercase() } else { w.upper_first() }).collect()
    }
    fn title(&self) -> String {
        let mut out = String::with_capacity(self.len());
        let mut inside = false;
        for letter in self.graphemes(true) {
            if inside {
                out.push_str(&letter.to_lowercase());
            } else {
                out.push_str(&letter.upper_first());
            }
            inside = letter.starts_with(char::is_alphanumeric) || (inside && letter.starts_with(['\'', '’']));
        }
        out
    }
    fn headline(&self) -> String {
        name_words(self).iter().map(|w| w.upper_first()).collect::<Vec<_>>().join(" ")
    }
    fn upper_first(&self) -> String {
        let mut c = self.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    }
    fn lower_first(&self) -> String {
        let mut c = self.chars();
        c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
    }
    fn split_upper(&self) -> Vec<&str> {
        let mut out = Vec::new();
        let mut start = 0;
        for (i, _) in self.char_indices().filter(|(i, c)| *i > 0 && c.is_uppercase()) {
            out.push(&self[start..i]);
            start = i;
        }
        if start < self.len() {
            out.push(&self[start..]);
        }
        out
    }
    fn slug(&self) -> String {
        self.slug_with("-")
    }
    fn slug_with(&self, separator: &str) -> String {
        // Marks are part of letters in many languages (नमस्ते).
        static WORD: OnceLock<Option<Regex>> = OnceLock::new();
        let word = WORD.get_or_init(|| Regex::new(r"[\p{L}\p{M}\p{N}]+").ok());
        let text = self.replace(['\'', '’'], "").to_lowercase();
        match word {
            Some(word) => word.find_iter(&text).map(|m| m.as_str()).collect::<Vec<_>>().join(separator),
            None => text,
        }
    }
    fn ascii(&self) -> String {
        deunicode::deunicode(self)
    }

    fn plural(&self) -> String {
        inflect::plural(self)
    }
    fn singular(&self) -> String {
        inflect::singular(self)
    }

    fn after(&self, search: &str) -> &str {
        self.split_once(search).map_or(self, |(_, rest)| rest)
    }
    fn after_last(&self, search: &str) -> &str {
        self.rsplit_once(search).filter(|_| !search.is_empty()).map_or(self, |(_, rest)| rest)
    }
    fn before(&self, search: &str) -> &str {
        self.split_once(search).filter(|_| !search.is_empty()).map_or(self, |(first, _)| first)
    }
    fn before_last(&self, search: &str) -> &str {
        self.rsplit_once(search).map_or(self, |(first, _)| first)
    }
    fn between(&self, start: &str, end: &str) -> &str {
        self.after(start).before_last(end)
    }
    fn between_first(&self, start: &str, end: &str) -> &str {
        self.after(start).before(end)
    }
    fn chop_start(&self, prefix: &str) -> &str {
        self.strip_prefix(prefix).unwrap_or(self)
    }
    fn chop_end(&self, suffix: &str) -> &str {
        self.strip_suffix(suffix).unwrap_or(self)
    }
    fn take(&self, n: usize) -> &str {
        &self[..position(self, n)]
    }

    fn start(&self, prefix: &str) -> String {
        if self.starts_with(prefix) {
            self.to_string()
        } else {
            format!("{prefix}{self}")
        }
    }
    fn finish(&self, suffix: &str) -> String {
        if self.ends_with(suffix) {
            self.to_string()
        } else {
            format!("{self}{suffix}")
        }
    }
    fn replace_last(&self, search: &str, replacement: &str) -> String {
        match self.rsplit_once(search).filter(|_| !search.is_empty()) {
            Some((first, rest)) => format!("{first}{replacement}{rest}"),
            None => self.to_string(),
        }
    }
    fn replace_start(&self, search: &str, replacement: &str) -> String {
        match self.strip_prefix(search).filter(|_| !search.is_empty()) {
            Some(rest) => format!("{replacement}{rest}"),
            None => self.to_string(),
        }
    }
    fn replace_end(&self, search: &str, replacement: &str) -> String {
        match self.strip_suffix(search).filter(|_| !search.is_empty()) {
            Some(rest) => format!("{rest}{replacement}"),
            None => self.to_string(),
        }
    }
    fn swap(&self, pairs: &[(&str, &str)]) -> String {
        let mut out = String::with_capacity(self.len());
        let mut rest = self;
        while let Some(c) = rest.chars().next() {
            let longest = pairs.iter().filter(|(from, _)| !from.is_empty() && rest.starts_with(from)).max_by_key(|(from, _)| from.len());
            match longest {
                Some((from, to)) => {
                    out.push_str(to);
                    rest = &rest[from.len()..];
                }
                None => {
                    out.push(c);
                    rest = &rest[c.len_utf8()..];
                }
            }
        }
        out
    }

    fn limit(&self, n: usize) -> String {
        self.limit_with(n, "...")
    }
    fn limit_with(&self, n: usize, end: &str) -> String {
        let short = self.take(n);
        if short.len() == self.len() {
            self.to_string()
        } else {
            format!("{}{end}", short.trim_end())
        }
    }
    fn words(&self, n: usize) -> String {
        self.words_with(n, "...")
    }
    fn words_with(&self, n: usize, end: &str) -> String {
        let mut count = 0;
        let mut inside = false;
        for (i, c) in self.char_indices() {
            if c.is_whitespace() {
                inside = false;
            } else if !inside {
                if count == n {
                    return format!("{}{end}", self[..i].trim_end());
                }
                inside = true;
                count += 1;
            }
        }
        self.to_string()
    }
    fn excerpt(&self, phrase: &str, radius: usize) -> Option<String> {
        let (text, phrase) = (fold(self), fold(phrase));
        let before = text[..text.find(&phrase)?].chars().count();
        let at = |n: usize| self.char_indices().nth(n).map_or(self.len(), |(i, _)| i);
        let (start, end) = (at(before), at(before + phrase.chars().count()));
        let (left, right) = (self[..start].trim_start(), self[end..].trim_end());
        let near_left = &left[position(left, letters(left).saturating_sub(radius))..];
        let near_right = right.take(radius);
        let dots = |cut: bool| if cut { "..." } else { "" };
        Some(format!(
            "{}{}{}{}{}",
            dots(near_left.len() < left.len()),
            near_left.trim_start(),
            &self[start..end],
            near_right.trim_end(),
            dots(near_right.len() < right.len()),
        ))
    }
    fn word_wrap(&self, width: usize) -> String {
        let mut lines = Vec::new();
        for line in self.split('\n') {
            let mut current = String::new();
            let mut length = 0;
            for (i, word) in line.split(' ').enumerate() {
                let n = letters(word);
                if i > 0 {
                    if length + 1 + n > width {
                        lines.push(std::mem::take(&mut current));
                        length = 0;
                    } else {
                        current.push(' ');
                        length += 1;
                    }
                }
                current.push_str(word);
                length += n;
            }
            lines.push(current);
        }
        lines.join("\n")
    }
    fn word_count(&self) -> usize {
        self.split_whitespace().count()
    }

    fn pad_start(&self, width: usize, with: char) -> String {
        fill(with, width.saturating_sub(letters(self))).chain(self.chars()).collect()
    }
    fn pad_end(&self, width: usize, with: char) -> String {
        self.chars().chain(fill(with, width.saturating_sub(letters(self)))).collect()
    }
    fn pad_both(&self, width: usize, with: char) -> String {
        let missing = width.saturating_sub(letters(self));
        fill(with, missing / 2).chain(self.chars()).chain(fill(with, missing - missing / 2)).collect()
    }
    fn mask(&self, with: char, range: impl RangeBounds<usize>) -> String {
        let range = (clone_bound(range.start_bound()), clone_bound(range.end_bound()));
        let mut hidden = [0; 4];
        let hidden: &str = with.encode_utf8(&mut hidden);
        self.graphemes(true).enumerate().map(|(i, letter)| if range.contains(&i) { hidden } else { letter }).collect()
    }
    fn squish(&self) -> String {
        self.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    fn deduplicate(&self, repeated: char) -> String {
        let mut prev = None;
        self.chars().filter(|&c| prev.replace(c) != Some(repeated) || c != repeated).collect()
    }
    fn digits(&self) -> String {
        self.chars().filter(char::is_ascii_digit).collect()
    }

    fn resembles(&self, pattern: &str) -> bool {
        let Some((first, rest)) = pattern.split_once('*') else { return self == pattern };
        let Some(mut text) = self.strip_prefix(first) else { return false };
        let mut parts: Vec<&str> = rest.split('*').collect();
        let last = parts.pop().unwrap_or("");
        for part in parts {
            match text.find(part) {
                Some(i) => text = &text[i + part.len()..],
                None => return false,
            }
        }
        text.ends_with(last)
    }
}

fn clone_bound(b: Bound<&usize>) -> Bound<usize> {
    match b {
        Bound::Included(n) => Bound::Included(*n),
        Bound::Excluded(n) => Bound::Excluded(*n),
        Bound::Unbounded => Bound::Unbounded,
    }
}

#[cfg(test)]
mod tests;

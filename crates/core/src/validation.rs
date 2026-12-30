//! Input validation.
//!
//! Describe the input of a request with a struct that derives `Validate`,
//! and take it as a handler argument. It is read from the query string
//! (`GET`, `DELETE`) or from the JSON or form body (`POST`, `PUT`, `PATCH`),
//! and checked; invalid input gets a `422` response listing every failing field:
//!
//! ```ignore
//! #[derive(Deserialize, Validate)]
//! struct SignUp {
//!     #[validate(required, min = 2, max = 50)]
//!     name: String,
//!     #[validate(required, email)]
//!     email: String,
//!     #[validate(regex = "^[a-z0-9_]+$", message = "Only lowercase letters, digits and _")]
//!     username: String,
//!     #[validate(custom = "not_reserved")]
//!     handle: String,
//! }
//!
//! async fn sign_up(input: SignUp) -> Result<Created<User>> { ... }
//! ```
//!
//! The input type reads the request body, so it must be the **last** argument.
//!
//! The JSON error looks like:
//! ```json
//! {"error":{"status":422,"code":"validation_failed","message":"The given data was invalid.",
//!   "details":{"fields":{"email":["The email field must be a valid email address."]}}}}
//! ```

use crate::error::{Error, Result};
use crate::extract::{fields, read_form, read_urlencoded_body, FromRequest};
use crate::request::Request;
use crate::response::Json;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeMap;
use std::future::Future;

mod checks;

/// The `M` of [`FromRequest`] for `#[derive(Validate)]` input types (generated code only).
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct ViaInput;

/// Read and validate a request's input: the query string for `GET`, `HEAD`,
/// `DELETE` and `OPTIONS`, otherwise the JSON or form body (by `Content-Type`).
/// `database` checks the rules that need one.
#[doc(hidden)]
pub async fn read_input<T, F, Fut>(req: Request, database: F) -> Result<T>
where
    T: Validate + DeserializeOwned + Send,
    F: FnOnce(Vec<DatabaseRule>) -> Fut,
    Fut: Future<Output = Result<ValidationErrors>>,
{
    let input: T = parse_input(req).await?;
    let (errors, rules) = check_all(&input);
    finish(errors, rules, database).await?;
    Ok(input)
}

async fn parse_input<T: Validate + DeserializeOwned + Send>(req: Request) -> Result<T> {
    use http::Method;
    if matches!(*req.method(), Method::GET | Method::HEAD | Method::DELETE | Method::OPTIONS) {
        let query = req.uri().query().unwrap_or("");
        return fields::read_urlencoded(query.as_bytes()).map_err(|e| e.into_invalid(T::label));
    }
    let ct = req
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ct.starts_with("application/x-www-form-urlencoded") {
        read_urlencoded_body(req).await?.map_err(|e| e.into_invalid(T::label))
    } else if ct.starts_with("application/json") || (ct.starts_with("application/") && ct.contains("+json")) {
        Json::<T>::from_request(req).await.map(|j| j.0).map_err(missing_field_is_invalid::<T>)
    } else if ct.starts_with("multipart/form-data") {
        read_form(req).await?.map_err(|e| e.into_invalid(T::label))
    } else {
        Err(Error::new(
            http::StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Send the data as JSON (`Content-Type: application/json`) or as a form (`application/x-www-form-urlencoded`, or `multipart/form-data` with files)",
        )
        .with_code("unsupported_media_type"))
    }
}

/// What is already wrong, and the database rules of the other fields.
#[doc(hidden)]
pub fn check_all(input: &impl Validate) -> (ValidationErrors, Vec<DatabaseRule>) {
    let errors = input.validate().err().unwrap_or_default();
    let mut rules = input.database_rules();
    rules.retain(|r| errors.get(&r.field).is_none());
    (errors, rules)
}

/// Check the database rules too, and fail with everything that is wrong.
#[doc(hidden)]
pub async fn finish<F, Fut>(mut errors: ValidationErrors, rules: Vec<DatabaseRule>, database: F) -> Result<()>
where
    F: FnOnce(Vec<DatabaseRule>) -> Fut,
    Fut: Future<Output = Result<ValidationErrors>>,
{
    if !rules.is_empty() {
        errors.fields.extend(database(rules).await?.fields);
    }
    Ok(errors.into_result()?)
}

/// A `unique`, `exists` or `current_password` rule of a field, with the values to look for.
#[derive(Debug, Clone, PartialEq)]
pub struct DatabaseRule {
    /// The field, like `email` or `address.city`.
    pub field: String,
    /// The table to look in.
    pub table: &'static str,
    /// The column to look in.
    pub column: &'static str,
    /// The values given; none for an empty field.
    pub values: Vec<serde_json::Value>,
    /// What must be true.
    pub kind: DatabaseRuleKind,
    /// The name of the field in messages.
    pub label: &'static str,
    /// The field's own message, if it has one.
    pub message: Option<&'static str>,
}

/// What a [`DatabaseRule`] asks of the table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatabaseRuleKind {
    /// A row with each value.
    Exists,
    /// No row with the value.
    Unique {
        /// The row that may have it.
        ignore: Option<Ignore>,
        /// Whether `Ann` and `ann` are the same.
        ignore_case: bool,
    },
    /// The value is the password of the logged-in user, whose hash is in the column.
    CurrentPassword,
}

/// The row a `unique` rule leaves out, by its `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ignore {
    /// The one in the URL: the parameter with this name, or the one named
    /// after the table (`{user}` for `users`) or `{id}`.
    Route(Option<&'static str>),
    /// The logged-in user.
    Auth,
}

impl DatabaseRule {
    /// The message when the rule fails.
    pub fn failed(&self) -> String {
        let rule = match self.kind {
            DatabaseRuleKind::Exists => "exists",
            DatabaseRuleKind::Unique { .. } => "unique",
            DatabaseRuleKind::CurrentPassword => "current_password",
        };
        let name = self.field.rsplit('.').next().unwrap_or(&self.field);
        match self.message {
            Some(text) => rules::own_message(text),
            None => rules::message(rule, name, self.label, &[]),
        }
    }
}

#[doc(hidden)]
pub fn nest_rules(all: &mut Vec<DatabaseRule>, prefix: &str, inner: Vec<DatabaseRule>) {
    all.extend(inner.into_iter().map(|r| DatabaseRule { field: format!("{prefix}.{}", r.field), ..r }));
}

/// A field left out entirely is reported like any failed rule (`422` with
/// "The email field is required."), not as a broken request.
fn missing_field_is_invalid<T: Validate>(e: Error) -> Error {
    let field = e
        .message()
        .split_once("missing field `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .map(|(name, _)| name.to_string());
    match field {
        Some(name) => {
            let mut errors = ValidationErrors::new();
            errors.add(name.clone(), rules::message("required", &name, T::label(&name).unwrap_or(&name.replace('_', " ")), &[]));
            errors.into()
        }
        None => e,
    }
}

/// A type that can validate itself.
pub trait Validate {
    /// Validate, returning all failures.
    ///
    /// The rules `unique`, `exists` and `current_password` are not included, because
    /// they need the database: use `validation::check(&input).await?` for all of them. An
    /// input type taken as a handler argument is always checked completely.
    fn validate(&self) -> std::result::Result<(), ValidationErrors>;

    /// The `unique`, `exists` and `current_password` rules.
    fn database_rules(&self) -> Vec<DatabaseRule> {
        Vec::new()
    }

    /// The `label` a field has in messages.
    #[doc(hidden)]
    fn label(_field: &str) -> Option<&'static str> {
        None
    }
}

impl<T: Validate> Validate for Vec<T> {
    fn validate(&self) -> std::result::Result<(), ValidationErrors> {
        let mut errs = ValidationErrors::new();
        for (i, item) in self.iter().enumerate() {
            if let Err(e) = item.validate() {
                errs.merge_nested(&i.to_string(), e);
            }
        }
        errs.into_result()
    }

    fn database_rules(&self) -> Vec<DatabaseRule> {
        let mut all = Vec::new();
        for (i, item) in self.iter().enumerate() {
            nest_rules(&mut all, &i.to_string(), item.database_rules());
        }
        all
    }
}

impl<T: Validate> Validate for Option<T> {
    fn validate(&self) -> std::result::Result<(), ValidationErrors> {
        match self {
            Some(v) => v.validate(),
            None => Ok(()),
        }
    }

    fn database_rules(&self) -> Vec<DatabaseRule> {
        self.as_ref().map(Validate::database_rules).unwrap_or_default()
    }
}

/// Validation failures keyed by field name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ValidationErrors {
    /// Messages for each failing field.
    pub fields: BTreeMap<String, Vec<String>>,
}

impl ValidationErrors {
    /// No errors yet.
    pub fn new() -> Self {
        Self::default()
    }
    /// Record a failure.
    pub fn add(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.fields.entry(field.into()).or_default().push(message.into());
    }
    /// Whether there are no failures.
    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }
    /// Messages for one field.
    pub fn get(&self, field: &str) -> Option<&[String]> {
        self.fields.get(field).map(Vec::as_slice)
    }
    /// Merge errors of a nested value under `prefix.`.
    pub fn merge_nested(&mut self, prefix: &str, other: ValidationErrors) {
        for (k, v) in other.fields {
            self.fields.entry(format!("{prefix}.{k}")).or_default().extend(v);
        }
    }
    /// `Ok(())` when empty, otherwise `Err(self)`.
    pub fn into_result(self) -> std::result::Result<(), ValidationErrors> {
        if self.is_empty() {
            Ok(())
        } else {
            Err(self)
        }
    }
}

impl std::fmt::Display for ValidationErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = self.fields.iter().map(|(k, v)| format!("{k}: {}", v.join(", "))).collect();
        write!(f, "{}", parts.join("; "))
    }
}

impl From<ValidationErrors> for Error {
    fn from(e: ValidationErrors) -> Self {
        Error::unprocessable(crate::lang::translate("validation.failed", &[]))
            .with_details(serde_json::json!({ "fields": e.fields }))
    }
}

/// Rule helpers used by `#[derive(Validate)]`. Public so generated code can call them.
pub mod rules {
    pub use super::checks::*;
    use regex::Regex;
    use std::sync::OnceLock;

    /// The name of a field in the current language: `validation.fields.<field>`, else `label`.
    pub fn field_name(field: &str, label: &str) -> String {
        crate::lang::find(&format!("validation.fields.{field}"), &[]).unwrap_or_else(|| label.to_string())
    }

    /// The message of a failed rule in the current language.
    pub fn message(rule: &str, field: &str, label: &str, values: &[(&str, &str)]) -> String {
        let mut all = vec![("field", field_name(field, label))];
        all.extend(values.iter().map(|(name, value)| (*name, value.to_string())));
        crate::lang::translate(&format!("validation.{rule}"), &all)
    }

    /// The message a field brings itself: a key of the language files, or the text.
    pub fn own_message(text: &str) -> String {
        crate::lang::find(text, &[]).unwrap_or_else(|| text.to_string())
    }

    /// Fields with plain values: text, numbers, `bool`, and `Option` or `Vec` of them.
    #[diagnostic::on_unimplemented(
        message = "this validation rule doesn't work with `{Self}`",
        note = "it checks text, numbers and `bool`, also in an `Option` or `Vec`"
    )]
    pub trait Scalars {
        /// The values; none for `None` and blank text.
        fn scalars(&self) -> Vec<serde_json::Value>;
    }
    impl Scalars for String {
        fn scalars(&self) -> Vec<serde_json::Value> {
            self.as_str().scalars()
        }
    }
    impl Scalars for str {
        fn scalars(&self) -> Vec<serde_json::Value> {
            if self.trim().is_empty() { Vec::new() } else { vec![self.into()] }
        }
    }
    impl<T: Scalars + ?Sized> Scalars for &T {
        fn scalars(&self) -> Vec<serde_json::Value> {
            (**self).scalars()
        }
    }
    impl<T: Scalars> Scalars for Option<T> {
        fn scalars(&self) -> Vec<serde_json::Value> {
            self.iter().flat_map(Scalars::scalars).collect()
        }
    }
    impl<T: Scalars> Scalars for Vec<T> {
        fn scalars(&self) -> Vec<serde_json::Value> {
            self.iter().flat_map(Scalars::scalars).collect()
        }
    }
    macro_rules! scalar {
        ($($t:ty),*) => { $(impl Scalars for $t {
            fn scalars(&self) -> Vec<serde_json::Value> { vec![serde_json::json!(self)] }
        })* };
    }
    scalar!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize, f32, f64, bool, uuid::Uuid, crate::str::Ulid);

    fn is_in(value: &serde_json::Value, list: &[&str]) -> bool {
        match value.as_str() {
            Some(text) => list.contains(&text),
            None => list.contains(&value.to_string().as_str()),
        }
    }
    /// Every value is in the list. An empty field passes.
    pub fn one_of(value: &impl Scalars, list: &[&str]) -> bool {
        value.scalars().iter().all(|v| is_in(v, list))
    }
    /// The field has one of these values.
    pub fn has_value(value: &impl Scalars, list: &[&str]) -> bool {
        value.scalars().iter().any(|v| is_in(v, list))
    }

    /// Values that can be "present" (non-empty).
    pub trait Presence {
        /// Whether the value is present.
        fn is_present(&self) -> bool;
    }
    impl Presence for String {
        fn is_present(&self) -> bool {
            !self.trim().is_empty()
        }
    }
    impl Presence for &str {
        fn is_present(&self) -> bool {
            !self.trim().is_empty()
        }
    }
    impl<T: Presence> Presence for Option<T> {
        fn is_present(&self) -> bool {
            self.as_ref().map(Presence::is_present).unwrap_or(false)
        }
    }
    impl<T> Presence for Vec<T> {
        fn is_present(&self) -> bool {
            !self.is_empty()
        }
    }
    macro_rules! always_present {
        ($($t:ty),*) => { $(impl Presence for $t { fn is_present(&self) -> bool { true } })* };
    }
    always_present!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize, f32, f64, bool, char);
    impl Presence for serde_json::Value {
        fn is_present(&self) -> bool {
            !self.is_null()
        }
    }

    /// Values with a size: numbers (their value), strings (chars), collections (len).
    pub trait Measure {
        /// The size, or `None` to skip the rule (e.g. `None` options).
        fn measure(&self) -> Option<f64>;
        /// What is counted: `characters`, `items` or `number`. It chooses the message.
        fn unit(&self) -> &'static str;
    }
    impl Measure for String {
        fn measure(&self) -> Option<f64> {
            Some(self.chars().count() as f64)
        }
        fn unit(&self) -> &'static str {
            "characters"
        }
    }
    impl Measure for &str {
        fn measure(&self) -> Option<f64> {
            Some(self.chars().count() as f64)
        }
        fn unit(&self) -> &'static str {
            "characters"
        }
    }
    impl<T> Measure for Vec<T> {
        fn measure(&self) -> Option<f64> {
            Some(self.len() as f64)
        }
        fn unit(&self) -> &'static str {
            "items"
        }
    }
    impl<T: Measure> Measure for Option<T> {
        fn measure(&self) -> Option<f64> {
            self.as_ref().and_then(Measure::measure)
        }
        fn unit(&self) -> &'static str {
            self.as_ref().map(Measure::unit).unwrap_or("number")
        }
    }
    macro_rules! numeric {
        ($($t:ty),*) => { $(impl Measure for $t {
            fn measure(&self) -> Option<f64> { Some(*self as f64) }
            fn unit(&self) -> &'static str { "number" }
        })* };
    }
    numeric!(i8, i16, i32, i64, u8, u16, u32, u64, usize, isize, f32, f64);

    /// Values viewable as an optional string (for email / regex / url rules).
    pub trait AsStrOpt {
        /// The string, or `None` to skip.
        fn as_str_opt(&self) -> Option<&str>;
    }
    impl AsStrOpt for String {
        fn as_str_opt(&self) -> Option<&str> {
            Some(self)
        }
    }
    impl AsStrOpt for &str {
        fn as_str_opt(&self) -> Option<&str> {
            Some(self)
        }
    }
    impl<T: AsStrOpt> AsStrOpt for Option<T> {
        fn as_str_opt(&self) -> Option<&str> {
            self.as_ref().and_then(AsStrOpt::as_str_opt)
        }
    }

    use crate::time::{BsDate, Date, DateTime, Timestamp, ZonedDateTime};
    always_present!(BsDate, Date, Timestamp, ZonedDateTime, uuid::Uuid, crate::str::Ulid);

    /// A field read as a date.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub enum DateRead {
        /// There is nothing to check: `None` or a blank text.
        Missing,
        /// A text that is not a date.
        Invalid,
        /// The moment; midnight UTC for a day.
        At(Timestamp),
        /// A day in Bikram Sambat, whose today is the day in Nepal.
        Bs(BsDate),
    }
    impl DateRead {
        fn moment(self) -> Option<Timestamp> {
            match self {
                DateRead::At(t) => Some(t),
                DateRead::Bs(d) => d.to_ad().in_tz("UTC").ok().map(Into::into),
                DateRead::Missing | DateRead::Invalid => None,
            }
        }
    }

    /// Values the date rules check: dates, and strings holding one.
    pub trait AsDate {
        /// Read it, for a string in the format of its `date_format` rule.
        fn as_date(&self, format: Option<&str>) -> DateRead;
        /// The text of a string field.
        fn date_text(&self) -> Option<&str> {
            None
        }
    }
    impl AsDate for Date {
        fn as_date(&self, _: Option<&str>) -> DateRead {
            self.in_tz("UTC").map_or(DateRead::Invalid, |t| DateRead::At(t.timestamp()))
        }
    }
    impl AsDate for BsDate {
        fn as_date(&self, _: Option<&str>) -> DateRead {
            DateRead::Bs(*self)
        }
    }
    impl AsDate for Timestamp {
        fn as_date(&self, _: Option<&str>) -> DateRead {
            DateRead::At(*self)
        }
    }
    impl AsDate for ZonedDateTime {
        fn as_date(&self, _: Option<&str>) -> DateRead {
            DateRead::At(self.timestamp())
        }
    }
    impl AsDate for str {
        fn as_date(&self, format: Option<&str>) -> DateRead {
            if self.trim().is_empty() {
                return DateRead::Missing;
            }
            let read = match format {
                Some(f) => Timestamp::strptime(f, self),
                None => self.parse(),
            };
            read.map_or(DateRead::Invalid, DateRead::At)
        }
        fn date_text(&self) -> Option<&str> {
            Some(self)
        }
    }
    impl AsDate for String {
        fn as_date(&self, format: Option<&str>) -> DateRead {
            self.as_str().as_date(format)
        }
        fn date_text(&self) -> Option<&str> {
            Some(self)
        }
    }
    impl<T: AsDate + ?Sized> AsDate for &T {
        fn as_date(&self, format: Option<&str>) -> DateRead {
            (**self).as_date(format)
        }
        fn date_text(&self) -> Option<&str> {
            (**self).date_text()
        }
    }
    impl<T: AsDate> AsDate for Option<T> {
        fn as_date(&self, format: Option<&str>) -> DateRead {
            self.as_ref().map_or(DateRead::Missing, |d| d.as_date(format))
        }
        fn date_text(&self) -> Option<&str> {
            self.as_ref().and_then(AsDate::date_text)
        }
    }

    fn text_is(value: &impl AsDate, check: impl Fn(&str) -> bool) -> bool {
        value.date_text().is_none_or(|s| s.trim().is_empty() || check(s))
    }
    /// A calendar date like `2026-10-05`.
    pub fn date(value: &impl AsDate) -> bool {
        text_is(value, |s| s.len() == 10 && s.parse::<Date>().is_ok())
    }
    /// RFC 3339 with seconds and an offset, like `2026-10-05T14:30:00Z`.
    pub fn datetime(value: &impl AsDate) -> bool {
        text_is(value, |s| {
            let offset = s.get(19..).is_some_and(|rest| rest.ends_with(['Z', 'z']) || rest.contains(['+', '-']));
            offset && s.as_bytes().get(16) == Some(&b':') && s.parse::<Timestamp>().is_ok()
        })
    }
    /// Text written exactly in a format like `%d/%m/%Y`.
    pub fn date_format(value: &impl AsDate, format: &str) -> bool {
        text_is(value, |s| DateTime::strptime(format, s).is_ok_and(|d| d.is_written(format, s)))
    }
    /// A timezone name like `Asia/Kathmandu`.
    pub fn timezone(name: &str) -> bool {
        crate::time::is_timezone(name)
    }
    /// Whether `a` compares to `b` as `ok` says. A missing date passes, text that is not a date fails.
    pub fn compare_dates(a: DateRead, b: DateRead, ok: fn(Timestamp, Timestamp) -> bool) -> bool {
        match (a, b) {
            (DateRead::Missing, _) | (_, DateRead::Missing) => true,
            (a, b) => a.moment().zip(b.moment()).is_some_and(|(a, b)| ok(a, b)),
        }
    }
    /// Like [`compare_dates`], with the day of `a` and today, in UTC
    /// (in Nepal for a [`BsDate`]).
    pub fn compare_with_today(a: DateRead, ok: fn(Date, Date) -> bool) -> bool {
        match a {
            DateRead::Missing => true,
            DateRead::Invalid => false,
            DateRead::At(t) => ok(t.date(), crate::time::today()),
            DateRead::Bs(d) => ok(d.to_ad(), BsDate::today().to_ad()),
        }
    }

    pub use crate::extract::UploadedFile;

    /// Values holding uploaded files (for the `image`, `extensions` and
    /// `max_kilobytes` rules).
    pub trait Files {
        /// The files, none for `None`.
        fn files(&self) -> Vec<&UploadedFile>;
    }
    impl Files for UploadedFile {
        fn files(&self) -> Vec<&UploadedFile> {
            vec![self]
        }
    }
    impl<T: Files> Files for Option<T> {
        fn files(&self) -> Vec<&UploadedFile> {
            self.iter().flat_map(Files::files).collect()
        }
    }
    impl<T: Files> Files for Vec<T> {
        fn files(&self) -> Vec<&UploadedFile> {
            self.iter().flat_map(Files::files).collect()
        }
    }
    impl Presence for UploadedFile {
        fn is_present(&self) -> bool {
            self.size() > 0
        }
    }

    /// A pragmatic email check (one `@`, non-empty local part, dotted domain, no spaces).
    pub fn email(s: &str) -> bool {
        let Some((local, domain)) = s.split_once('@') else { return false };
        !local.is_empty()
            && local.len() <= 64
            && !domain.contains('@')
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && !domain.contains("..")
            && !s.chars().any(|c| c.is_whitespace() || c.is_control())
            && domain.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.')
    }

    /// An absolute http(s) URL with a host.
    pub fn url(s: &str) -> bool {
        let rest = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"));
        match rest {
            Some(r) => {
                let host = r.split(['/', '?', '#']).next().unwrap_or("");
                !host.is_empty() && !s.chars().any(char::is_whitespace)
            }
            None => false,
        }
    }

    /// Match `s` against a lazily compiled pattern cached in `cell`.
    /// An invalid pattern never matches (and logs an error once compiled).
    pub fn regex_match(cell: &'static OnceLock<Option<Regex>>, pattern: &str, s: &str) -> bool {
        let re = cell.get_or_init(|| match Regex::new(pattern) {
            Ok(r) => Some(r),
            Err(e) => {
                tracing::error!("invalid validation regex `{pattern}`: {e}");
                None
            }
        });
        re.as_ref().map(|r| r.is_match(s)).unwrap_or(false)
    }

    /// Re-exported so generated code does not need its own `regex` dependency.
    pub use regex::Regex as RegexType;
}

#[cfg(test)]
mod tests {
    use super::rules::*;
    use super::*;

    #[test]
    fn email_rule() {
        assert!(email("a@b.co"));
        assert!(email("first.last+tag@sub.example.org"));
        assert!(!email("nope"));
        assert!(!email("a@b"));
        assert!(!email("a b@c.com"));
        assert!(!email("@c.com"));
    }

    #[test]
    fn presence_and_measure() {
        assert!(!String::from("  ").is_present());
        assert!(Some("x".to_string()).is_present());
        assert!(!None::<String>.is_present());
        assert_eq!("héllo".to_string().measure(), Some(5.0));
        assert_eq!(None::<String>.measure(), None);
        assert_eq!(7u8.measure(), Some(7.0));
    }

    #[test]
    fn url_rule() {
        assert!(url("https://example.com/x"));
        assert!(!url("ftp://example.com"));
        assert!(!url("https://"));
    }

    #[test]
    fn errors_into_422() {
        let mut e = ValidationErrors::new();
        e.add("name", "required");
        let err: Error = e.into();
        assert_eq!(err.status(), http::StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(err.details().map(|d| d["fields"]["name"][0].clone()), Some(serde_json::json!("required")));
    }
}

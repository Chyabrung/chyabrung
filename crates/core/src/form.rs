//! HTML forms: what a page needs to show a form again after invalid input.
//!
//! When a browser submits a form and validation fails, the session
//! middleware (`sessions(key)`) sends it back to the form's page with the
//! messages and what was typed. Pages read both with `cx.form()`.

use crate::error::{ErrorReport, Result};
use crate::extract::FromRequestParts;
use crate::Error;
use http::request::Parts;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

/// The most bytes of errors and typed values kept for the next page.
/// Sessions live in a cookie by default, and browsers drop cookies over 4 KB.
const MAX_BYTES: usize = 2000;

/// The CSRF token for the current request; render it into forms.
#[derive(Debug, Clone)]
pub struct CsrfToken(pub String);

impl CsrfToken {
    /// A hidden form input with the token.
    pub fn field(&self) -> String {
        format!("<input type=\"hidden\" name=\"_token\" value=\"{}\">", crate::dev_page::escape(&self.0))
    }
}

impl FromRequestParts for CsrfToken {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        parts
            .extensions
            .get::<CsrfToken>()
            .cloned()
            .ok_or_else(|| Error::internal("No CSRF token: add `.middleware(csrf())` to your app"))
    }
}

/// The messages and typed values of a form that failed validation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormState {
    /// Messages for each failing field.
    pub errors: BTreeMap<String, Vec<String>>,
    /// What the user typed, by field name (never passwords).
    pub old: BTreeMap<String, String>,
}

impl FormState {
    /// The state to show for a failed response, or `None` when the response
    /// is not a validation error. Long values are left out so the result
    /// fits in a cookie.
    pub fn from_failure(report: &ErrorReport, submitted: &SubmittedForm) -> Option<Self> {
        let fields = report.details.as_ref()?.get("fields")?;
        let errors: BTreeMap<String, Vec<String>> = serde_json::from_value(fields.clone()).ok()?;
        if errors.is_empty() {
            return None;
        }
        let mut state = Self { errors, old: BTreeMap::new() };
        let mut left = MAX_BYTES.saturating_sub(serde_json::to_string(&state).map(|s| s.len()).unwrap_or(MAX_BYTES));
        let mut values = submitted.take();
        values.sort_by_key(|(_, v)| v.len());
        for (name, value) in values {
            let secret = name.starts_with('_') || name.to_lowercase().contains("password");
            let size = serde_json::to_string(&(&name, &value)).map(|s| s.len()).unwrap_or(MAX_BYTES);
            if !secret && size <= left {
                left -= size;
                state.old.insert(name, value);
            }
        }
        Some(state)
    }
}

/// Remembers the form fields of the current request, so they can be shown
/// again if validation fails. Added by the session middleware and filled by
/// the [`Form`](crate::Form) extractor.
#[derive(Debug, Clone, Default)]
pub struct SubmittedForm(Arc<Mutex<Vec<(String, String)>>>);

impl SubmittedForm {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<(String, String)>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub(crate) fn remember(&self, body: &[u8]) {
        *self.lock() = serde_urlencoded::from_bytes(body).unwrap_or_default();
    }
    pub(crate) fn remember_values(&self, values: Vec<(String, String)>) {
        *self.lock() = values;
    }
    fn take(&self) -> Vec<(String, String)> {
        std::mem::take(&mut *self.lock())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IntoResponse, ValidationErrors};

    fn report() -> ErrorReport {
        let mut e = ValidationErrors::new();
        e.add("title", "The title field is required.");
        Error::from(e).into_response().extensions().get::<ErrorReport>().cloned().unwrap()
    }

    #[test]
    fn keeps_typed_values_but_no_secrets_or_huge_ones() {
        let form = SubmittedForm::default();
        form.remember(format!("name=Ann&password=x&_token=t&body={}", "a".repeat(5000)).as_bytes());
        let state = FormState::from_failure(&report(), &form).unwrap();
        assert_eq!(state.errors["title"], ["The title field is required."]);
        assert_eq!(state.old.keys().collect::<Vec<_>>(), ["name"]);
    }

    #[test]
    fn other_errors_are_not_form_failures() {
        let r = Error::not_found("x").report();
        assert!(FormState::from_failure(&r, &SubmittedForm::default()).is_none());
    }
}

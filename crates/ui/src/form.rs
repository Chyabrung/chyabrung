//! Forms in pages: the CSRF token, messages and typed values.

use chyabrung_core::{CsrfToken, FormState};
use leptos::prelude::*;

/// What a page needs to render a form. Get it with
/// [`cx.form()`](crate::PageContext::form).
///
/// ```ignore
/// let form = cx.form();
/// view! {
///     <form method="post" action="/posts">
///         {form.csrf()}
///         <input name="title" value=form.old("title") />
///         <p>{form.error("title")}</p>
///         <button>"Save"</button>
///     </form>
/// }
/// ```
#[derive(Debug, Clone, Default)]
pub struct PageForm {
    pub(crate) token: Option<CsrfToken>,
    pub(crate) state: Option<FormState>,
}

impl PageForm {
    /// The hidden CSRF input. Put it first inside every `<form method="post">`.
    pub fn csrf(&self) -> AnyView {
        let failed = self.has_errors();
        self.token
            .clone()
            .map(|t| view! { <input type="hidden" name="_token" value=t.0 data-failed=failed /> })
            .into_any()
    }
    /// What the user typed before validation failed, else empty.
    pub fn old(&self, field: &str) -> String {
        self.old_or(field, "")
    }
    /// What the user typed before validation failed, else `value`
    /// (for edit forms: `form.old_or("title", &post.title)`).
    pub fn old_or(&self, field: &str, value: &str) -> String {
        self.state.as_ref().and_then(|s| s.old.get(field)).cloned().unwrap_or_else(|| value.to_string())
    }
    /// The first message for a field, if it failed validation.
    pub fn error(&self, field: &str) -> Option<String> {
        self.state.as_ref()?.errors.get(field)?.first().cloned()
    }
    /// Whether the last submit failed validation.
    pub fn has_errors(&self) -> bool {
        self.state.is_some()
    }
}

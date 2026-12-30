use crate::http::{Error, Result};
use crate::{warn, window};
use serde::de::DeserializeOwned;
use std::fmt::Display;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::JsCast;
use web_sys::{HtmlElement, HtmlInputElement, HtmlSelectElement, HtmlTextAreaElement, KeyboardEvent};

fn document() -> web_sys::Document {
    window().document().expect("the window has a document")
}

/// The first element for a CSS selector: `find("#title")`, `find("form button")`.
///
/// When there is none, the browser's console says so and everything done with
/// the result is ignored. Check with [`Element::exists`].
pub fn find(selector: &str) -> Element {
    let found = document().query_selector(selector).ok().flatten();
    if found.is_none() {
        warn(&format!("There is no `{selector}` on this page"));
    }
    Element(found)
}

/// Every element for a CSS selector.
pub fn find_all(selector: &str) -> Vec<Element> {
    list(document().query_selector_all(selector))
}

fn list(found: std::result::Result<web_sys::NodeList, wasm_bindgen::JsValue>) -> Vec<Element> {
    let Ok(nodes) = found else { return Vec::new() };
    (0..nodes.length()).filter_map(|i| nodes.item(i)?.dyn_into().ok()).map(|e| Element(Some(e))).collect()
}

/// A new element, to be added with [`Element::append`]: `create("li")`.
pub fn create(tag: &str) -> Element {
    Element(document().create_element(tag).ok())
}

/// An element of the page, from [`find`].
#[derive(Clone, Debug)]
pub struct Element(Option<web_sys::Element>);

impl Element {
    fn html_element(&self) -> Option<&HtmlElement> {
        self.0.as_ref()?.dyn_ref()
    }

    /// Whether [`find`] found it.
    pub fn exists(&self) -> bool {
        self.0.is_some()
    }

    /// The element itself, for `web-sys` calls not covered here.
    pub fn raw(&self) -> Option<&web_sys::Element> {
        self.0.as_ref()
    }

    /// The first element inside this one for a CSS selector.
    pub fn find(&self, selector: &str) -> Element {
        Element(self.0.as_ref().and_then(|e| e.query_selector(selector).ok().flatten()))
    }

    /// Every element inside this one for a CSS selector.
    pub fn find_all(&self, selector: &str) -> Vec<Element> {
        self.0.as_ref().map(|e| list(e.query_selector_all(selector))).unwrap_or_default()
    }

    /// The closest element around this one for a CSS selector.
    pub fn closest(&self, selector: &str) -> Element {
        Element(self.0.as_ref().and_then(|e| e.closest(selector).ok().flatten()))
    }

    // ---- content ----

    /// The text inside.
    pub fn text(&self) -> String {
        self.0.as_ref().and_then(|e| e.text_content()).unwrap_or_default()
    }

    /// Show a text or number. Safe for anything a user typed.
    pub fn set_text(&self, value: impl Display) {
        if let Some(e) = &self.0 {
            e.set_text_content(Some(&value.to_string()));
        }
    }

    /// Show HTML. Never pass something a user typed.
    pub fn set_html(&self, html: &str) {
        if let Some(e) = &self.0 {
            e.set_inner_html(html);
        }
    }

    /// Read the JSON inside, from
    /// `<script type="application/json" id="posts">{{ posts|tojson }}</script>`.
    pub fn json<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_str(&self.text()).map_err(|e| Error::new(format!("this is not the expected JSON: {e}")))
    }

    /// Add an element at the end.
    pub fn append(&self, child: &Element) {
        if let (Some(e), Some(c)) = (&self.0, &child.0) {
            let _ = e.append_child(c);
        }
    }

    /// Take it off the page.
    pub fn remove(&self) {
        if let Some(e) = &self.0 {
            e.remove();
        }
    }

    // ---- form fields ----

    /// What an input, select or textarea holds.
    pub fn value(&self) -> String {
        let Some(e) = &self.0 else { return String::new() };
        if let Some(i) = e.dyn_ref::<HtmlInputElement>() {
            return i.value();
        }
        if let Some(t) = e.dyn_ref::<HtmlTextAreaElement>() {
            return t.value();
        }
        e.dyn_ref::<HtmlSelectElement>().map(|s| s.value()).unwrap_or_default()
    }

    /// Fill an input, select or textarea.
    pub fn set_value(&self, value: impl Display) {
        let value = value.to_string();
        let Some(e) = &self.0 else { return };
        if let Some(i) = e.dyn_ref::<HtmlInputElement>() {
            i.set_value(&value);
        } else if let Some(t) = e.dyn_ref::<HtmlTextAreaElement>() {
            t.set_value(&value);
        } else if let Some(s) = e.dyn_ref::<HtmlSelectElement>() {
            s.set_value(&value);
        }
    }

    /// Whether a checkbox is checked.
    pub fn checked(&self) -> bool {
        self.0.as_ref().and_then(|e| e.dyn_ref::<HtmlInputElement>()).is_some_and(|i| i.checked())
    }

    /// Check or uncheck a checkbox.
    pub fn set_checked(&self, on: bool) {
        if let Some(i) = self.0.as_ref().and_then(|e| e.dyn_ref::<HtmlInputElement>()) {
            i.set_checked(on);
        }
    }

    /// Put the cursor in it.
    pub fn focus(&self) {
        if let Some(e) = self.html_element() {
            let _ = e.focus();
        }
    }

    // ---- looks ----

    /// An attribute, or an empty string: `button.attr("data-id")`.
    pub fn attr(&self, name: &str) -> String {
        self.0.as_ref().and_then(|e| e.get_attribute(name)).unwrap_or_default()
    }

    /// Set an attribute.
    pub fn set_attr(&self, name: &str, value: impl Display) {
        if let Some(e) = &self.0 {
            let _ = e.set_attribute(name, &value.to_string());
        }
    }

    /// Remove an attribute.
    pub fn remove_attr(&self, name: &str) {
        if let Some(e) = &self.0 {
            let _ = e.remove_attribute(name);
        }
    }

    /// Add CSS classes, separated by spaces.
    pub fn add_class(&self, classes: &str) {
        self.classes(classes, |list, c| list.add_1(c).is_ok());
    }

    /// Remove CSS classes, separated by spaces.
    pub fn remove_class(&self, classes: &str) {
        self.classes(classes, |list, c| list.remove_1(c).is_ok());
    }

    /// Add the CSS classes when missing, remove them when there.
    pub fn toggle_class(&self, classes: &str) {
        self.classes(classes, |list, c| list.toggle(c).is_ok());
    }

    fn classes(&self, classes: &str, f: impl Fn(&web_sys::DomTokenList, &str) -> bool) {
        if let Some(e) = &self.0 {
            let list = e.class_list();
            for c in classes.split_whitespace() {
                f(&list, c);
            }
        }
    }

    /// Show an element that has the `hidden` attribute.
    pub fn show(&self) {
        self.remove_attr("hidden");
    }

    /// Hide it.
    pub fn hide(&self) {
        self.set_attr("hidden", "");
    }

    // ---- events ----

    /// Run `f` on every click.
    pub fn on_click(&self, mut f: impl FnMut() + 'static) {
        self.on("click", move |_| f());
    }

    /// Run `f` with the value on every key press in a field.
    pub fn on_input(&self, mut f: impl FnMut(String) + 'static) {
        self.on("input", move |e| f(e.target().value()));
    }

    /// Run `f` with the value after a field, select or checkbox changed.
    pub fn on_change(&self, mut f: impl FnMut(String) + 'static) {
        self.on("change", move |e| f(e.target().value()));
    }

    /// Run `f` instead of sending the form.
    pub fn on_submit(&self, mut f: impl FnMut() + 'static) {
        self.on("submit", move |e| {
            e.prevent_default();
            f();
        });
    }

    /// Run `f` on any event: `field.on("keydown", |e| log(e.key()))`.
    pub fn on(&self, event: &str, mut f: impl FnMut(Event) + 'static) {
        let Some(e) = &self.0 else { return };
        let scope = crate::scope::Scope::current();
        let handler = Closure::<dyn FnMut(web_sys::Event)>::new(move |raw| scope.enter(|| f(Event(raw))));
        let _ = e.add_event_listener_with_callback(event, handler.as_ref().unchecked_ref());
        handler.forget();
    }
}

/// Something that happened to an element, given to [`Element::on`].
#[derive(Clone, Debug)]
pub struct Event(web_sys::Event);

impl Event {
    /// The element it happened to.
    pub fn target(&self) -> Element {
        Element(self.0.target().and_then(|t| t.dyn_into().ok()))
    }
    /// The key of a keyboard event: `Enter`, `Escape`, `a`.
    pub fn key(&self) -> String {
        self.0.dyn_ref::<KeyboardEvent>().map(|k| k.key()).unwrap_or_default()
    }
    /// Stop what the browser would do by itself.
    pub fn prevent_default(&self) {
        self.0.prevent_default();
    }
    /// The event itself, for `web-sys` calls not covered here.
    pub fn raw(&self) -> &web_sys::Event {
        &self.0
    }
}

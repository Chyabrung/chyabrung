//! Messages in tests, without another service.

use crate::message::{matches, Message, Reply};
use crate::transport::lock;
use chyabrung_core::test_run::TestRun;
use chyabrung_core::{Error, Result};
use serde::Serialize;
use std::sync::{Arc, Mutex};

/// Keep the messages of this test instead of sending them.
///
/// ```ignore
/// #[chyabrung::test]
/// async fn tells_the_others() {
///     let messages = service::fake().with("stock.left", 3);
///
///     let client = TestClient::new(app());
///     client.post("/orders").json(&json!({ "book": 7 })).send().await.assert_status(201);
///
///     messages.assert_emitted("orders.created");
/// }
/// ```
///
/// Keep the returned value for as long as messages should be faked.
///
/// # Panics
///
/// Outside a test run with `#[chyabrung::test]`.
#[track_caller]
pub fn fake() -> Fake {
    let Some(test) = TestRun::current() else {
        panic!("`service::fake()` works in tests: mark the test with #[chyabrung::test]");
    };
    let state = Arc::new(FakeState::default());
    test.set(state.clone());
    Fake { state }
}

#[derive(Default)]
pub(crate) struct FakeState {
    answers: Mutex<Vec<(String, Reply)>>,
    asked: Mutex<Vec<Message>>,
    emitted: Mutex<Vec<Message>>,
}

impl FakeState {
    pub(crate) fn current() -> Option<Arc<Self>> {
        TestRun::current()?.get()
    }

    pub(crate) fn emit(&self, message: Message) {
        lock(&self.emitted).push(message);
    }

    pub(crate) fn ask(&self, message: Message) -> Result<Reply> {
        let answer = lock(&self.answers).iter().find(|(name, _)| matches(name, &message.name)).map(|(_, r)| r.clone());
        let name = message.name.clone();
        lock(&self.asked).push(message);
        answer.ok_or_else(|| Error::internal(format!("`{name}` has no fake answer: add one with `.with(\"{name}\", answer)`")))
    }
}

/// The messages of a test, from [`fake`].
#[must_use = "messages are faked only while this value is kept: `let messages = service::fake();`"]
pub struct Fake {
    state: Arc<FakeState>,
}

impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fake").field("emitted", &names(&self.emitted())).field("asked", &names(&self.asked())).finish()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        if let Some(test) = TestRun::current() {
            test.unset(&self.state);
        }
    }
}

fn names(messages: &[Message]) -> Vec<String> {
    messages.iter().map(|m| m.name.clone()).collect()
}

fn list(messages: &[Message]) -> String {
    if messages.is_empty() { "nothing".into() } else { names(messages).join(", ") }
}

impl Fake {
    /// Answer this question. `*` stands for one word of the name. The first
    /// match wins.
    #[track_caller]
    pub fn with(self, name: &str, answer: impl Serialize) -> Self {
        match serde_json::to_vec(&answer) {
            Ok(data) => lock(&self.state.answers).push((name.into(), Reply::ok(data))),
            Err(e) => panic!("the fake answer to `{name}` can't be written as JSON: {e}"),
        }
        self
    }

    /// Answer this question with an error: `.with_error("stock.left", Error::not_found("No such book"))`.
    pub fn with_error(self, name: &str, error: Error) -> Self {
        lock(&self.state.answers).push((name.into(), Reply::error(&error)));
        self
    }

    /// The events so far.
    pub fn emitted(&self) -> Vec<Message> {
        lock(&self.state.emitted).clone()
    }

    /// The questions so far.
    pub fn asked(&self) -> Vec<Message> {
        lock(&self.state.asked).clone()
    }

    /// Check that an event was sent.
    #[track_caller]
    pub fn assert_emitted(&self, name: &str) {
        let all = self.emitted();
        assert!(all.iter().any(|m| matches(name, &m.name)), "`{name}` was not emitted; emitted: {}", list(&all));
    }

    /// Check that an event was sent with data for which `check` is true.
    #[track_caller]
    pub fn assert_emitted_with(&self, name: &str, check: impl Fn(serde_json::Value) -> bool) {
        self.assert_emitted(name);
        let data: Vec<serde_json::Value> =
            self.emitted().iter().filter(|m| matches(name, &m.name)).filter_map(|m| m.json().ok()).collect();
        assert!(data.iter().cloned().any(check), "`{name}` was emitted, but with other data: {data:?}");
    }

    /// Check that an event was not sent.
    #[track_caller]
    pub fn assert_not_emitted(&self, name: &str) {
        assert!(!self.emitted().iter().any(|m| matches(name, &m.name)), "`{name}` was emitted");
    }

    /// Check that no event was sent.
    #[track_caller]
    pub fn assert_nothing_emitted(&self) {
        let all = self.emitted();
        assert!(all.is_empty(), "expected no events, but emitted: {}", list(&all));
    }

    /// Check that a question was asked.
    #[track_caller]
    pub fn assert_asked(&self, name: &str) {
        let all = self.asked();
        assert!(all.iter().any(|m| matches(name, &m.name)), "`{name}` was not asked; asked: {}", list(&all));
    }
}

//! Notifications in tests, without sending them.

use crate::{Channel, Notifiable, Notification};
use chyabrung_core::test_run::TestRun;
use std::sync::{Arc, Mutex, MutexGuard};

/// A notification a test kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    /// What was notified, like `users`.
    pub user_type: String,
    /// The id of the user.
    pub user_id: String,
    /// The kind, like `order_shipped`.
    pub kind: String,
    /// Where it would have gone.
    pub channels: Vec<Channel>,
    /// What `Notification::data` returned.
    pub data: serde_json::Value,
}

#[derive(Default)]
struct State(Mutex<Vec<Sent>>);

impl State {
    fn lock(&self) -> MutexGuard<'_, Vec<Sent>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Keep the notifications of this test instead of sending them.
///
/// ```ignore
/// #[chyabrung::test]
/// async fn tells_the_buyer() {
///     let sent = notification::fake();
///     // ... ship the order
///     sent.assert_sent_to(&ann, "order_shipped");
/// }
/// ```
///
/// Keep the returned value for as long as notifications should be faked.
///
/// # Panics
///
/// Outside a test run with `#[chyabrung::test]`.
#[track_caller]
pub fn fake() -> Fake {
    let Some(test) = TestRun::current() else {
        panic!("`notification::fake()` works in tests: mark the test with #[chyabrung::test]");
    };
    let state = Arc::new(State::default());
    test.set(state.clone());
    Fake { state }
}

/// Keep a notification if this is a test with [`fake`].
pub(crate) fn keep<U: Notifiable, N: Notification<U>>(user: &U, notification: &N) -> bool {
    let Some(state) = TestRun::current().and_then(|test| test.get::<State>()) else { return false };
    state.lock().push(Sent {
        user_type: U::MORPH_NAME.into(),
        user_id: user.primary_key_value().to_string(),
        kind: notification.kind(),
        channels: notification.via(user),
        data: notification.data(user),
    });
    true
}

/// The notifications of a test, from [`fake`].
#[must_use = "notifications are faked only while this value is kept: `let sent = notification::fake();`"]
pub struct Fake {
    state: Arc<State>,
}

impl std::fmt::Debug for Fake {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fake").field("sent", &self.sent()).finish()
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        if let Some(test) = TestRun::current() {
            test.unset(&self.state);
        }
    }
}

impl Fake {
    /// The notifications so far.
    pub fn sent(&self) -> Vec<Sent> {
        self.state.lock().clone()
    }

    fn list(&self) -> String {
        let all: Vec<String> = self.sent().iter().map(|s| format!("{} to {} {}", s.kind, s.user_type, s.user_id)).collect();
        if all.is_empty() { "nothing".into() } else { all.join(", ") }
    }

    /// Check that this kind was sent to somebody.
    #[track_caller]
    pub fn assert_sent(&self, kind: &str) {
        assert!(self.sent().iter().any(|s| s.kind == kind), "`{kind}` was not sent; sent: {}", self.list());
    }

    /// Check that this user got this kind.
    #[track_caller]
    pub fn assert_sent_to<U: Notifiable>(&self, user: &U, kind: &str) {
        let id = user.primary_key_value().to_string();
        let got = self.sent().iter().any(|s| s.kind == kind && s.user_type == U::MORPH_NAME && s.user_id == id);
        assert!(got, "`{kind}` was not sent to {} {id}; sent: {}", U::MORPH_NAME, self.list());
    }

    /// Check that nobody got this kind.
    #[track_caller]
    pub fn assert_not_sent(&self, kind: &str) {
        assert!(!self.sent().iter().any(|s| s.kind == kind), "`{kind}` was sent: {}", self.list());
    }

    /// Check that nobody was notified.
    #[track_caller]
    pub fn assert_nothing_sent(&self) {
        assert!(self.sent().is_empty(), "sent: {}", self.list());
    }
}

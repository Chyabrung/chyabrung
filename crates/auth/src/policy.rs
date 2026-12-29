//! Policies: who may do what with a record.
//!
//! ```ignore
//! pub struct PostPolicy;
//!
//! #[policy]
//! impl PostPolicy {
//!     pub fn update(user: &User, post: &Post) -> bool {
//!         user.id == post.user_id
//!     }
//! }
//!
//! async fn update(user: Auth<User>, post: Post) -> Result<Post> {
//!     user.authorize(PostPolicy::update, &post).await?;   // 403 when denied
//!     Ok(post)
//! }
//! ```

use crate::identity::{Auth, Identity};
#[cfg(feature = "db")]
use chyabrung_core::PathParams;
use chyabrung_core::{Error, FromRequestParts, Request, Result};
use futures_util::future::BoxFuture;
use http::request::Parts;
use http::StatusCode;
use std::future::Future;

const DENIED: &str = "This action is unauthorized.";

/// The answer of a policy, when `bool` is not enough: a denial with its own
/// message or status.
///
/// ```ignore
/// pub fn update(user: &User, post: &Post) -> Access {
///     if user.id == post.user_id { Access::allow() } else { Access::deny("You do not own this post.") }
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[must_use]
pub struct Access {
    denied: Option<(StatusCode, String)>,
}

impl Access {
    /// Allow it.
    pub fn allow() -> Self {
        Self { denied: None }
    }
    /// Deny it with a `403` and this message.
    pub fn deny(message: impl Into<String>) -> Self {
        Self { denied: Some((StatusCode::FORBIDDEN, message.into())) }
    }
    /// Deny it with a `404`, so nobody learns that the record exists.
    pub fn deny_as_not_found() -> Self {
        Self::deny_with_status(404)
    }
    /// Deny it with another error status (400 to 599), e.g. `402`.
    pub fn deny_with_status(status: u16) -> Self {
        let status = StatusCode::from_u16(status)
            .ok()
            .filter(|s| s.is_client_error() || s.is_server_error())
            .unwrap_or(StatusCode::FORBIDDEN);
        Self { denied: Some((status, status.canonical_reason().unwrap_or(DENIED).to_string())) }
    }
    /// Whether it is allowed.
    pub fn is_allowed(&self) -> bool {
        self.denied.is_none()
    }
    /// `Ok(())` when allowed, otherwise the error to answer with.
    pub fn into_result(self) -> Result<()> {
        match self.denied {
            None => Ok(()),
            Some((status, message)) => Err(Error::new(status, message)),
        }
    }
}

impl From<bool> for Access {
    fn from(allowed: bool) -> Self {
        if allowed {
            Self::allow()
        } else {
            Self::deny(DENIED)
        }
    }
}

/// What a policy function may return: `bool`, [`Access`], or a `Result` of one of them.
#[diagnostic::on_unimplemented(
    message = "a policy function cannot return `{Self}`",
    label = "return `bool`, `Access`, `Result<bool>` or `Result<Access>`"
)]
pub trait PolicyAnswer: Send {
    #[doc(hidden)]
    fn decided(allowed: bool) -> Self;
    #[doc(hidden)]
    fn into_access(self) -> Result<Access>;
}

impl PolicyAnswer for bool {
    fn decided(allowed: bool) -> Self {
        allowed
    }
    fn into_access(self) -> Result<Access> {
        Ok(self.into())
    }
}

impl PolicyAnswer for Access {
    fn decided(allowed: bool) -> Self {
        allowed.into()
    }
    fn into_access(self) -> Result<Access> {
        Ok(self)
    }
}

impl<T: PolicyAnswer> PolicyAnswer for Result<T> {
    fn decided(allowed: bool) -> Self {
        Ok(T::decided(allowed))
    }
    fn into_access(self) -> Result<Access> {
        self?.into_access()
    }
}

/// One function of a `#[policy]`, e.g. `PostPolicy::update`, checking a user
/// of type `U`. Written by the macro.
#[diagnostic::on_unimplemented(
    message = "this policy function does not check `{U}`",
    label = "pass a function of a `#[policy]` whose first argument is `&{U}`",
    note = "for a policy on `&User`, take the logged-in user as `user: Auth<User>` in the handler",
    note = "`Auth` alone is an `Identity`: use it with policies on `&Identity`"
)]
pub trait Ability<U>: Copy + Send + Sync + 'static {
    /// The records after the user: `()`, `&Post`, or a tuple of several.
    type Args<'a>: Send;
    #[doc(hidden)]
    fn check<'u, 'a: 'u>(self, user: Option<&'u U>, args: Self::Args<'a>) -> BoxFuture<'u, Result<Access>>;
}

/// `can` and `authorize` on whoever acts. Every `#[model]` and [`Identity`]
/// has them; for another type write `impl Authorizable for Team {}`.
pub trait Authorizable: Sized + Send + Sync {
    /// Whether the policy allows it. `Err` only when the check itself failed.
    fn can<'a, A: Ability<Self>>(&'a self, ability: A, args: A::Args<'a>) -> impl Future<Output = Result<bool>> + Send + 'a {
        let check = ability.check(Some(self), args);
        async move { Ok(check.await?.is_allowed()) }
    }
    /// Stop with the policy's error (`403` unless it says otherwise) when it
    /// is not allowed.
    fn authorize<'a, A: Ability<Self>>(&'a self, ability: A, args: A::Args<'a>) -> impl Future<Output = Result<()>> + Send + 'a {
        let check = ability.check(Some(self), args);
        async move { check.await?.into_result() }
    }
}

impl Authorizable for Identity {}

#[cfg(feature = "db")]
impl<M: chyabrung_db::Model> Authorizable for M {}

/// `can` and `authorize` where nobody may be logged in: on
/// `user: Option<Auth<User>>` and on `Request`. Guests are denied unless the
/// policy function takes `Option<&User>`.
pub trait AuthorizeVisitor<U: AuthUser> {
    #[doc(hidden)]
    fn access<'a, A: Ability<U>>(&'a self, ability: A, args: A::Args<'a>) -> BoxFuture<'a, Result<Access>>;

    /// Whether the policy allows it. `Err` only when the check itself failed.
    fn can<'a, A: Ability<U>>(&'a self, ability: A, args: A::Args<'a>) -> BoxFuture<'a, Result<bool>> {
        let check = self.access(ability, args);
        Box::pin(async move { Ok(check.await?.is_allowed()) })
    }
    /// Stop with the policy's error (`403` unless it says otherwise) when it
    /// is not allowed.
    fn authorize<'a, A: Ability<U>>(&'a self, ability: A, args: A::Args<'a>) -> BoxFuture<'a, Result<()>> {
        let check = self.access(ability, args);
        Box::pin(async move { check.await?.into_result() })
    }
}

impl<U: AuthUser> AuthorizeVisitor<U> for Option<Auth<U>> {
    fn access<'a, A: Ability<U>>(&'a self, ability: A, args: A::Args<'a>) -> BoxFuture<'a, Result<Access>> {
        ability.check(self.as_ref().map(|u| &u.0), args)
    }
}

impl<U: AuthUser> AuthorizeVisitor<U> for Request {
    fn access<'a, A: Ability<U>>(&'a self, ability: A, args: A::Args<'a>) -> BoxFuture<'a, Result<Access>> {
        check_as(self.extensions().get::<Identity>().cloned(), ability, args)
    }
}

/// Check an ability for the user behind `identity`.
#[doc(hidden)]
pub fn check_as<'a, U: AuthUser, A: Ability<U>>(identity: Option<Identity>, ability: A, args: A::Args<'a>) -> BoxFuture<'a, Result<Access>> {
    Box::pin(async move {
        let user = match &identity {
            Some(identity) => U::load(identity).await?,
            None => None,
        };
        ability.check(user.as_ref(), args).await
    })
}

/// `#[validate(authorize(PostPolicy::update, route("post")))]` on an input type.
#[doc(hidden)]
pub async fn authorize_input<'a, U: AuthUser, A: Ability<U>>(parts: &Parts, ability: A, args: A::Args<'a>) -> Result<()> {
    check_as(parts.extensions.get::<Identity>().cloned(), ability, args).await?.into_result()
}

/// The record a `post: Post` argument would get, for plain `route`.
#[doc(hidden)]
pub async fn route_argument<T: FromRequestParts>(parts: &mut Parts) -> Result<T> {
    T::from_request_parts(parts).await
}

/// The record of the URL parameter `name`, for `route("name")`.
#[cfg(feature = "db")]
#[doc(hidden)]
pub async fn route_record<M: chyabrung_db::Model>(parts: &Parts, name: &str) -> Result<M> {
    let raw = parts
        .extensions
        .get::<PathParams>()
        .and_then(|p| p.get(name))
        .ok_or_else(|| Error::internal(format!("this route has no `{{{name}}}` parameter, which `route(\"{name}\")` asks for")))?;
    match M::parse_key(raw) {
        Some(key) => M::find(key).await,
        None => Err(chyabrung_db::web::not_found(M::TABLE, raw)),
    }
}

/// What [`Auth`] can hold: the [`Identity`] itself, or a model found by the
/// identity's id (`Auth<User>`).
#[diagnostic::on_unimplemented(
    message = "`Auth<{Self}>` needs a model",
    label = "`{Self}` is not a `#[model]`",
    note = "use `Auth<User>` with your `#[model] pub struct User`, or plain `Auth` for the identity"
)]
pub trait AuthUser: Sized + Send + Sync + 'static {
    /// The user behind an identity, or `None` when the account is gone.
    fn load(identity: &Identity) -> impl Future<Output = Result<Option<Self>>> + Send;
}

impl AuthUser for Identity {
    async fn load(identity: &Identity) -> Result<Option<Self>> {
        Ok(Some(identity.clone()))
    }
}

#[cfg(feature = "db")]
impl<M: chyabrung_db::Model> AuthUser for M {
    async fn load(identity: &Identity) -> Result<Option<Self>> {
        let Some(key) = M::parse_key(&identity.id) else { return Ok(None) };
        match M::find(key).await {
            Ok(user) => Ok(Some(user)),
            Err(e) if e.status() == StatusCode::NOT_FOUND => Ok(None),
            Err(e) => Err(e),
        }
    }
}

//! Authentication middleware and route guards.
//!
//! ```
//! # use chyabrung_core::prelude::*;
//! # use chyabrung_auth::*;
//! let jwt = Jwt::new(b"0123456789abcdef0123456789abcdef".to_vec()).unwrap();
//! let app = App::bare().middleware(authenticate().jwt(jwt)).routes(|route| {
//!     route.prefix("/admin").middleware(require_role("admin")).group(|route| {
//!         route.get("/", || async { "admin" });
//!     });
//!     route.get("/posts/edit", || async { "edit" }).middleware(require_permission("posts.edit"));
//! });
//! ```

use crate::identity::{Identity, Roles, TokenGrant};
use crate::jwt::Jwt;
use crate::session::FromSession;
use chyabrung_core::extract::app_context;
use chyabrung_core::middleware::{Middleware, Next};
use chyabrung_core::{Error, IntoResponse, Redirect, Request, RequestExt, Response};
use futures_util::future::BoxFuture;
use std::sync::Arc;

/// Resolves the [`Identity`] from a `Bearer` JWT (and/or the session, which
/// the session middleware already handles). Never rejects; use guards for that.
#[derive(Clone, Default)]
pub struct Authenticate {
    jwt: Option<Jwt>,
    cookie: Option<String>,
    tokens: Option<TokenCheck>,
}

type TokenCheck = Arc<dyn Fn(String) -> BoxFuture<'static, Result<(Identity, TokenGrant), Error>> + Send + Sync>;

/// Create the [`Authenticate`] middleware.
pub fn authenticate() -> Authenticate {
    Authenticate::default()
}

impl Authenticate {
    /// Accept `Authorization: Bearer <jwt>`.
    pub fn jwt(mut self, jwt: Jwt) -> Self {
        self.jwt = Some(jwt);
        self
    }
    /// Also accept a JWT from a cookie with this name. A missing, expired or
    /// invalid cookie leaves the visitor logged out (no `401`).
    pub fn jwt_cookie(mut self, name: impl Into<String>) -> Self {
        self.cookie = Some(name.into());
        self
    }
    /// Accept API tokens users made themselves: `Authorization: Bearer chy_...`.
    /// `identity` turns your user into an [`Identity`]; the user is loaded for
    /// each request, so a changed role counts at once.
    ///
    /// ```ignore
    /// authenticate().jwt(jwt).api_tokens(User::identity)
    /// ```
    #[cfg(feature = "db")]
    pub fn api_tokens<U: chyabrung_db::Model>(mut self, identity: impl Fn(&U) -> Identity + Send + Sync + 'static) -> Self {
        let identity = Arc::new(identity);
        self.tokens = Some(Arc::new(move |token| {
            let identity = identity.clone();
            Box::pin(async move {
                let (user, grant) = crate::api_tokens::verify::<U>(&token).await?;
                let identity = identity(&user);
                // Found with the rows of this tenant only, so it is theirs.
                let theirs = identity.tenant.is_none() && (U::columns().contains(&"tenant_id") || own_database());
                Ok((if theirs { identity.in_this_tenant() } else { identity }, grant))
            })
        }));
        self
    }

    /// Whether this Bearer token is an API token and not a JWT.
    fn token_check(&self, bearer: &str) -> Option<TokenCheck> {
        let check = self.tokens.as_ref()?;
        (self.jwt.is_none() || bearer.starts_with(TOKEN_PREFIX)).then(|| check.clone())
    }
}

/// What every API token starts with. It tells them from JWTs.
pub(crate) const TOKEN_PREFIX: &str = "chy_";

#[cfg(feature = "db")]
fn own_database() -> bool {
    chyabrung_core::tenant::current().is_some_and(|t| t.own_database)
}

/// Give the identity its roles' permissions and show it to the views. An error
/// when it belongs to another tenant, also if `tenant_guard()` came first.
fn admit(req: &mut Request, token: Option<TokenGrant>) -> Result<(), Error> {
    if let Some(id) = req.extensions().get::<Identity>() {
        chyabrung_core::tenant::admit(id.tenant.as_deref())?;
    }
    let roles = app_context(req.extensions()).and_then(|c| c.state().get::<Roles>()).cloned();
    if let Some(id) = req.extensions_mut().get_mut::<Identity>() {
        if let Some(roles) = roles {
            roles.expand(id);
        }
        if let Some(token) = token {
            id.limit(token);
        }
    }
    if let Some(id) = req.extensions().get::<Identity>() {
        chyabrung_core::view::share("auth", id);
    }
    Ok(())
}

impl Middleware for Authenticate {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        let bearer = req
            .header("authorization")
            .and_then(|h| h.get(..7).filter(|p| p.eq_ignore_ascii_case("bearer ")).map(|_| &h[7..]))
            .map(|token| token.trim().to_owned());
        if let Some((token, check)) = bearer.as_ref().and_then(|t| Some((t.clone(), self.token_check(t)?))) {
            return Box::pin(async move {
                match check(token).await {
                    Ok((identity, grant)) => {
                        req.extensions_mut().insert(identity);
                        req.extensions_mut().remove::<FromSession>();
                        if let Err(e) = admit(&mut req, Some(grant)) {
                            return e.into_response();
                        }
                        next(req).await
                    }
                    Err(e) => e.into_response(),
                }
            });
        }
        if let Some(jwt) = &self.jwt {
            if let Some(token) = bearer {
                // A bad Bearer token is the client's mistake: tell it with a 401.
                match jwt.verify::<Identity>(&token) {
                    Ok(id) => {
                        req.extensions_mut().insert(id);
                        req.extensions_mut().remove::<FromSession>();
                    }
                    Err(e) => {
                        let res = e.into_response();
                        return Box::pin(async move { res });
                    }
                }
            } else if let Some(name) = &self.cookie {
                // An expired or bad cookie just means "not logged in", so the
                // visitor can still open public pages and the login page.
                let token = chyabrung_core::Cookies::from_headers(req.headers()).get(name).map(str::to_owned);
                if let Some(id) = token.and_then(|t| jwt.verify::<Identity>(t.trim()).ok()) {
                    req.extensions_mut().insert(id);
                    req.extensions_mut().remove::<FromSession>();
                }
            }
        }
        if let Err(e) = admit(&mut req, None) {
            let res = e.into_response();
            return Box::pin(async move { res });
        }
        next(req)
    }
}

type Check = Arc<dyn Fn(&Identity) -> Result<(), Error> + Send + Sync>;

/// A guard rejecting requests that fail a check (401 when unauthenticated).
#[derive(Clone)]
pub struct Guard {
    /// For `chy routes`: `require_role(admin)`.
    name: String,
    check: Check,
    login_redirect: Option<String>,
}

impl Guard {
    /// Redirect browsers (HTML requests) to a login page instead of `401`.
    pub fn redirect_to(mut self, path: impl Into<String>) -> Self {
        self.login_redirect = Some(path.into());
        self
    }
}

impl Middleware for Guard {
    fn name(&self) -> String {
        self.name.clone()
    }

    fn handle(&self, req: Request, next: Next) -> BoxFuture<'static, Response> {
        let outcome = match req.extensions().get::<Identity>() {
            None => Err(Error::unauthorized("Authentication required")),
            Some(id) => (self.check)(id),
        };
        match outcome {
            Ok(()) => next(req),
            Err(e) => {
                let res = match (&self.login_redirect, e.status().as_u16(), req.wants_html()) {
                    (Some(to), 401, true) => Redirect::to(to.clone()).into_response(),
                    _ => e.into_response(),
                };
                Box::pin(async move { res })
            }
        }
    }
}

/// Require an authenticated identity.
pub fn require_auth() -> Guard {
    Guard { name: "require_auth".into(), check: Arc::new(|_| Ok(())), login_redirect: None }
}

/// Require a user who logged in themselves, not with an API token. For pages
/// and routes that change the account, like the ones that make API tokens.
pub fn require_login() -> Guard {
    Guard {
        name: "require_login".into(),
        check: Arc::new(|id| if id.token.is_none() { Ok(()) } else { Err(Error::forbidden("Log in to do this; an API token is not enough")) }),
        login_redirect: None,
    }
}

/// Require a role.
pub fn require_role(role: &str) -> Guard {
    let role = role.to_string();
    Guard {
        name: format!("require_role({role})"),
        check: Arc::new(move |id| {
            if id.has_role(&role) {
                Ok(())
            } else {
                Err(Error::forbidden(format!("This action requires the `{role}` role")))
            }
        }),
        login_redirect: None,
    }
}

/// Require any of several roles.
pub fn require_any_role(roles: &[&str]) -> Guard {
    let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
    Guard {
        name: format!("require_any_role({})", roles.join(" or ")),
        check: Arc::new(move |id| {
            if roles.iter().any(|r| id.has_role(r)) {
                Ok(())
            } else {
                Err(Error::forbidden(format!("This action requires one of the roles: {}", roles.join(", "))))
            }
        }),
        login_redirect: None,
    }
}

/// Require a permission.
pub fn require_permission(permission: &str) -> Guard {
    let p = permission.to_string();
    Guard { name: format!("require_permission({p})"), check: Arc::new(move |id| id.require_permission(&p)), login_redirect: None }
}

/// Custom guard.
pub fn guard(f: impl Fn(&Identity) -> Result<(), Error> + Send + Sync + 'static) -> Guard {
    Guard { name: "guard".into(), check: Arc::new(f), login_redirect: None }
}

/// Only allow unauthenticated visitors (e.g. the login page); others are redirected.
pub fn guest_only(redirect: &str) -> impl Middleware {
    let to = redirect.to_string();
    move |req: Request, next: Next| {
        let to = to.clone();
        async move {
            if req.extensions().get::<Identity>().is_some() {
                Redirect::to(to).into_response()
            } else {
                next(req).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_say_what_they_ask() {
        let names = [require_auth(), require_login(), require_role("admin"), require_any_role(&["a", "b"]), require_permission("edit")].map(|g| g.name());
        assert_eq!(names, ["require_auth", "require_login", "require_role(admin)", "require_any_role(a or b)", "require_permission(edit)"]);
    }
}

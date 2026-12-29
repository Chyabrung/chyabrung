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

use crate::identity::{Identity, Roles};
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
}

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
}

impl Middleware for Authenticate {
    fn handle(&self, mut req: Request, next: Next) -> BoxFuture<'static, Response> {
        if let Some(jwt) = &self.jwt {
            let bearer = req
                .header("authorization")
                .and_then(|h| h.get(..7).filter(|p| p.eq_ignore_ascii_case("bearer ")).map(|_| &h[7..]))
                .map(str::to_owned);
            if let Some(token) = bearer {
                // A bad Bearer token is the client's mistake: tell it with a 401.
                match jwt.verify::<Identity>(token.trim()) {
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
        let roles = app_context(req.extensions()).and_then(|c| c.state().get::<Roles>()).cloned();
        if let (Some(roles), Some(id)) = (roles, req.extensions_mut().get_mut::<Identity>()) {
            roles.expand(id);
        }
        if let Some(id) = req.extensions().get::<Identity>() {
            chyabrung_core::view::share("auth", id);
        }
        next(req)
    }
}

type Check = Arc<dyn Fn(&Identity) -> Result<(), Error> + Send + Sync>;

/// A guard rejecting requests that fail a check (401 when unauthenticated).
#[derive(Clone)]
pub struct Guard {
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
    Guard { check: Arc::new(|_| Ok(())), login_redirect: None }
}

/// Require a role.
pub fn require_role(role: &str) -> Guard {
    let role = role.to_string();
    Guard {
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
    Guard { check: Arc::new(move |id| id.require_permission(&p)), login_redirect: None }
}

/// Custom guard.
pub fn guard(f: impl Fn(&Identity) -> Result<(), Error> + Send + Sync + 'static) -> Guard {
    Guard { check: Arc::new(f), login_redirect: None }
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

//! The authenticated identity, the `Auth` extractor, roles and permissions.

use crate::policy::AuthUser;
use chyabrung_core::tenant;
use chyabrung_core::{Error, FromRequestParts, Result};
use http::request::Parts;
use serde::{Deserialize, Serialize};

/// Who is making the request: an id plus roles, permissions and extra claims.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Identity {
    /// User id (as a string).
    pub id: String,
    /// Display name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Role names.
    #[serde(default)]
    pub roles: Vec<String>,
    /// Permission names, supporting wildcards like `posts.*` or `*`.
    #[serde(default)]
    pub permissions: Vec<String>,
    /// The slug of the tenant, for multi-tenant apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant: Option<String>,
    /// Any extra data.
    #[serde(default, skip_serializing_if = "serde_json::Value::is_null")]
    pub extra: serde_json::Value,
    /// The API token of this request, or `None` when the user logged in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<TokenGrant>,
    /// The login an access token belongs to (the id of a [`Device`](crate::Device)),
    /// or `None` for a session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
}

/// What the API token of a request allows. See `ApiToken`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenGrant {
    /// The id of the token.
    pub id: i64,
    /// The only permissions it has, or `None` for everything its owner may do.
    pub permissions: Option<Vec<String>>,
}

impl Identity {
    /// A new identity.
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), ..Default::default() }
    }
    /// Set the name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
    /// Add a role.
    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        self.roles.push(role.into());
        self
    }
    /// Add a permission.
    pub fn with_permission(mut self, p: impl Into<String>) -> Self {
        self.permissions.push(p.into());
        self
    }
    /// Say that this user belongs to the tenant of this request. Call it where
    /// you make the identity of a user whose table has a `tenant_id`:
    /// `Identity::new(self.id.to_string()).in_this_tenant()`. Outside a tenant
    /// it changes nothing.
    pub fn in_this_tenant(mut self) -> Self {
        if let Some(tenant) = tenant::current() {
            self.tenant = Some(tenant.slug);
        }
        self
    }
    /// The identity to log in with. A tenant with its own database has its own
    /// users, so there the tenant is known.
    pub(crate) fn placed(mut self) -> Result<Self> {
        if self.tenant.is_none() {
            match tenant::current() {
                Some(tenant) if tenant.own_database => self.tenant = Some(tenant.slug),
                Some(_) if tenant::is_protected() => {
                    return Err(Error::internal(
                        "This login has no tenant, so `tenant_guard()` would refuse it. Give the `users` table a `tenant_id`, and add `.in_this_tenant()` to the identity in src/models/user.rs",
                    ))
                }
                _ => {}
            }
        }
        Ok(self)
    }
    /// Set the tenant.
    pub fn with_tenant(mut self, t: impl Into<String>) -> Self {
        self.tenant = Some(t.into());
        self
    }
    /// Whether the identity has a role.
    pub fn has_role(&self, role: &str) -> bool {
        self.roles.iter().any(|r| r == role)
    }
    /// Whether the identity has any of the roles.
    pub fn has_any_role(&self, roles: &[&str]) -> bool {
        roles.iter().any(|r| self.has_role(r))
    }
    /// Whether the identity holds a permission (wildcards: `*`, `posts.*`).
    /// Roles can grant permissions through a [`Roles`] registry.
    pub fn has_permission(&self, permission: &str) -> bool {
        let held = |all: &[String]| all.iter().any(|p| permission_matches(p, permission));
        held(&self.permissions) && self.token.as_ref().and_then(|t| t.permissions.as_deref()).is_none_or(held)
    }

    /// Mark the request as made with an API token. One limited to some
    /// permissions loses its owner's roles, so `require_role` refuses it.
    pub(crate) fn limit(&mut self, token: TokenGrant) {
        if token.permissions.is_some() {
            self.roles.clear();
        }
        self.token = Some(token);
    }
    /// Return `403` unless the identity holds the permission.
    pub fn require_permission(&self, permission: &str) -> Result<()> {
        if self.has_permission(permission) {
            Ok(())
        } else {
            Err(Error::forbidden(format!("Missing permission `{permission}`")))
        }
    }
}

/// Whether a granted permission pattern covers a required one.
pub fn permission_matches(granted: &str, required: &str) -> bool {
    if granted == "*" || granted == required {
        return true;
    }
    match granted.strip_suffix(".*") {
        Some(prefix) => required.starts_with(prefix) && required[prefix.len()..].starts_with('.'),
        None => false,
    }
}

/// A role → permissions registry. Register with `App::state(roles)`; the
/// [`authenticate`](crate::authenticate) middleware expands role permissions
/// into each identity.
///
/// ```
/// # use chyabrung_auth::Roles;
/// let roles = Roles::new()
///     .role("admin", &["*"])
///     .role("editor", &["posts.*", "comments.moderate"]);
/// ```
#[derive(Debug, Clone, Default)]
pub struct Roles {
    map: std::collections::HashMap<String, Vec<String>>,
}

impl Roles {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }
    /// Define a role.
    pub fn role(mut self, name: &str, permissions: &[&str]) -> Self {
        self.map.insert(name.to_string(), permissions.iter().map(|p| p.to_string()).collect());
        self
    }
    /// Permissions of a role.
    pub fn permissions_of(&self, role: &str) -> &[String] {
        self.map.get(role).map(Vec::as_slice).unwrap_or(&[])
    }
    /// Add role permissions to an identity.
    pub fn expand(&self, id: &mut Identity) {
        for r in id.roles.clone() {
            for p in self.permissions_of(&r) {
                if !id.permissions.contains(p) {
                    id.permissions.push(p.clone());
                }
            }
        }
    }
}

/// Extractor for the logged-in user; responds `401` when there is none.
/// `Auth` is the [`Identity`]; `Auth<User>` loads your model by its id.
///
/// ```
/// # use chyabrung_core::prelude::*;
/// # use chyabrung_auth::Auth;
/// async fn me(user: Auth) -> String { format!("hello {}", user.id) }
/// ```
#[derive(Debug, Clone)]
pub struct Auth<U = Identity>(pub U);

impl<U> std::ops::Deref for Auth<U> {
    type Target = U;
    fn deref(&self) -> &U {
        &self.0
    }
}

/// A request rule: the logged-in user has `role`. Use it to let admins
/// through maintenance mode:
///
/// ```ignore
/// App::new()
///     .middleware(authenticate().jwt(jwt))
///     .maintenance(Maintenance::new().allow(has_role("admin")));
/// ```
pub fn has_role(role: impl Into<String>) -> impl Fn(&chyabrung_core::Request) -> bool + Send + Sync + 'static {
    let role = role.into();
    move |req| req.extensions().get::<Identity>().is_some_and(|id| id.has_role(&role))
}

/// A request rule: the logged-in user has `permission` (wildcards allowed).
pub fn has_permission(permission: impl Into<String>) -> impl Fn(&chyabrung_core::Request) -> bool + Send + Sync + 'static {
    let permission = permission.into();
    move |req| req.extensions().get::<Identity>().is_some_and(|id| id.has_permission(&permission))
}

/// `user: Auth` marks the route as "login required" in the API docs.
impl<U> chyabrung_core::openapi::DescribeArg for Auth<U> {
    fn describe_arg(doc: chyabrung_core::openapi::RouteDoc, _method: &str) -> chyabrung_core::openapi::RouteDoc {
        doc.auth()
    }
}

impl<U: AuthUser> FromRequestParts for Auth<U> {
    async fn from_request_parts(parts: &mut Parts) -> Result<Self> {
        let user = match parts.extensions.get::<Identity>() {
            Some(identity) => U::load(identity).await?,
            None => None,
        };
        user.map(Auth).ok_or_else(|| Error::unauthorized("Authentication required"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards() {
        assert!(permission_matches("*", "anything"));
        assert!(permission_matches("posts.*", "posts.edit"));
        assert!(!permission_matches("posts.*", "postsx.edit"));
        assert!(!permission_matches("posts.edit", "posts.delete"));
    }

    #[test]
    fn roles_expand() {
        let roles = Roles::new().role("editor", &["posts.*"]);
        let mut id = Identity::new("1").with_role("editor");
        roles.expand(&mut id);
        assert!(id.has_permission("posts.publish"));
        assert!(id.require_permission("users.delete").is_err());
        id.token = Some(TokenGrant { id: 1, permissions: Some(vec!["*.x".into(), "posts.read".into(), "users.*".into()]) });
        assert!(id.has_permission("posts.read"));
        assert!(!id.has_permission("posts.publish"), "the token does not allow it");
        assert!(!id.has_permission("users.delete"), "the user may not do it");
    }
}

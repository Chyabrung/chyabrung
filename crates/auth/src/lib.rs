//! # chyabrung-auth
//!
//! Authentication and security for Chyabrung:
//!
//! - [`password`]: Argon2id hashing
//! - [`Jwt`]: HS256 tokens
//! - [`sessions`]: cookie-based sessions with flash data
//! - [`Identity`] / [`Auth`]: the authenticated user and its extractor
//! - [`authenticate`], [`require_auth`], [`require_role`], [`require_permission`]: middleware and guards
//! - [`Roles`]: role → permission mapping with wildcards
//! - [`policy`]: who may do what with a record (`#[policy]`)
//! - [`totp`]: codes from authenticator apps
//! - [`csrf()`]: CSRF protection
//! - [`OAuth`]: Google / GitHub login

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub mod crypto;
pub mod csrf;
pub mod guard;
pub mod identity;
pub mod jwt;
pub mod oauth;
pub mod password;
pub mod policy;
pub mod session;
pub mod totp;

pub use crypto::{random_token, Key};
pub use csrf::{csrf, Csrf, CsrfToken};
pub use guard::{authenticate, guard, guest_only, require_any_role, require_auth, require_permission, require_role, Authenticate, Guard};
pub use identity::{has_permission, has_role, Auth, Identity, Roles};
pub use jwt::Jwt;
pub use oauth::{OAuth, OAuthCallback, OAuthToken, OAuthUser};
pub use policy::{Access, Authorizable, AuthorizeVisitor};
pub use session::{sessions, CookieStore, MemoryStore, Session, SessionMiddleware, SessionStore};

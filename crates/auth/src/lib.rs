//! # chyabrung-auth
//!
//! Authentication and security for Chyabrung:
//!
//! - [`password`]: Argon2id hashing
//! - [`Jwt`]: HS256 tokens
//! - `ApiToken`: named tokens users make and revoke themselves (with a database)
//! - `Tokens`: login with an access and a refresh token, for mobile apps (with a database)
//! - [`sessions`]: cookie-based sessions with flash data
//! - [`Device`]: where a user is logged in
//! - [`Identity`] / [`Auth`]: the authenticated user and its extractor
//! - [`authenticate`], [`require_auth`], [`require_role`], [`require_permission`]: middleware and guards
//! - [`Roles`]: role → permission mapping with wildcards
//! - [`policy`]: who may do what with a record (`#[policy]`)
//! - [`totp`]: codes from authenticator apps
//! - `Passkey`: login with a fingerprint or face (feature `passkeys`)
//! - [`csrf()`]: CSRF protection
//! - [`OAuth`]: Google / GitHub login

#![warn(missing_docs)]
#![forbid(unsafe_code)]

#[cfg(feature = "db")]
pub mod api_tokens;
pub mod crypto;
pub mod csrf;
pub mod device;
pub mod guard;
pub mod identity;
pub mod jwt;
pub mod oauth;
#[cfg(feature = "passkeys")]
pub mod passkeys;
pub mod password;
pub mod policy;
pub mod session;
#[cfg(feature = "db")]
pub mod session_table;
#[cfg(feature = "db")]
pub mod tokens;
pub mod totp;

#[cfg(feature = "db")]
pub use api_tokens::ApiToken;
pub use crypto::{random_token, Key};
pub use csrf::{csrf, Csrf, CsrfToken};
pub use device::Device;
pub use guard::{authenticate, guard, guest_only, require_any_role, require_auth, require_login, require_permission, require_role, Authenticate, Guard};
pub use identity::{has_permission, has_role, Auth, Identity, Roles, TokenGrant};
pub use jwt::Jwt;
pub use oauth::{OAuth, OAuthCallback, OAuthToken, OAuthUser};
#[cfg(feature = "passkeys")]
pub use passkeys::Passkey;
pub use policy::{Access, Authorizable, AuthorizeVisitor};
#[cfg(feature = "db")]
pub use session_table::{database_sessions, DatabaseStore};
pub use session::{sessions, CookieStore, MemoryStore, Session, SessionMiddleware, SessionStore};
#[cfg(feature = "db")]
pub use tokens::{TokenPair, Tokens};

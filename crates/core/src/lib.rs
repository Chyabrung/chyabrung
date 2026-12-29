//! # chyabrung-core
//!
//! The lean core of the [Chyabrung](https://github.com/Chyabrung/chyabrung)
//! web framework: an HTTP/1.1 + HTTP/2 server on Tokio and Hyper, a fast
//! `matchit` router, typed extractors, `next(req)` middleware, configuration
//! and structured logging.
//!
//! Most applications should depend on the `chyabrung` crate and use its
//! prelude; this crate is re-exported there.

#![warn(missing_docs)]
#![forbid(unsafe_code)]

pub mod app;
pub mod body;
pub mod clock;
pub mod config;
pub mod debug;
pub mod dev_page;
pub mod date;
pub mod duration;
pub mod error;
pub mod extract;
pub mod form;
pub mod handler;
pub mod logging;
pub mod maintenance;
pub mod middleware;
#[doc(hidden)]
pub mod navigation;
pub mod openapi;
pub mod request;
pub mod response;
pub mod route;
pub mod router;
#[doc(hidden)]
pub mod rust_script;
pub mod sse;
pub mod ssg;
pub mod static_files;
pub mod task;
pub mod validation;
pub mod view;
pub mod welcome;
pub mod ws;

pub use app::{serve, shutdown_signal, App, AppService};
pub use body::{Body, BoxError};
pub use config::{Config, Environment};
pub use error::{Error, ErrorReport, Result};
pub use extract::{
    Cookie, Cookies, Extension, Field, Form, FromRequest, FromRequestParts, Headers, Multipart, Path, Query,
    RawQuery, SameSite, State, StateMap,
};
pub use form::{CsrfToken, FormState};
pub use handler::{Documented, Endpoint, Handler};
pub use middleware::{Middleware, Next};
pub use openapi::{OpenApi, RouteDoc, ToSchema};
pub use request::{ConnectInfo, MatchedPath, PathParams, Request, RequestExt};
pub use response::{Created, Html, IntoResponse, IntoResponseParts, Json, JsonResponse, NoContent, Redirect, Response, ResponseExt};
pub use route::{Group, ResourceOptions, ResourceRoutes, Route, RouteOptions};
pub use router::{RouteInfo, Router, UrlFor};
pub use validation::{Validate, ValidationErrors};
pub use view::{view, View, Views};
pub use welcome::welcome;

/// Re-exports of the crates Chyabrung builds on.
pub mod reexports {
    pub use bytes;
    pub use futures_util;
    pub use http;
    pub use hyper;
    pub use serde;
    pub use serde_json;
    pub use tokio;
    pub use tracing;
}

/// Everything you need for typical handlers and apps.
pub mod prelude {
    pub use crate::app::App;
    pub use crate::config::Config;
    pub use crate::duration::DurationExt;
    pub use crate::error::{Error, Result};
    pub use crate::extract::{
        Cookie, Cookies, Extension, Form, Headers, Multipart, Path, Query, SameSite, State,
    };
    pub use crate::middleware::{
        compression, cors, logger, rate_limit, request_id, secure_headers, timeout, Middleware, Next,
    };
    pub use crate::openapi::OpenApi;
    pub use crate::request::{Request, RequestExt};
    pub use crate::response::{Created, Html, IntoResponse, Json, NoContent, Redirect, Response, ResponseExt};
    pub use crate::route::Route;
    pub use crate::router::UrlFor;
    pub use crate::sse::{Event, Sse};
    pub use crate::validation::Validate;
    pub use crate::view::{view, View, Views};
    pub use crate::data;
    pub use crate::welcome::welcome;
    pub use crate::ws::{WebSocket, WebSocketUpgrade};
    pub use http::{Method, StatusCode};
    pub use serde::{Deserialize, Serialize};
}

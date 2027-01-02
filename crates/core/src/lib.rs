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
#[doc(hidden)]
pub mod check;
#[cfg(feature = "http-client")]
pub mod client;
pub mod clock;
pub mod config;
pub mod debug;
pub mod dev_page;
pub mod duration;
pub mod error;
pub mod extract;
pub mod form;
#[cfg(feature = "graphql")]
mod graphql;
pub mod handler;
pub mod health;
pub mod logging;
pub mod maintenance;
pub mod middleware;
#[doc(hidden)]
pub mod navigation;
pub mod number;
pub mod openapi;
pub mod optimize;
#[doc(hidden)]
pub mod performance;
pub mod plugin;
mod proxy;
pub mod rate_limit;
pub mod request;
pub mod response;
pub mod route;
mod route_rules;
pub mod router;
#[doc(hidden)]
pub mod react;
pub mod rust_script;
pub mod sse;
pub mod ssg;
pub mod static_files;
#[cfg(feature = "images")]
mod images;
pub mod lang;
pub mod live;
pub mod seo;
pub mod str;
pub mod task;
#[doc(hidden)]
pub mod tenant;
#[doc(hidden)]
pub mod test_run;
pub mod time;
pub mod validation;
pub mod view;
pub mod welcome;
mod write_timeout;

pub use app::{serve, shutdown_signal, App, AppService};
pub use body::{Body, BoxError};
pub use config::{Config, Environment};
pub use error::{Error, ErrorReport, Result};
pub use extract::{
    Cookie, Cookies, Extension, Field, Form, FromRequest, FromRequestParts, Headers, Multipart, Path, Query,
    RawQuery, SameSite, State, StateMap, UploadedFile,
};
pub use form::{CsrfToken, FormState};
pub use handler::{Documented, Endpoint, Handler};
pub use middleware::{Middleware, Next};
#[doc(hidden)]
pub use proxy::visitor_ip;
pub use openapi::{OpenApi, RouteDoc, ToSchema};
pub use plugin::Plugin;
pub use request::{ConnectInfo, MatchedPath, PathParams, Request, RequestExt};
pub use response::{Created, Html, IntoResponse, IntoResponseParts, Json, JsonResponse, NoContent, Redirect, Response, ResponseExt};
pub use route::{Group, ResourceOptions, ResourceRoutes, Route, RouteOptions};
pub use route_rules::ApiVersion;
pub use router::{RouteInfo, Router, UrlFor};
pub use time::{now, today};
pub use validation::{Validate, ValidationErrors};
pub use view::{view, View, Views};
pub use welcome::welcome;

/// The version of Chyabrung the app runs on.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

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
    #[cfg(feature = "http-client")]
    pub use crate::client;
    pub use crate::app::App;
    pub use crate::config::Config;
    pub use crate::duration::{DurationExt, DurationParts};
    pub use crate::error::{Error, Result};
    pub use crate::lang;
    pub use crate::live;
    pub use crate::seo::{self, absolute_url, Sitemap};
    pub use crate::extract::{
        Cookie, Cookies, Extension, Form, Headers, Multipart, Path, Query, SameSite, State, UploadedFile,
    };
    pub use crate::middleware::{
        cors, logger, request_id, secure_headers, timeout, Middleware, Next,
    };
    pub use crate::number::Num;
    pub use crate::plugin::Plugin;
    pub use crate::openapi::OpenApi;
    pub use crate::request::{Request, RequestExt};
    pub use crate::response::{Created, Html, IntoResponse, Json, NoContent, Redirect, Response, ResponseExt};
    pub use crate::route::Route;
    pub use crate::route_rules::ApiVersion;
    pub use crate::router::UrlFor;
    pub use crate::sse::{Event, Sse};
    pub use crate::str::Str;
    pub use crate::time::{civil, now, today, BsDate, Date, Timestamp, ZonedDateTime};
    pub use crate::validation::Validate;
    pub use crate::view::{view, View, Views};
    pub use crate::data;
    pub use crate::t;
    pub use crate::welcome::welcome;
    pub use http::{Method, StatusCode};
    pub use serde::{Deserialize, Serialize};
}

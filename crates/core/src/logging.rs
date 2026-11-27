//! Structured logging and tracing setup.
//!
//! [`init`] installs a `tracing` subscriber: human-friendly output in
//! development, JSON lines in production. The filter is read from
//! `RUST_LOG` (default `info`). Calling it more than once is harmless.

use tracing_subscriber::{fmt, EnvFilter};

/// Install the default subscriber (idempotent).
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    if crate::config::is_production() {
        let _ = fmt().json().with_env_filter(filter).with_current_span(true).try_init();
    } else {
        let _ = fmt().compact().with_env_filter(filter).with_target(false).try_init();
    }
}

pub use tracing::{debug, error, info, instrument, trace, warn};

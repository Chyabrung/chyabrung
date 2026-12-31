//! Structured logging and tracing setup.
//!
//! [`init`] installs a `tracing` subscriber: human-friendly output in
//! development, JSON lines in production. The filter is read from
//! `RUST_LOG` (default `info`). Calling it more than once is harmless.
//!
//! While the server runs, lines are written together by a thread of their own,
//! so requests do not wait for the output. Errors are written at once.

use std::io::Write;
use std::sync::{Condvar, Mutex, MutexGuard, Once};
use std::time::Duration;
use tracing::{Level, Metadata};
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::{fmt, EnvFilter};

/// Install the default subscriber (idempotent).
pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    if crate::config::is_production() {
        // `spans` has the current span too, as its last entry.
        let _ = fmt().json().with_env_filter(filter).with_current_span(false).with_writer(Output).try_init();
    } else {
        let _ = fmt().compact().with_env_filter(filter).with_target(false).with_writer(Output).try_init();
    }
}

pub use tracing::{debug, error, info, instrument, trace, warn};

/// How long lines wait for more, to be written together.
const TOGETHER: Duration = Duration::from_millis(5);
/// With more bytes waiting than this, requests wait for the output again.
const MAX_WAITING: usize = 1024 * 1024;

struct Waiting {
    lines: Vec<u8>,
    /// How many servers run. Without one, every line is written at once: a
    /// command may end the process right after it.
    servers: usize,
}

static WAITING: Mutex<Waiting> = Mutex::new(Waiting { lines: Vec::new(), servers: 0 });
static ADDED: Condvar = Condvar::new();
/// Held while writing, so that lines stay in order.
static WRITING: Mutex<()> = Mutex::new(());

fn waiting() -> MutexGuard<'static, Waiting> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner())
}

/// Write the lines that wait.
pub(crate) fn flush() {
    let _writing = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let lines = std::mem::take(&mut waiting().lines);
    if !lines.is_empty() {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&lines).and_then(|()| out.flush());
    }
}

fn write_together() {
    loop {
        let mut now = waiting();
        while now.lines.is_empty() {
            now = ADDED.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        drop(now);
        std::thread::sleep(TOGETHER);
        flush();
    }
}

/// Lets a thread write the log until it is dropped.
pub(crate) struct Background;

impl Background {
    pub(crate) fn start() -> Self {
        static THREAD: Once = Once::new();
        THREAD.call_once(|| {
            std::thread::spawn(write_together);
        });
        waiting().servers += 1;
        Self
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        waiting().servers -= 1;
        flush();
    }
}

struct Output;

struct Line {
    at_once: bool,
}

impl<'a> MakeWriter<'a> for Output {
    type Writer = Line;

    fn make_writer(&'a self) -> Line {
        Line { at_once: false }
    }

    fn make_writer_for(&'a self, meta: &Metadata<'_>) -> Line {
        Line { at_once: *meta.level() == Level::ERROR }
    }
}

impl Write for Line {
    fn write(&mut self, line: &[u8]) -> std::io::Result<usize> {
        let mut now = waiting();
        let first = now.lines.is_empty();
        now.lines.extend_from_slice(line);
        let at_once = self.at_once || now.servers == 0 || now.lines.len() > MAX_WAITING;
        drop(now);
        if at_once {
            flush();
        } else if first {
            ADDED.notify_one();
        }
        Ok(line.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

//! Level-and-target log macros built on `eprintln!`. Set `AXIOM_LOG` to
//! `error`, `warn`, `info` (default) or `debug` to change the global level.
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 1,
    Warn,
    Info,
    Debug,
}

static FILTER: OnceLock<Level> = OnceLock::new();

fn max_level() -> Level {
    *FILTER.get_or_init(|| match std::env::var("AXIOM_LOG").ok().as_deref() {
        Some("error") => Level::Error,
        Some("warn") => Level::Warn,
        Some("debug") => Level::Debug,
        _ => Level::Info,
    })
}

/// Name of the active global level.
pub fn max_level_name() -> &'static str {
    match max_level() {
        Level::Error => "error",
        Level::Warn => "warn",
        Level::Info => "info",
        Level::Debug => "debug",
    }
}

pub fn enabled(level: Level, _target: &str) -> bool {
    level <= max_level()
}

pub fn emit(level: Level, target: &str, args: core::fmt::Arguments) {
    if enabled(level, target) {
        eprintln!("[{target}] {args}");
        if let Ok(mut ring) = CAPTURE.lock() {
            if ring.len() >= CAPTURE_CAP {
                ring.remove(0);
            }
            ring.push(format!("[{target}] {args}"));
        }
    }
}

/// Capacity of the capture ring.
pub const CAPTURE_CAP: usize = 256;

static CAPTURE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Copy of the last 256 emitted lines, oldest first.
pub fn captured() -> Vec<String> {
    CAPTURE.lock().map(|r| r.clone()).unwrap_or_default()
}

#[macro_export]
macro_rules! log_error {
    ($target:expr, $($arg:tt)*) => { $crate::logging::emit($crate::logging::Level::Error, $target, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_warn {
    ($target:expr, $($arg:tt)*) => { $crate::logging::emit($crate::logging::Level::Warn, $target, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_info {
    ($target:expr, $($arg:tt)*) => { $crate::logging::emit($crate::logging::Level::Info, $target, format_args!($($arg)*)) };
}
#[macro_export]
macro_rules! log_debug {
    ($target:expr, $($arg:tt)*) => { $crate::logging::emit($crate::logging::Level::Debug, $target, format_args!($($arg)*)) };
}

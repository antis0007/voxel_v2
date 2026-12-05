//! Shared lobby server rate-limit, idle-timeout and direct-endpoint policy decisions.

use std::time::{Duration, Instant};

pub const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// Browse requests per connection per second. A browse is a full pass over the directory.
pub const BROWSES_PER_SECOND: u32 = 8;
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Fixed one-second window. Simple, and enough to stop a single connection from flooding queries.
pub struct BrowseBudget {
    window_start: Instant,
    used: u32,
}

impl BrowseBudget {
    pub fn new(now: Instant) -> Self {
        Self { window_start: now, used: 0 }
    }

    pub fn allow(&mut self, now: Instant) -> bool {
        if now.duration_since(self.window_start) >= Duration::from_secs(1) {
            self.window_start = now;
            self.used = 0;
        }
        if self.used >= BROWSES_PER_SECOND {
            return false;
        }
        self.used += 1;
        true
    }
}

/// Returns true once the elapsed time since the last useful client message reaches `IDLE_TIMEOUT`.
pub fn idle_expired(elapsed: Duration) -> bool {
    elapsed >= IDLE_TIMEOUT
}

/// How the lobby treats a host's self-declared direct endpoint. `Trust` is the old behaviour.
/// Chosen by the `LOBBY_ENDPOINT_POLICY` environment variable: `probe` or `relay-only`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EndpointPolicy {
    #[default]
    Trust,
    /// List the direct endpoint only after the lobby can connect back to it.
    Probe,
    /// Ignore the direct endpoint so joiners never receive the host address.
    RelayOnly,
}

impl EndpointPolicy {
    pub fn from_env() -> Self {
        match std::env::var("LOBBY_ENDPOINT_POLICY").as_deref() {
            Ok("probe") => Self::Probe,
            Ok("relay-only") => Self::RelayOnly,
            _ => Self::Trust,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Trust => "trust",
            Self::Probe => "probe",
            Self::RelayOnly => "relay-only",
        }
    }
}

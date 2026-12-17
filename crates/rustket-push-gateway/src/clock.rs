//! Clocks, injectable for tests: wall-clock seconds (the JWT's `iat`/`exp`) and
//! monotonic seconds (lifetimes, pauses, cache expiry, report intervals).

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub trait Clock: Send + Sync {
    /// Seconds since the Unix epoch.
    fn now(&self) -> u64;
    /// Seconds on a clock that never goes back.
    fn mono(&self) -> u64;
}

/// The system clocks.
#[derive(Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    fn mono(&self) -> u64 {
        static START: OnceLock<Instant> = OnceLock::new();
        START.get_or_init(Instant::now).elapsed().as_secs()
    }
}

/// Clocks that move only when told to.
#[derive(Debug)]
pub struct ManualClock {
    wall: AtomicU64,
    mono: AtomicU64,
}

impl ManualClock {
    pub fn new(start: u64) -> Self {
        Self {
            wall: AtomicU64::new(start),
            mono: AtomicU64::new(0),
        }
    }

    /// Moves both clocks forward.
    pub fn advance(&self, secs: u64) {
        self.wall.fetch_add(secs, Ordering::SeqCst);
        self.mono.fetch_add(secs, Ordering::SeqCst);
    }

    /// Sets the wall clock only (a clock step, forward or back).
    pub fn set_wall(&self, secs: u64) {
        self.wall.store(secs, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> u64 {
        self.wall.load(Ordering::SeqCst)
    }

    fn mono(&self) -> u64 {
        self.mono.load(Ordering::SeqCst)
    }
}

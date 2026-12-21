//! Transaction timer values (RFC 3261 section 17.1.2.2, Table 4).
//!
//! Timer E starts at `t1` and doubles up to `t2`; Timer F is `64 * t1`; Timer K is `t4` on
//! unreliable transports and zero on reliable ones.

use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timers {
    pub t1: Duration,
    pub t2: Duration,
    pub t4: Duration,
}

impl Default for Timers {
    /// T1 500 ms, T2 4 s, T4 5 s (Table 4).
    fn default() -> Self {
        Timers {
            t1: Duration::from_millis(500),
            t2: Duration::from_secs(4),
            t4: Duration::from_secs(5),
        }
    }
}

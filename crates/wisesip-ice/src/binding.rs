//! One Binding request to a STUN server over UDP: when to send it (again), and its answer.

use crate::stun::{BINDING, attr};
use crate::{Builder, Class, Message, TransactionId};
use std::{
    fmt,
    net::SocketAddr,
    time::{Duration, Instant},
};

/// When a request without an answer is sent again and given up (RFC 8489 section 6.2.1). The
/// default takes 39.5 seconds to give up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// The wait after the first request; it doubles after each one.
    pub first_wait: Duration,
    /// How many times the request is sent in all.
    pub requests: u32,
    /// The wait after the last one, as a multiple of the first wait.
    pub last_wait: u32,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            first_wait: Duration::from_millis(500),
            requests: 7,
            last_wait: 16,
        }
    }
}

impl Timing {
    /// Over a stream, which loses nothing: once, with as long for the answer (section 6.2.2).
    pub const fn reliable() -> Timing {
        Timing {
            first_wait: Duration::from_millis(500),
            requests: 1,
            last_wait: 79,
        }
    }
}

/// What to do now.
#[derive(Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// Send this to the server, and ask again at once.
    Send(&'a [u8]),
    /// Nothing before this time, unless a datagram arrives.
    Wait(Instant),
    /// No answer came.
    TimedOut,
}

/// The server answered, but without our address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    /// The reason is the server's own words: escape them before showing them.
    Refused { code: u16, reason: String },
    /// The answer has no address or error code that we can read, or asks for something that we
    /// do not understand.
    Unusable,
}

impl fmt::Display for BindingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindingError::Refused { code, reason } => {
                write!(f, "the STUN server refused with {code} {reason:?}")
            }
            BindingError::Unusable => f.write_str("the STUN server's answer has no usable address"),
        }
    }
}

impl std::error::Error for BindingError {}

/// The attributes that an answer may carry without spoiling it. The two numbers are SOURCE-ADDRESS
/// and CHANGED-ADDRESS, which servers of RFC 3489 add.
const KNOWN: [u16; 9] = [
    attr::MAPPED_ADDRESS,
    0x0004,
    0x0005,
    attr::USERNAME,
    attr::ERROR_CODE,
    attr::UNKNOWN_ATTRIBUTES,
    attr::REALM,
    attr::NONCE,
    attr::XOR_MAPPED_ADDRESS,
];

const DAY: Duration = Duration::from_secs(86_400);

#[derive(Debug)]
pub struct Binding {
    server: SocketAddr,
    transaction: TransactionId,
    request: Vec<u8>,
    timing: Timing,
    sent: u32,
    wait: Duration,
    due: Instant,
}

impl Binding {
    pub fn new(
        server: SocketAddr,
        transaction: TransactionId,
        timing: Timing,
        now: Instant,
    ) -> Self {
        Binding {
            server,
            transaction,
            request: Builder::new(Class::Request, BINDING, transaction)
                .finish(None, false)
                .expect("a message without attributes is not too long"),
            timing,
            sent: 0,
            wait: timing.first_wait,
            due: now,
        }
    }

    pub fn poll(&mut self, now: Instant) -> Step<'_> {
        if now < self.due {
            return Step::Wait(self.due);
        }
        if self.sent >= self.timing.requests {
            return Step::TimedOut;
        }
        self.sent += 1;
        let wait = if self.sent == self.timing.requests {
            self.timing.first_wait.saturating_mul(self.timing.last_wait)
        } else {
            self.wait
        };
        self.wait = self.wait.saturating_mul(2);
        // A wait of more than a day is as good as a day, and no clock ends that soon.
        self.due = now + wait.min(DAY);
        Step::Send(&self.request)
    }

    /// The outcome, if this datagram is the server's answer to this request; None for any other
    /// datagram, which is not for us.
    pub fn receive(
        &mut self,
        from: SocketAddr,
        datagram: &[u8],
    ) -> Option<Result<SocketAddr, BindingError>> {
        // Not `==`: an IPv6 address also has a scope and a flow label, which may differ.
        if (from.ip(), from.port()) != (self.server.ip(), self.server.port()) {
            return None;
        }
        let message = Message::parse(datagram).ok()?;
        if message.transaction() != self.transaction || message.method() != BINDING {
            return None;
        }
        let usable = message.unknown_required(&KNOWN).is_empty();
        let answer = match message.class() {
            Class::Success => message.xor_mapped_address().map(Ok),
            Class::Error => message
                .error_code()
                .map(|(code, reason)| Err(BindingError::Refused { code, reason })),
            Class::Request | Class::Indication => return None,
        };
        Some(
            answer
                .filter(|_| usable)
                .unwrap_or(Err(BindingError::Unusable)),
        )
    }
}

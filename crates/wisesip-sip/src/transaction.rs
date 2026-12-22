//! Non-INVITE client transaction (RFC 3261 section 17.1.2, Figure 6).
//!
//! Sans-IO: the caller feeds responses and the current `Instant`, drains outgoing datagrams
//! with [`NonInviteClient::poll_transmit`], and wakes the machine at
//! [`NonInviteClient::next_timeout`].

use crate::message::{Request, Response, SipMessage};
use crate::timers::Timers;
use std::time::Instant;

/// What the transaction user (TU) is told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TxEvent {
    /// A 1xx response (Trying or Proceeding).
    Provisional(Response),
    /// The final (200-699) response; emitted once.
    Final(Response),
    /// Timer F fired without a final response.
    Timeout,
    /// Timer K fired; the transaction is finished.
    Terminated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Trying,
    Proceeding,
    Completed,
    Terminated,
}

/// A non-INVITE client transaction.
pub struct NonInviteClient {
    wire: Vec<u8>,
    reliable: bool,
    timers: Timers,
    state: State,
    outbox: usize,
    /// Timer E: next retransmission time and the interval that produced it.
    timer_e: Option<(Instant, std::time::Duration)>,
    timer_f: Option<Instant>,
    timer_k: Option<Instant>,
}

/// Messages only by their size: a session description may have a media key in it.
impl std::fmt::Debug for NonInviteClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NonInviteClient")
            .field("wire", &self.wire.len())
            .field("reliable", &self.reliable)
            .field("timers", &self.timers)
            .field("state", &self.state)
            .field("outbox", &self.outbox)
            .field("timer_e", &self.timer_e)
            .field("timer_f", &self.timer_f)
            .field("timer_k", &self.timer_k)
            .finish()
    }
}

impl NonInviteClient {
    /// Start a transaction with RFC 3261 default timers. The request is queued for
    /// transmission immediately.
    pub fn new(request: Request, reliable: bool, now: Instant) -> Self {
        Self::with_timers(request, reliable, Timers::default(), now)
    }

    /// As [`new`](Self::new) with explicit timer values.
    pub fn with_timers(request: Request, reliable: bool, timers: Timers, now: Instant) -> Self {
        NonInviteClient {
            wire: SipMessage::Request(request).to_bytes(),
            reliable,
            timers,
            state: State::Trying,
            outbox: 1,
            // Timer E only on unreliable transports; Timer F is 64*T1.
            timer_e: (!reliable).then(|| (now + timers.t1, timers.t1)),
            timer_f: Some(now + timers.t1 * 64),
            timer_k: None,
        }
    }

    /// The next datagram to send, if one is pending (initial send or a retransmission).
    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        if self.outbox == 0 {
            return None;
        }
        self.outbox -= 1;
        Some(self.wire.clone())
    }

    /// Feed a response that matched this transaction (matching is the caller's job, 17.1.3).
    pub fn handle_response(&mut self, response: Response, now: Instant) -> Option<TxEvent> {
        match (self.state, response.status) {
            (State::Trying | State::Proceeding, 100..=199) => {
                self.state = State::Proceeding;
                Some(TxEvent::Provisional(response))
            }
            (State::Trying | State::Proceeding, 200..=699) => {
                self.state = State::Completed;
                self.timer_e = None;
                self.timer_f = None;
                let k = if self.reliable {
                    std::time::Duration::ZERO
                } else {
                    self.timers.t4
                };
                self.timer_k = Some(now + k);
                Some(TxEvent::Final(response))
            }
            // Completed absorbs retransmissions; Terminated is destroyed.
            _ => None,
        }
    }

    /// Fire every timer due at `now`. Timer F wins over a simultaneous Timer E.
    pub fn handle_timeout(&mut self, now: Instant) -> Option<TxEvent> {
        if self.timer_f.is_some_and(|f| f <= now) {
            self.end();
            return Some(TxEvent::Timeout);
        }
        if self.timer_k.is_some_and(|k| k <= now) {
            self.end();
            return Some(TxEvent::Terminated);
        }
        if let Some((mut at, mut interval)) = self.timer_e.filter(|(at, _)| *at <= now) {
            self.outbox += 1;
            while at <= now {
                // Trying: double, capped at T2. Proceeding: always T2.
                interval = match self.state {
                    State::Proceeding => self.timers.t2,
                    _ => (interval * 2).min(self.timers.t2),
                };
                at += interval;
            }
            self.timer_e = Some((at, interval));
        }
        None
    }

    /// The earliest pending timer, or `None` once terminated.
    pub fn next_timeout(&self) -> Option<Instant> {
        [self.timer_e.map(|(at, _)| at), self.timer_f, self.timer_k]
            .into_iter()
            .flatten()
            .min()
    }

    /// True once the transaction is over and can be dropped.
    pub fn is_terminated(&self) -> bool {
        self.state == State::Terminated
    }

    fn end(&mut self) {
        self.state = State::Terminated;
        self.timer_e = None;
        self.timer_f = None;
        self.timer_k = None;
    }
}

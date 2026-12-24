//! Server transactions (RFC 3261 section 17.2): INVITE (Figure 7) and non-INVITE (Figure 8).
//!
//! Sans-IO, like the client transactions: the transaction user hands in responses, the caller
//! feeds retransmitted requests, ACKs and the clock, and drains
//! [`poll_transmit`](InviteServer::poll_transmit).

use crate::message::{Request, Response, SipMessage};
use crate::timers::Timers;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// What the transaction user is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerEvent {
    /// Timer H: our 300-699 response to an INVITE was never acknowledged.
    AckTimeout,
    /// The transaction is over.
    Terminated,
}

fn wire(response: Response) -> Vec<u8> {
    SipMessage::Response(response).to_bytes()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InviteState {
    Proceeding,
    Completed,
    Confirmed,
    Terminated,
}

/// An INVITE server transaction.
pub struct InviteServer {
    reliable: bool,
    timers: Timers,
    state: InviteState,
    /// The latest response sent, repeated when the request comes again.
    last: Vec<u8>,
    outbox: VecDeque<Vec<u8>>,
    /// Timer G: next retransmission of the final response and the interval that produced it.
    timer_g: Option<(Instant, Duration)>,
    timer_h: Option<Instant>,
    timer_i: Option<Instant>,
}

/// Messages only by their size: a session description may have a media key in it.
impl std::fmt::Debug for InviteServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteServer")
            .field("reliable", &self.reliable)
            .field("timers", &self.timers)
            .field("state", &self.state)
            .field("last", &self.last.len())
            .field("outbox", &self.outbox.len())
            .field("timer_g", &self.timer_g)
            .field("timer_h", &self.timer_h)
            .field("timer_i", &self.timer_i)
            .finish()
    }
}

impl InviteServer {
    /// Start a transaction for a received INVITE. `100 Trying` is queued at once, which stops
    /// the peer's retransmissions.
    pub fn new(request: &Request, reliable: bool, timers: Timers, _now: Instant) -> Self {
        let trying = wire(Response::for_request(request, 100, "Trying"));
        InviteServer {
            reliable,
            timers,
            state: InviteState::Proceeding,
            outbox: VecDeque::from([trying.clone()]),
            last: trying,
            timer_g: None,
            timer_h: None,
            timer_i: None,
        }
    }

    /// A response from the transaction user. Ignored once a final response has been sent.
    pub fn respond(&mut self, response: Response, now: Instant) {
        if self.state != InviteState::Proceeding {
            return;
        }
        let status = response.status;
        let bytes = wire(response);
        self.outbox.push_back(bytes.clone());
        self.last = bytes;
        match status {
            100..=199 => {}
            // The transaction user retransmits a 2xx itself until the ACK (section 13.3.1.4).
            200..=299 => self.state = InviteState::Terminated,
            _ => {
                self.state = InviteState::Completed;
                self.timer_g = (!self.reliable).then(|| (now + self.timers.t1, self.timers.t1));
                self.timer_h = Some(now + self.timers.t1 * 64);
            }
        }
    }

    /// The INVITE arrived again: repeat the latest response.
    pub fn handle_retransmit(&mut self, _now: Instant) {
        if matches!(self.state, InviteState::Proceeding | InviteState::Completed) {
            self.outbox.push_back(self.last.clone());
        }
    }

    /// The ACK for our 300-699 response arrived.
    pub fn handle_ack(&mut self, now: Instant) {
        if self.state != InviteState::Completed {
            return;
        }
        self.state = InviteState::Confirmed;
        self.timer_g = None;
        self.timer_h = None;
        let i = if self.reliable {
            Duration::ZERO
        } else {
            self.timers.t4
        };
        self.timer_i = Some(now + i);
    }

    /// Fire every timer due at `now`. Timer H wins over a simultaneous Timer G.
    pub fn handle_timeout(&mut self, now: Instant) -> Option<ServerEvent> {
        if self.timer_h.is_some_and(|h| h <= now) {
            self.end();
            return Some(ServerEvent::AckTimeout);
        }
        if self.timer_i.is_some_and(|i| i <= now) {
            self.end();
            return Some(ServerEvent::Terminated);
        }
        if let Some((mut at, mut interval)) = self.timer_g.filter(|(at, _)| *at <= now) {
            self.outbox.push_back(self.last.clone());
            while at <= now {
                interval = (interval * 2).min(self.timers.t2);
                at += interval;
            }
            self.timer_g = Some((at, interval));
        }
        None
    }

    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.outbox.pop_front()
    }

    /// The earliest pending timer.
    pub fn next_timeout(&self) -> Option<Instant> {
        [self.timer_g.map(|(at, _)| at), self.timer_h, self.timer_i]
            .into_iter()
            .flatten()
            .min()
    }

    pub fn is_terminated(&self) -> bool {
        self.state == InviteState::Terminated
    }

    fn end(&mut self) {
        self.state = InviteState::Terminated;
        self.timer_g = None;
        self.timer_h = None;
        self.timer_i = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NonInviteState {
    Trying,
    Proceeding,
    Completed,
    Terminated,
}

/// A non-INVITE server transaction.
pub struct NonInviteServer {
    reliable: bool,
    timers: Timers,
    state: NonInviteState,
    last: Option<Vec<u8>>,
    outbox: VecDeque<Vec<u8>>,
    timer_j: Option<Instant>,
}

/// Messages only by their size: a session description may have a media key in it.
impl std::fmt::Debug for NonInviteServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NonInviteServer")
            .field("reliable", &self.reliable)
            .field("timers", &self.timers)
            .field("state", &self.state)
            .field("last", &self.last.as_ref().map(Vec::len))
            .field("outbox", &self.outbox.len())
            .field("timer_j", &self.timer_j)
            .finish()
    }
}

impl NonInviteServer {
    /// Start a transaction for a received request other than INVITE or ACK.
    pub fn new(_request: &Request, reliable: bool, timers: Timers, _now: Instant) -> Self {
        NonInviteServer {
            reliable,
            timers,
            state: NonInviteState::Trying,
            last: None,
            outbox: VecDeque::new(),
            timer_j: None,
        }
    }

    /// A response from the transaction user. Ignored once a final response has been sent.
    pub fn respond(&mut self, response: Response, now: Instant) {
        if !matches!(
            self.state,
            NonInviteState::Trying | NonInviteState::Proceeding
        ) {
            return;
        }
        let is_final = response.status >= 200;
        let bytes = wire(response);
        self.outbox.push_back(bytes.clone());
        self.last = Some(bytes);
        if is_final {
            self.state = NonInviteState::Completed;
            let j = if self.reliable {
                Duration::ZERO
            } else {
                self.timers.t1 * 64
            };
            self.timer_j = Some(now + j);
        } else {
            self.state = NonInviteState::Proceeding;
        }
    }

    /// The request arrived again: repeat the latest response, if there is one.
    pub fn handle_retransmit(&mut self, _now: Instant) {
        if matches!(
            self.state,
            NonInviteState::Proceeding | NonInviteState::Completed
        ) && let Some(last) = &self.last
        {
            self.outbox.push_back(last.clone());
        }
    }

    /// Fire Timer J when due.
    pub fn handle_timeout(&mut self, now: Instant) -> Option<ServerEvent> {
        if self.timer_j.is_some_and(|j| j <= now) {
            self.state = NonInviteState::Terminated;
            self.timer_j = None;
            return Some(ServerEvent::Terminated);
        }
        None
    }

    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.outbox.pop_front()
    }

    pub fn next_timeout(&self) -> Option<Instant> {
        self.timer_j
    }

    pub fn is_terminated(&self) -> bool {
        self.state == NonInviteState::Terminated
    }
}

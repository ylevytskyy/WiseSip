//! INVITE client transaction (RFC 3261 section 17.1.1, Figure 5).
//!
//! Sans-IO, like [`NonInviteClient`](crate::transaction::NonInviteClient): the caller feeds
//! responses and the current `Instant`, drains outgoing messages with
//! [`InviteClient::poll_transmit`], and wakes the machine at [`InviteClient::next_timeout`].

use crate::message::{Headers, Method, Request, Response, SipMessage};
use crate::timers::Timers;
use crate::transaction::TxEvent;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Calling,
    Proceeding,
    Completed,
    Terminated,
}

/// An INVITE client transaction.
pub struct InviteClient {
    request: Request,
    wire: Vec<u8>,
    reliable: bool,
    timers: Timers,
    state: State,
    outbox: VecDeque<Vec<u8>>,
    /// Timer A: next retransmission time and the interval that produced it.
    timer_a: Option<(Instant, Duration)>,
    timer_b: Option<Instant>,
    timer_d: Option<Instant>,
}

/// Messages only by their size: a session description may have a media key in it.
impl std::fmt::Debug for InviteClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteClient")
            .field("request", &self.request)
            .field("wire", &self.wire.len())
            .field("reliable", &self.reliable)
            .field("timers", &self.timers)
            .field("state", &self.state)
            .field("outbox", &self.outbox.len())
            .field("timer_a", &self.timer_a)
            .field("timer_b", &self.timer_b)
            .field("timer_d", &self.timer_d)
            .finish()
    }
}

impl InviteClient {
    /// Start a transaction. The INVITE is queued for transmission immediately.
    pub fn new(request: Request, reliable: bool, timers: Timers, now: Instant) -> Self {
        let wire = SipMessage::Request(request.clone()).to_bytes();
        InviteClient {
            outbox: VecDeque::from([wire.clone()]),
            request,
            wire,
            reliable,
            timers,
            timer_d: None,
            state: State::Calling,
            // Timer A only on unreliable transports; Timer B is 64*T1.
            timer_a: (!reliable).then(|| (now + timers.t1, timers.t1)),
            timer_b: Some(now + timers.t1 * 64),
        }
    }

    /// The next message to send, if one is pending (the INVITE, a retransmission, or an ACK).
    pub fn poll_transmit(&mut self) -> Option<Vec<u8>> {
        self.outbox.pop_front()
    }

    /// Feed a response that matched this transaction (matching is the caller's job, 17.1.3).
    pub fn handle_response(&mut self, response: Response, now: Instant) -> Option<TxEvent> {
        match (self.state, response.status) {
            (State::Calling | State::Proceeding, 100..=199) => {
                // Proceeding: no retransmissions and no Timer B; the transaction user decides
                // how long to wait for the final response.
                self.state = State::Proceeding;
                self.timer_a = None;
                self.timer_b = None;
                Some(TxEvent::Provisional(response))
            }
            (State::Calling | State::Proceeding, 200..=299) => {
                // The 2xx and its ACK belong to the transaction user (section 13.2.2.4).
                self.end();
                Some(TxEvent::Final(response))
            }
            (State::Calling | State::Proceeding, 300..=699) => {
                self.state = State::Completed;
                self.timer_a = None;
                self.timer_b = None;
                let d = if self.reliable {
                    Duration::ZERO
                } else {
                    self.timers.t1 * 64
                };
                self.timer_d = Some(now + d);
                self.outbox.push_back(self.ack(&response));
                Some(TxEvent::Final(response))
            }
            // Completed: a retransmitted final response is acknowledged again, silently.
            (State::Completed, 300..=699) => {
                self.outbox.push_back(self.ack(&response));
                None
            }
            _ => None,
        }
    }

    /// The ACK for a non-2xx final response (section 17.1.1.3): the INVITE's Request-URI,
    /// Call-ID, From, top Via, Route set and CSeq number, with the response's To.
    fn ack(&self, response: &Response) -> Vec<u8> {
        let original = &self.request.headers;
        let mut headers = Headers::new();
        if let Some(via) = original.get("Via") {
            headers.push("Via", via);
        }
        headers.push("Max-Forwards", "70");
        for name in ["From", "Call-ID"] {
            if let Some(value) = original.get(name) {
                headers.push(name, value);
            }
        }
        if let Some(to) = response.headers.get("To").or(original.get("To")) {
            headers.push("To", to);
        }
        if let Ok(cseq) = original.cseq() {
            headers.push("CSeq", format!("{} ACK", cseq.seq));
        }
        for route in original.get_all("Route") {
            headers.push("Route", route);
        }
        headers.push("Content-Length", "0");
        SipMessage::Request(Request {
            method: Method::Ack,
            uri: self.request.uri.clone(),
            headers,
            body: Default::default(),
        })
        .to_bytes()
    }

    /// Fire every timer due at `now`. Timer B wins over a simultaneous Timer A.
    pub fn handle_timeout(&mut self, now: Instant) -> Option<TxEvent> {
        if self.timer_b.is_some_and(|b| b <= now) {
            self.end();
            return Some(TxEvent::Timeout);
        }
        if self.timer_d.is_some_and(|d| d <= now) {
            self.end();
            return Some(TxEvent::Terminated);
        }
        if let Some((mut at, mut interval)) = self.timer_a.filter(|(at, _)| *at <= now) {
            self.outbox.push_back(self.wire.clone());
            // Timer A doubles without a cap (unlike Timer E, which stops at T2).
            while at <= now {
                interval *= 2;
                at += interval;
            }
            self.timer_a = Some((at, interval));
        }
        None
    }

    /// The earliest pending timer, or `None` once terminated.
    pub fn next_timeout(&self) -> Option<Instant> {
        [self.timer_a.map(|(at, _)| at), self.timer_b, self.timer_d]
            .into_iter()
            .flatten()
            .min()
    }

    /// True once the transaction is over and can be dropped. (A ringing INVITE has no timer
    /// running and is still alive.)
    pub fn is_terminated(&self) -> bool {
        self.state == State::Terminated
    }

    fn end(&mut self) {
        self.state = State::Terminated;
        self.timer_a = None;
        self.timer_b = None;
        self.timer_d = None;
    }
}

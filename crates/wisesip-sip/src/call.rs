//! Sans-IO call state machine (RFC 3261 section 13), for both directions. Outgoing: the INVITE
//! with its offer, one answered 401/407 challenge, the ACK for the 2xx. Incoming: ringing, the
//! 2xx with the answer, repeated until the ACK. Then, either way, BYE from either side.
//!
//! The caller owns the clock, the transport and randomness, as with
//! [`Registration`](crate::Registration). The session description is opaque bytes here.

use crate::cancel::{cancel_for, cancels};
use crate::session_timer::{
    self, Agreed, Offer, RefreshBy, Refresher, Session, SessionTimerConfig, Side,
};
use crate::timers::Timers;
use crate::{
    Body, Headers, Method, Request, Response, Uri,
    dialog::Dialog,
    digest::{Credentials, DigestChallenge, DigestError, authorize, has_control_char},
    uri_host,
};
use bytes::Bytes;
use std::time::{Duration, Instant};

/// Everything an outgoing call needs. `target` is a user part (`1003`, dialled at `domain`) or
/// a whole `sip:` URI; `contact` is where the peer reaches us.
#[derive(Debug, Clone)]
pub struct CallConfig {
    pub user: String,
    pub password: String,
    pub domain: String,
    pub target: String,
    pub contact: Uri,
    pub call_id: String,
    pub from_tag: String,
    pub cnonce: String,
    /// The session timer we ask for (RFC 4028); `None` runs no timer.
    pub session_timer: Option<SessionTimerConfig>,
}

/// A call cannot be built from this configuration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallError {
    #[error("{0} contains a control character")]
    ControlCharacter(&'static str),
}

/// What the machine wants after a response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallEvent {
    /// Send this INVITE as a new transaction (the same call, with credentials).
    Send(Request),
    /// The far end is being alerted.
    Ringing,
    /// The first provisional response arrived after [`Call::cancel`] had to wait: send this
    /// CANCEL as a new transaction, on the INVITE's destination.
    Cancel(Request),
    /// The call was cancelled by [`Call::cancel`] and is over: the 487 that answers the CANCEL,
    /// or any other final failure that crossed it. Not a [`Failed`](Self::Failed).
    Cancelled,
    /// A 2xx crossed the CANCEL, so the call was set up after all and is over again: send `ack`
    /// and then `bye` straight to the transport (the INVITE's destination, as for any BYE). Once
    /// for each fork that answers a call that was given up.
    HungUp {
        ack: Request,
        bye: Request,
    },
    /// The call is established: send `ack` straight to the transport; `answer` is the session
    /// description from the 2xx.
    Answered {
        ack: Request,
        answer: Body,
    },
    /// The 2xx came again, so the peer has not seen our ACK: send it once more. Also for the 2xx
    /// that comes after the BYE of its call (see [`Call::handle_request`]): the call is over,
    /// and the 2xx needs its ACK all the same.
    ResendAck(Request),
    Failed {
        status: u16,
        reason: String,
    },
    /// Nothing to do (100 Trying, or a response that no longer matters).
    Ignored,
}

/// A re-INVITE cannot be started now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReinviteError {
    /// The call is not established, or it is over.
    #[error("the call is not established")]
    NotEstablished,
    /// Our previous re-INVITE has no final response yet.
    #[error("a re-INVITE of ours is still pending")]
    Pending,
    /// A re-INVITE from the far end is unfinished, up to its ACK (RFC 3261 section 14.1).
    #[error("a re-INVITE from the far end is unfinished")]
    RemotePending,
}

/// What our own re-INVITE's response means for the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReinviteEvent {
    /// Nothing to do: a provisional response, or one that belongs to no re-INVITE of ours.
    Ignored,
    /// The 2xx: send `ack` straight to the transport; `answer` is the session description.
    Answered { ack: Request, answer: Body },
    /// The 2xx came again: send the same ACK once more.
    ResendAck(Request),
    /// 491: both sides sent a re-INVITE at once. Send a new one after `wait`
    /// (RFC 3261 section 14.1).
    Glare { wait: Duration },
    /// 481 or 408: the far end has no such call. The call is over; send `bye` anyway.
    Ended { status: u16, bye: Request },
    /// Any other failure: the call and its session stay as they were.
    Rejected { status: u16, reason: String },
}

/// What a request from the far end asks of the application, beyond the response in
/// [`InDialogReply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InDialogEvent {
    /// An INVITE that changes the session. `response` of the reply is a `100 Trying`; answer
    /// with [`Call::answer_reinvite`] or [`Call::refuse_reinvite`].
    Reinvite { offer: Body },
}

/// The answer to a request from the far end, and whether it ended the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InDialogReply {
    pub response: Response,
    pub ended: bool,
    /// What the application has to do, if anything.
    pub event: Option<InDialogEvent>,
    /// A BYE ended the call while a re-INVITE had no final response: the 487 to send for it
    /// (RFC 3261 section 15.1.2).
    pub unfinished: Option<Response>,
}

/// A re-INVITE from the far end cannot be answered now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ReinviteAnswerError {
    /// No re-INVITE of the far end is waiting for its final response.
    #[error("no re-INVITE from the far end is waiting for an answer")]
    NoRequest,
    /// A refusal needs a status from 300 to 699.
    #[error("a refusal needs a status from 300 to 699")]
    NotAFailure,
}

/// Which requests from the far end belong to one incoming call, from [`Call::requests`]: for
/// whoever hands each request to its call, without the call itself.
#[derive(Debug, Clone)]
pub struct CallRequests {
    /// The call's INVITE, without its body.
    invite: Request,
    local_tag: String,
}

impl CallRequests {
    /// A request inside the call's dialog (its ACK too), its INVITE again, or the CANCEL of it.
    pub fn contains(&self, request: &Request) -> bool {
        let tag = |r: &Request| Some(r.headers.from().ok()?.tag()?.to_string());
        if request.headers.call_id() != self.invite.headers.call_id()
            || tag(request) != tag(&self.invite)
        {
            return false;
        }
        match request.headers.to().ok().as_ref().and_then(|to| to.tag()) {
            Some(tag) => tag == self.local_tag,
            None if request.method == Method::Cancel => cancels(request, &self.invite),
            None => repeats(request, &self.invite),
        }
    }
}

/// Whether `request` is `invite` arriving again.
fn repeats(request: &Request, invite: &Request) -> bool {
    let same = |name: &str| request.headers.get(name) == invite.headers.get(name);
    request.method == Method::Invite && same("Call-ID") && same("From") && same("CSeq")
}

/// The answer to a CANCEL from the far end, from [`Call::handle_cancel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelReply {
    /// The response to the CANCEL itself: 200, or 481 when it matches no INVITE of this call.
    pub response: Response,
    /// The 487 for the INVITE, when the CANCEL reached it before its final response. Send it
    /// on the INVITE's server transaction; the CANCEL's response goes on its own.
    pub invite_response: Option<Response>,
    /// The CANCEL ended the call: it was ringing and is over.
    pub cancelled: bool,
}

impl CancelReply {
    fn unmatched(cancel: &Request) -> CancelReply {
        CancelReply {
            response: reply(cancel, 481, "Call/Transaction Does Not Exist"),
            invite_response: None,
            cancelled: false,
        }
    }
}

/// A To value whole, with every tag parameter of it replaced by the one tag `tag`. Only a
/// `;` outside quotes and angle brackets starts a header parameter.
fn with_our_tag(to: &str, tag: &str) -> String {
    let mut parts = Vec::new();
    let (mut quoted, mut angle, mut escaped, mut start) = (false, false, false, 0);
    for (i, c) in to.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '<' if !quoted => angle = true,
            '>' if !quoted => angle = false,
            ';' if !quoted && !angle => {
                parts.push(&to[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&to[start..]);
    let is_tag = |p: &&str| {
        let name = p.split('=').next().unwrap_or(p).trim();
        name.eq_ignore_ascii_case("tag")
    };
    let mut out = parts[0].to_string();
    for part in parts[1..].iter().filter(|p| !is_tag(p)) {
        out.push(';');
        out.push_str(part);
    }
    format!("{out};tag={tag}")
}

/// The methods we answer, as an `Allow` header value.
const ALLOW: &str = "INVITE, ACK, CANCEL, BYE, OPTIONS";

/// The wait before trying again after a 491 (RFC 3261 section 14.1), in units of 10 ms: 2.1 to
/// 4 s when we own the Call-ID (the caller), 0 to 2 s otherwise. `random` picks the unit.
fn glare_wait(owns_call_id: bool, random: u32) -> Duration {
    let units = if owns_call_id {
        210 + u64::from(random) % 191
    } else {
        u64::from(random) % 201
    };
    Duration::from_millis(units * 10)
}

/// Whether a repeat of the 2xx is due at `now`; moves `repeat` on (T1, doubling up to `t2`;
/// RFC 3261 section 13.3.1.4). Always false on a reliable transport (`None`).
fn repeat_due(repeat: &mut Option<(Instant, Duration)>, now: Instant, t2: Duration) -> bool {
    let Some((mut at, mut interval)) = *repeat else {
        return false;
    };
    if at > now {
        return false;
    }
    while at <= now {
        interval = (interval * 2).min(t2);
        at += interval;
    }
    *repeat = Some((at, interval));
    true
}

/// `500` with a `Retry-After` of 0 to 10 s (RFC 3261 section 14.2), for an INVITE that arrives
/// while another is unfinished. The sans-IO code has no random source: the wait comes from the
/// request's Call-ID and Via, which differ between clashing requests.
fn busy(request: &Request) -> Response {
    let spread: u32 = [
        request.headers.call_id().unwrap_or_default(),
        request.headers.get("Via").unwrap_or_default(),
    ]
    .iter()
    .flat_map(|v| v.bytes())
    .map(u32::from)
    .sum();
    let mut response = reply(request, 500, "Server Internal Error");
    response
        .headers
        .push("Retry-After", (spread % 11).to_string());
    response
}

/// Put `extra` into `response` just before its `Content-Length`.
fn add_before_length(response: &mut Response, extra: &[(&'static str, String)]) {
    let mut headers = Headers::new();
    for (name, value) in response.headers.iter() {
        if name.eq_ignore_ascii_case("Content-Length") {
            for (extra_name, extra_value) in extra {
                headers.push(*extra_name, extra_value);
            }
        }
        headers.push(name, value);
    }
    response.headers = headers;
}

fn reply(request: &Request, status: u16, reason: &str) -> Response {
    let mut response = Response::for_request(request, status, reason);
    if matches!(status, 200 | 405) && request.method != Method::Bye {
        response.headers.push("Allow", ALLOW);
    }
    response
}

/// The response to a request that belongs to no call of ours.
pub fn outside_dialog(request: &Request) -> Response {
    // A re-INVITE (it names a dialog by its To tag) for a dialog that is not there.
    fn has_to_tag(request: &Request) -> bool {
        request.headers.to().is_ok_and(|to| to.tag().is_some())
    }
    match request.method {
        Method::Options => reply(request, 200, "OK"),
        Method::Bye | Method::Cancel => reply(request, 481, "Call/Transaction Does Not Exist"),
        Method::Invite if has_to_tag(request) => {
            reply(request, 481, "Call/Transaction Does Not Exist")
        }
        // Nobody is taking calls.
        Method::Invite => reply(request, 480, "Temporarily Unavailable"),
        _ => reply(request, 405, "Method Not Allowed"),
    }
}

#[derive(Debug)]
enum State {
    /// Outgoing: the INVITE is in flight.
    Inviting,
    /// Incoming: not answered yet.
    Ringing {
        dialog: Box<Dialog>,
    },
    /// Incoming: the 2xx is out and repeated until the ACK arrives or we give up.
    Answering {
        dialog: Box<Dialog>,
        /// When to repeat the 2xx next, and the interval that led there; `None` on a reliable
        /// transport.
        repeat: Option<(Instant, Duration)>,
        give_up: Instant,
    },
    /// `ack` is the ACK for the 2xx of an outgoing call, kept to answer a repeated 2xx.
    Established {
        dialog: Box<Dialog>,
        ack: Option<Box<Request>>,
    },
    Ended,
}

/// What only the calling side has.
#[derive(Debug)]
struct Caller {
    cfg: CallConfig,
    target: Uri,
    offer: Body,
    cseq: u32,
    /// The INVITE in flight, kept to build the dialog and the ACK from.
    invite: Request,
    /// The INVITE in flight carries credentials; a further challenge is final.
    authenticated: bool,
    /// The INVITE in flight has drawn a provisional response (100 included).
    provisional: bool,
    /// [`Call::cancel`] was called: a CANCEL went out or is held back, and whatever final
    /// response comes ends the call as cancelled.
    cancelled: bool,
    /// The far end with this tag hung up before its 2xx came.
    left_by: Option<String>,
    /// The call was given up, and then these far ends (a forked INVITE has several), each named
    /// by its tag, sent a 2xx: the ACK for it, to answer each copy of it.
    late_acks: Vec<(String, Request)>,
    /// The top Via for a CANCEL that waits for the first provisional response.
    held_via: Option<String>,
    /// The session timer the INVITE in flight asks for, when it is on; a 422 raises it.
    timer: Option<SessionTimerConfig>,
    /// A 422 has been answered by a new INVITE; a second one is final.
    retried_too_small: bool,
    /// What to offer when the first offer gets a 488; `None` once it has been.
    fallback: Option<Body>,
}

impl Caller {
    /// A provisional response arrived: the CANCEL held back, if any, is due. One for an earlier
    /// INVITE (before a retry with credentials) does not count.
    fn provisional(&mut self, response: &Response) -> Option<Request> {
        if !self.is_for_invite(response) {
            return None;
        }
        self.provisional = true;
        let via = self.held_via.take()?;
        Some(cancel_for(&self.invite, &via))
    }
}

/// What only the called side has.
#[derive(Debug)]
struct Callee {
    invite: Request,
    /// Our To tag, the one every response to the INVITE (and to its CANCEL) carries.
    local_tag: String,
    contact: Uri,
    timers: Timers,
    reliable: bool,
    /// The 2xx we answered with, once we have.
    ok: Option<Response>,
    /// The session timer the INVITE asked for and we take up, to state in the 2xx.
    session_offer: Offer,
}

#[derive(Debug)]
enum Role {
    Caller(Box<Caller>),
    Callee(Box<Callee>),
}

/// Our own re-INVITEs: the one place that says whether one is unanswered.
#[derive(Debug, Default)]
struct OwnReinvite {
    /// The CSeq number of the re-INVITE with no final response yet.
    pending: Option<u32>,
    /// The ACK for the latest re-INVITE's 2xx, with that re-INVITE's CSeq number, to answer a
    /// repeated 2xx.
    acked: Option<(u32, Box<Request>)>,
}

/// The 2xx to a re-INVITE of the far end, repeated until its ACK.
#[derive(Debug)]
struct SentOk {
    /// The CSeq number of the re-INVITE; its ACK carries the same one.
    cseq: u32,
    ok: Response,
    /// When to repeat the 2xx next, and the interval that led there; `None` on a reliable
    /// transport.
    repeat: Option<(Instant, Duration)>,
    give_up: Instant,
}

/// The far end's re-INVITEs: the one place that says whether one is unfinished, from its arrival
/// up to its ACK (RFC 3261 section 14.2).
#[derive(Debug)]
struct IncomingReinvite {
    timers: Timers,
    reliable: bool,
    /// The re-INVITE handed up and not yet answered.
    waiting: Option<Request>,
    /// Its 2xx, once we sent it, until the ACK arrives or we give up.
    sent: Option<SentOk>,
    /// The 487 for `waiting` when our BYE ended the call, until it is taken.
    unfinished_487: Option<Response>,
}

impl IncomingReinvite {
    fn new(timers: Timers, reliable: bool) -> Self {
        IncomingReinvite {
            timers,
            reliable,
            waiting: None,
            sent: None,
            unfinished_487: None,
        }
    }

    fn unfinished(&self) -> bool {
        self.waiting.is_some() || self.sent.is_some()
    }
}

#[derive(Debug)]
pub struct Call {
    role: Role,
    state: State,
    own_reinvite: OwnReinvite,
    incoming_reinvite: IncomingReinvite,
    session: Session,
}

impl Call {
    /// Start an outgoing call. The second value is the INVITE to send.
    pub fn outgoing(cfg: CallConfig, offer: Bytes) -> Result<(Call, Request), CallError> {
        let fields = [
            ("user", cfg.user.as_str()),
            ("domain", cfg.domain.as_str()),
            ("target", cfg.target.as_str()),
            ("contact", cfg.contact.as_str()),
            ("call_id", cfg.call_id.as_str()),
            ("from_tag", cfg.from_tag.as_str()),
            ("cnonce", cfg.cnonce.as_str()),
        ];
        if let Some((name, _)) = fields.iter().find(|(_, v)| has_control_char(v)) {
            return Err(CallError::ControlCharacter(name));
        }
        let target = if cfg.target.starts_with("sip:") || cfg.target.starts_with("sips:") {
            Uri::new(cfg.target.clone())
        } else {
            Uri::new(format!("sip:{}@{}", cfg.target, uri_host(&cfg.domain)))
        };
        let timer = cfg.session_timer.filter(|t| t.interval > 0);
        let mut caller = Caller {
            cfg,
            target,
            offer: offer.into(),
            cseq: 0,
            invite: Request {
                method: Method::Invite,
                uri: Uri::new("sip:invalid"),
                headers: Headers::new(),
                body: Bytes::new(),
            },
            authenticated: false,
            provisional: false,
            cancelled: false,
            left_by: None,
            late_acks: Vec::new(),
            held_via: None,
            timer,
            retried_too_small: false,
            fallback: None,
        };
        let invite = caller.build_invite();
        let call = Call {
            role: Role::Caller(Box::new(caller)),
            state: State::Inviting,
            own_reinvite: OwnReinvite::default(),
            incoming_reinvite: IncomingReinvite::new(Timers::default(), false),
            session: Session::new(timer),
        };
        Ok((call, invite))
    }

    /// Offer `offer` instead, in one new INVITE of this call, if the far end finds the first offer
    /// not acceptable (488). For an outgoing call that is not answered yet.
    pub fn offer_after_488(&mut self, offer: Bytes) {
        if let (Role::Caller(caller), State::Inviting) = (&mut self.role, &self.state) {
            caller.fallback = Some(offer.into());
        }
    }

    /// Take an incoming INVITE, with RFC 3261 default timers on an unreliable transport.
    /// `local_tag` goes into To; `contact` is where the caller reaches us. The error is the
    /// response to send when the INVITE cannot start a dialog.
    pub fn incoming(invite: &Request, local_tag: String, contact: Uri) -> Result<Call, Response> {
        Self::incoming_with(invite, local_tag, contact, Timers::default(), false)
    }

    /// As [`incoming`](Self::incoming) with explicit timers and transport reliability.
    pub fn incoming_with(
        invite: &Request,
        local_tag: String,
        contact: Uri,
        timers: Timers,
        reliable: bool,
    ) -> Result<Call, Response> {
        Self::incoming_with_session_timer(invite, local_tag, contact, timers, reliable, None)
    }

    /// As [`incoming_with`](Self::incoming_with), taking up a session timer (RFC 4028) that the
    /// INVITE asks for when `session_timer` is on.
    pub fn incoming_with_session_timer(
        invite: &Request,
        local_tag: String,
        contact: Uri,
        timers: Timers,
        reliable: bool,
        session_timer: Option<SessionTimerConfig>,
    ) -> Result<Call, Response> {
        let bad = || Response::for_request(invite, 400, "Bad Request");
        if has_control_char(&local_tag) || has_control_char(contact.as_str()) {
            return Err(bad());
        }
        let dialog = Dialog::from_uas(invite, &local_tag).map_err(|_| bad())?;
        let offer = match session_timer::answer_request(&invite.headers, session_timer) {
            Offer::TooSmall { min_se } => {
                let mut refusal = Response::for_request(invite, 422, "Session Interval Too Small");
                refusal.headers.push("Min-SE", min_se.to_string());
                return Err(refusal);
            }
            offer => offer,
        };
        Ok(Call {
            role: Role::Callee(Box::new(Callee {
                invite: invite.clone(),
                local_tag,
                contact,
                timers,
                reliable,
                ok: None,
                session_offer: offer,
            })),
            state: State::Ringing {
                dialog: Box::new(dialog),
            },
            own_reinvite: OwnReinvite::default(),
            incoming_reinvite: IncomingReinvite::new(timers, reliable),
            session: Session::new(session_timer),
        })
    }

    /// Incoming: the session description the caller offered (empty when it sent none).
    pub fn offer(&self) -> &[u8] {
        match &self.role {
            Role::Callee(callee) => &callee.invite.body,
            Role::Caller(_) => &[],
        }
    }

    /// Incoming: the caller's From value, as received.
    pub fn caller(&self) -> &str {
        match &self.role {
            Role::Callee(callee) => callee.invite.headers.get("From").unwrap_or_default(),
            Role::Caller(_) => "",
        }
    }

    /// Incoming: `180 Ringing`.
    pub fn ringing(&self) -> Response {
        self.respond(180, "Ringing", Bytes::new())
    }

    /// Incoming: accept the call with `answer` as the session description. Returns the 2xx,
    /// which [`poll_retransmit`](Self::poll_retransmit) repeats until the ACK.
    pub fn answer(&mut self, answer: Bytes, now: Instant) -> Response {
        let mut ok = self.respond(200, "OK", answer);
        let Role::Callee(callee) = &mut self.role else {
            return ok;
        };
        if !matches!(self.state, State::Ringing { .. }) {
            return ok;
        }
        if let Offer::Timer {
            interval,
            refresher,
        } = callee.session_offer
        {
            add_before_length(
                &mut ok,
                &session_timer::response_headers(interval, refresher),
            );
            let side = match refresher {
                Refresher::Uac => Side::Remote,
                Refresher::Uas => Side::Local,
            };
            self.session.set(
                Some(Agreed {
                    interval,
                    refresher: side,
                }),
                Some(now),
            );
        }
        callee.ok = Some(ok.clone());
        let timers = callee.timers;
        let repeat = (!callee.reliable).then(|| (now + timers.t1, timers.t1));
        if let State::Ringing { dialog } = std::mem::replace(&mut self.state, State::Ended) {
            self.state = State::Answering {
                dialog,
                repeat,
                give_up: now + timers.t1 * 64,
            };
        }
        ok
    }

    /// Incoming: refuse the call before answering it.
    pub fn reject(&mut self, status: u16, reason: &str) -> Response {
        let response = self.respond(status, reason, Bytes::new());
        if matches!(self.state, State::Ringing { .. }) {
            self.state = State::Ended;
        }
        response
    }

    /// Incoming: a CANCEL arrived (section 9.2). It is its own transaction, so it never reaches
    /// [`handle_request`](Self::handle_request) with a dialog to match.
    pub fn handle_cancel(&mut self, cancel: &Request) -> CancelReply {
        let Role::Callee(callee) = &self.role else {
            return CancelReply::unmatched(cancel);
        };
        if !cancels(cancel, &callee.invite) {
            return CancelReply::unmatched(cancel);
        }
        let mut response = Response::for_request(cancel, 200, "OK");
        let mut headers = Headers::new();
        for (name, value) in response.headers.iter() {
            if name.eq_ignore_ascii_case("To") {
                // Section 9.2: the tag of the INVITE's responses.
                let bare = cancel.headers.get("To").unwrap_or(value);
                headers.push(name, with_our_tag(bare, &callee.local_tag));
            } else {
                headers.push(name, value);
            }
        }
        response.headers = headers;
        // Only an INVITE without a final response is terminated; a CANCEL later changes
        // nothing.
        let ringing = matches!(self.state, State::Ringing { .. });
        let invite_response =
            ringing.then(|| self.respond(487, "Request Terminated", Bytes::new()));
        if ringing {
            self.state = State::Ended;
        }
        CancelReply {
            response,
            invite_response,
            cancelled: ringing,
        }
    }

    /// Incoming: which requests are this call's, from its INVITE on.
    pub fn requests(&self) -> Option<CallRequests> {
        let Role::Callee(callee) = &self.role else {
            return None;
        };
        Some(CallRequests {
            invite: Request {
                body: Bytes::new(),
                ..callee.invite.clone()
            },
            local_tag: callee.local_tag.clone(),
        })
    }

    /// Incoming: our 2xx is out and its ACK has not come. [`bye`](Self::bye) has none to send
    /// until then (RFC 3261 section 15): to hang up, keep feeding the call its requests and its
    /// timers, and send the BYE after the ACK, or the one [`handle_timeout`](Self::handle_timeout)
    /// returns when none comes.
    pub fn awaits_ack(&self) -> bool {
        matches!(self.state, State::Answering { .. })
    }

    /// Incoming: the ACK for our 2xx arrived. One for another dialog changes nothing. True when it
    /// is the first one for our 2xx to a re-INVITE: the far end has that answer now.
    pub fn handle_ack(&mut self, ack: &Request) -> bool {
        match &self.state {
            State::Answering { dialog, .. } if dialog.matches(ack) => {
                if let State::Answering { dialog, .. } =
                    std::mem::replace(&mut self.state, State::Ended)
                {
                    self.state = State::Established { dialog, ack: None };
                }
            }
            // The ACK of a re-INVITE's 2xx carries that re-INVITE's CSeq number, which tells it
            // from the first INVITE's ACK arriving late (section 13.2.2.4).
            State::Established { dialog, .. } if dialog.matches(ack) => {
                let sent = &self.incoming_reinvite.sent;
                if sent
                    .as_ref()
                    .is_some_and(|s| ack.headers.cseq().is_ok_and(|c| c.seq == s.cseq))
                {
                    self.incoming_reinvite.sent = None;
                    return true;
                }
            }
            _ => {}
        }
        false
    }

    /// Incoming: the 2xx again, when it is due (T1, doubling up to T2; RFC 3261 section
    /// 13.3.1.4).
    pub fn poll_retransmit(&mut self, now: Instant) -> Option<Response> {
        if let (Role::Callee(callee), State::Answering { repeat, .. }) =
            (&self.role, &mut self.state)
        {
            return repeat_due(repeat, now, callee.timers.t2)
                .then(|| callee.ok.clone())
                .flatten();
        }
        let t2 = self.incoming_reinvite.timers.t2;
        let sent = self.incoming_reinvite.sent.as_mut()?;
        repeat_due(&mut sent.repeat, now, t2).then(|| sent.ok.clone())
    }

    /// When to call [`poll_retransmit`](Self::poll_retransmit) and
    /// [`handle_timeout`](Self::handle_timeout) next.
    ///
    /// Once established, a session timer adds its own: the refresh for the side that refreshes
    /// (answer it with [`session_refresh_due`](Self::session_refresh_due); none while an INVITE
    /// is in progress), the expiry for the other.
    pub fn next_timeout(&self) -> Option<Instant> {
        let transaction = match &self.state {
            State::Answering {
                repeat, give_up, ..
            } => Some(repeat.map_or(*give_up, |(at, _)| at.min(*give_up))),
            _ => self
                .incoming_reinvite
                .sent
                .as_ref()
                .map(|s| s.repeat.map_or(s.give_up, |(at, _)| at.min(s.give_up))),
        };
        let session = match &self.state {
            State::Established { .. } => self
                .session
                .expires_at()
                .or_else(|| self.session.refresh_at().filter(|_| self.may_reinvite())),
            _ => None,
        };
        match (transaction, session) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Incoming: when no ACK came within 64*T1, the call is over; the BYE to send is returned.
    /// Established, the same for a session whose refresh is overdue (see
    /// [`session_expired`](Self::session_expired)).
    pub fn handle_timeout(&mut self, now: Instant) -> Option<Request> {
        let State::Answering {
            dialog, give_up, ..
        } = &mut self.state
        else {
            return self
                .reinvite_ack_timeout(now)
                .or_else(|| self.session_expired(now));
        };
        if *give_up > now {
            return None;
        }
        let bye = dialog.request(Method::Bye);
        self.state = State::Ended;
        Some(bye)
    }

    /// Incoming: when `request` is our INVITE arriving again after we answered (its transaction
    /// ended with the 2xx), the 2xx to send once more.
    pub fn duplicate_invite_reply(&self, request: &Request) -> Option<Response> {
        let Role::Callee(callee) = &self.role else {
            return None;
        };
        repeats(request, &callee.invite)
            .then(|| callee.ok.clone())
            .flatten()
    }

    /// Outgoing: feed a response to the INVITE in flight (provisional or final), or a repeated
    /// 2xx. Without a clock: the interval of a session timer that the 2xx sets up starts at the
    /// first instant a later call is given ([`session_refresh_due`](Self::session_refresh_due),
    /// [`session_expired`](Self::session_expired), [`handle_timeout`](Self::handle_timeout)),
    /// not when the 2xx arrived; use [`handle_response_at`](Self::handle_response_at) for a
    /// call that asks for a timer.
    pub fn handle_response(&mut self, response: &Response) -> CallEvent {
        self.handle_invite_response(response, None)
    }

    /// As [`handle_response`](Self::handle_response), with `now` as the instant the response
    /// arrived: the session interval of a 2xx starts then (RFC 4028 section 7.2).
    pub fn handle_response_at(&mut self, response: &Response, now: Instant) -> CallEvent {
        self.handle_invite_response(response, Some(now))
    }

    fn handle_invite_response(&mut self, response: &Response, now: Option<Instant>) -> CallEvent {
        let Role::Caller(caller) = &mut self.role else {
            return CallEvent::Ignored;
        };
        match (&self.state, response.status) {
            (State::Inviting, 100) => caller
                .provisional(response)
                .map_or(CallEvent::Ignored, CallEvent::Cancel),
            (State::Inviting, 101..=199) => caller
                .provisional(response)
                .map_or(CallEvent::Ringing, CallEvent::Cancel),
            (State::Inviting, 200..=299) => match Dialog::from_uac(&caller.invite, response) {
                // The 2xx crossed our CANCEL (section 9.1), or the BYE of its call came first.
                Ok(dialog) if caller.cancelled || caller.left_by.is_some() => {
                    self.state = State::Ended;
                    caller.answered_late(dialog)
                }
                Err(_) if caller.cancelled => {
                    self.state = State::Ended;
                    CallEvent::Cancelled
                }
                Ok(dialog) => {
                    let ack = caller.build_ack(&dialog);
                    if let Some(timer) = caller.timer() {
                        let agreed = session_timer::settle_from_2xx(&response.headers, timer, None);
                        self.session.set(agreed, now);
                    }
                    self.state = State::Established {
                        dialog: Box::new(dialog),
                        ack: Some(Box::new(ack.clone())),
                    };
                    CallEvent::Answered {
                        ack,
                        answer: response.body.clone().into(),
                    }
                }
                Err(e) => {
                    self.state = State::Ended;
                    CallEvent::Failed {
                        status: response.status,
                        reason: format!("unusable answer: {e}"),
                    }
                }
            },
            // Whatever ends the INVITE after a cancel (the 487 we asked for, or a refusal that
            // crossed the CANCEL), the call is over and nobody is to retry it.
            (State::Inviting, 300..=699) if caller.cancelled => {
                self.state = State::Ended;
                CallEvent::Cancelled
            }
            (State::Inviting, 401 | 407) if !caller.authenticated => {
                match caller.authorize(response) {
                    Ok(request) => CallEvent::Send(request),
                    Err(reason) => self.fail(response, reason),
                }
            }
            (State::Inviting, 488) if caller.left_by.is_none() && caller.fallback.is_some() => {
                match caller.retry_with_fallback() {
                    Some(request) => CallEvent::Send(request),
                    None => self.fail(response, None),
                }
            }
            (State::Inviting, 422) => match caller.retry_too_small(response) {
                Some(request) => {
                    caller.provisional = false;
                    CallEvent::Send(request)
                }
                None => self.fail(response, None),
            },
            (State::Inviting, 300..=699) => self.fail(response, None),
            (State::Established { ack: Some(ack), .. }, 200..=299)
                if caller.is_for_invite(response) =>
            {
                CallEvent::ResendAck((**ack).clone())
            }
            // A copy of such a 2xx, or the 2xx of another fork.
            (State::Ended, 200..=299)
                if !caller.late_acks.is_empty() && caller.is_for_invite(response) =>
            {
                Dialog::from_uac(&caller.invite, response)
                    .map_or(CallEvent::Ignored, |dialog| caller.answered_late(dialog))
            }
            _ => CallEvent::Ignored,
        }
    }

    /// Whether our re-INVITE has no final response yet.
    pub fn reinvite_pending(&self) -> bool {
        self.own_reinvite.pending.is_some()
    }

    /// Whether [`reinvite`](Self::reinvite) would start one now.
    pub fn may_reinvite(&self) -> bool {
        matches!(self.state, State::Established { .. })
            && !self.reinvite_pending()
            && !self.incoming_reinvite.unfinished()
    }

    /// The session interval the call settled on, in seconds; 0 when there is no session timer.
    pub fn session_interval(&self) -> u32 {
        self.session.agreed.map_or(0, |a| a.interval)
    }

    /// Who sends the session refreshes: we, the far end, or nobody (no session timer).
    pub fn session_refresher(&self) -> RefreshBy {
        match self.session.agreed.map(|a| a.refresher) {
            Some(Side::Local) => RefreshBy::Local,
            Some(Side::Remote) => RefreshBy::Remote,
            None => RefreshBy::None,
        }
    }

    /// Whether we, as the refresher, owe a refresh at `now`: half the session interval has gone
    /// since it started and no other INVITE is in progress. Send it with
    /// [`reinvite`](Self::reinvite).
    pub fn session_refresh_due(&mut self, now: Instant) -> bool {
        self.session.anchor(now);
        self.may_reinvite() && self.session.refresh_at().is_some_and(|at| now >= at)
    }

    /// When the far end was to refresh and no refresh has come by the interval less the smaller
    /// of 32 s and a third of it, the session has expired: the call is over and the BYE to send
    /// is returned. Never for a session we refresh ourselves, or none.
    pub fn session_expired(&mut self, now: Instant) -> Option<Request> {
        self.session.anchor(now);
        if !self.session.expires_at().is_some_and(|at| now >= at) {
            return None;
        }
        self.bye()
    }

    /// The far end's re-INVITE got no ACK for its 2xx in 64*T1: the call is over, and the BYE to
    /// send is returned.
    fn reinvite_ack_timeout(&mut self, now: Instant) -> Option<Request> {
        let sent = self.incoming_reinvite.sent.as_ref()?;
        let State::Established { dialog, .. } = &mut self.state else {
            return None;
        };
        if sent.give_up > now {
            return None;
        }
        let bye = dialog.request(Method::Bye);
        self.state = State::Ended;
        self.incoming_reinvite.sent = None;
        Some(bye)
    }

    /// We are at `contact` from now on, over another connection: what was unfinished on the old one
    /// never ends. A re-INVITE of ours has no answer, one of the far end can have none of ours, and no
    /// ACK comes for a 2xx. The next [`reinvite`](Self::reinvite) tells the far end.
    pub fn moved(&mut self, contact: Uri) {
        match &mut self.role {
            Role::Caller(caller) => caller.cfg.contact = contact,
            Role::Callee(callee) => callee.contact = contact,
        }
        self.own_reinvite.pending = None;
        self.incoming_reinvite.waiting = None;
        self.incoming_reinvite.sent = None;
    }

    /// Our Contact value, as it goes on the wire.
    fn local_contact(&self) -> String {
        match &self.role {
            Role::Caller(caller) => format!("<{}>", caller.cfg.contact.as_str()),
            Role::Callee(callee) => format!("<{}>", callee.contact.as_str()),
        }
    }

    /// Start a re-INVITE with `body` as the offer (RFC 3261 section 14.1). The request has no
    /// Via; the caller may push more headers on it before sending.
    pub fn reinvite(&mut self, body: Bytes) -> Result<Request, ReinviteError> {
        if self.reinvite_pending() {
            return Err(ReinviteError::Pending);
        }
        let State::Established { dialog, .. } = &mut self.state else {
            return Err(ReinviteError::NotEstablished);
        };
        if self.incoming_reinvite.unfinished() {
            return Err(ReinviteError::RemotePending);
        }
        let contact = match &self.role {
            Role::Caller(caller) => format!("<{}>", caller.cfg.contact.as_str()),
            Role::Callee(callee) => format!("<{}>", callee.contact.as_str()),
        };
        let timer_headers = self.session.reinvite_headers();
        let mut headers = vec![
            ("Contact", contact.as_str()),
            ("Content-Type", "application/sdp"),
        ];
        headers.extend(timer_headers.iter().map(|(n, v)| (*n, v.as_str())));
        let request = dialog.request_with(Method::Invite, &headers, body);
        self.own_reinvite.pending = request.headers.cseq().ok().map(|c| c.seq);
        Ok(request)
    }

    /// Feed a response to our re-INVITE. `random` is any number the caller draws; a 491 turns it
    /// into the wait of section 14.1.
    pub fn handle_reinvite_response(&mut self, response: &Response, random: u32) -> ReinviteEvent {
        self.reinvite_outcome(response, random, None)
    }

    /// As [`handle_reinvite_response`](Self::handle_reinvite_response), with `now` as the instant
    /// the response arrived: a 2xx restarts the session interval then (RFC 4028 section 7.2).
    pub fn handle_reinvite_response_at(
        &mut self,
        response: &Response,
        random: u32,
        now: Instant,
    ) -> ReinviteEvent {
        self.reinvite_outcome(response, random, Some(now))
    }

    fn reinvite_outcome(
        &mut self,
        response: &Response,
        random: u32,
        now: Option<Instant>,
    ) -> ReinviteEvent {
        let State::Established { dialog, .. } = &mut self.state else {
            return ReinviteEvent::Ignored;
        };
        let Ok(cseq) = response.headers.cseq() else {
            return ReinviteEvent::Ignored;
        };
        if cseq.method != Method::Invite {
            return ReinviteEvent::Ignored;
        }
        let own = &mut self.own_reinvite;
        if let Some((seq, ack)) = &own.acked
            && *seq == cseq.seq
            && (200..=299).contains(&response.status)
        {
            return ReinviteEvent::ResendAck((**ack).clone());
        }
        if own.pending != Some(cseq.seq) {
            return ReinviteEvent::Ignored;
        }
        match response.status {
            200..=299 => {
                dialog.refresh_target(response);
                let ack = dialog.ack(cseq.seq);
                if let Some(config) = self.session.config() {
                    let agreed = session_timer::settle_from_2xx(
                        &response.headers,
                        config,
                        self.session.agreed,
                    );
                    self.session.set(agreed, now);
                }
                own.pending = None;
                own.acked = Some((cseq.seq, Box::new(ack.clone())));
                ReinviteEvent::Answered {
                    ack,
                    answer: response.body.clone().into(),
                }
            }
            100..=199 => ReinviteEvent::Ignored,
            491 => {
                own.pending = None;
                ReinviteEvent::Glare {
                    wait: glare_wait(matches!(self.role, Role::Caller(_)), random),
                }
            }
            status @ (481 | 408) => {
                let bye = dialog.request(Method::Bye);
                own.pending = None;
                self.state = State::Ended;
                ReinviteEvent::Ended { status, bye }
            }
            status => {
                if status == 422
                    && let Some(min_se) = session_timer::min_se(&response.headers)
                {
                    self.session.learn_min_se(min_se);
                }
                if let Some(now) = now {
                    self.session.refresh_failed(now);
                }
                own.pending = None;
                ReinviteEvent::Rejected {
                    status,
                    reason: response.reason.clone(),
                }
            }
        }
    }

    /// Our re-INVITE got no final response: its client transaction timed out. The call is over,
    /// as after a 408, and `bye` is to be sent anyway.
    pub fn reinvite_timed_out(&mut self) -> ReinviteEvent {
        let State::Established { dialog, .. } = &mut self.state else {
            return ReinviteEvent::Ignored;
        };
        if self.own_reinvite.pending.take().is_none() {
            return ReinviteEvent::Ignored;
        }
        let bye = dialog.request(Method::Bye);
        self.state = State::Ended;
        ReinviteEvent::Ended { status: 408, bye }
    }

    /// Answer a request from the far end. A BYE inside our dialog ends the call; a request that
    /// is not inside it is answered as [`outside_dialog`] would. An INVITE that changes the
    /// session comes back as an [`InDialogEvent::Reinvite`] with a `100 Trying`, and waits for
    /// [`answer_reinvite`](Self::answer_reinvite) or [`refuse_reinvite`](Self::refuse_reinvite).
    ///
    /// Outgoing: a BYE for the call that overtook its 2xx ends the call too. The INVITE is still
    /// unfinished then: give it up with [`cancel`](Self::cancel), and go on feeding its responses.
    pub fn handle_request(&mut self, request: &Request) -> InDialogReply {
        let keep = |response| InDialogReply {
            response,
            ended: false,
            event: None,
            unfinished: None,
        };
        if let (Role::Caller(caller), State::Inviting) = (&mut self.role, &self.state)
            && let Some(tag) = caller.bye_tag(request)
        {
            caller.left_by = Some(tag);
            return InDialogReply {
                ended: true,
                ..keep(reply(request, 200, "OK"))
            };
        }
        // Section 15.1.2 and 12.2.2: a BYE that matches the early dialog of an INVITE that still
        // rings ends the INVITE too (487), and is answered 200.
        if let (Role::Callee(_), State::Ringing { dialog }) = (&self.role, &mut self.state)
            && request.method == Method::Bye
        {
            if !dialog.matches(request) || !dialog.accept_remote_cseq(request) {
                return keep(outside_dialog(request));
            }
            let unfinished = self.respond(487, "Request Terminated", Bytes::new());
            self.state = State::Ended;
            return InDialogReply {
                response: reply(request, 200, "OK"),
                ended: true,
                event: None,
                unfinished: Some(unfinished),
            };
        }
        // Our 2xx to the first INVITE has no ACK yet: a re-INVITE now is section 14.2's clash.
        let first_unacked = matches!(self.state, State::Answering { .. });
        // The caller may hang up before its ACK has reached us.
        let (State::Established { dialog, .. } | State::Answering { dialog, .. }) = &mut self.state
        else {
            return keep(outside_dialog(request));
        };
        if !dialog.matches(request) {
            return keep(outside_dialog(request));
        }
        // Section 12.2.2: a CSeq that does not rise is an old or replayed request.
        if !dialog.accept_remote_cseq(request) {
            return keep(reply(request, 500, "Server Internal Error"));
        }
        match request.method {
            Method::Bye => {
                self.state = State::Ended;
                self.own_reinvite.pending = None;
                // Section 15.1.2: a request still without its final response gets a 487.
                let unfinished = self
                    .incoming_reinvite
                    .waiting
                    .take()
                    .map(|invite| reply(&invite, 487, "Request Terminated"));
                self.incoming_reinvite.sent = None;
                InDialogReply {
                    response: reply(request, 200, "OK"),
                    ended: true,
                    event: None,
                    unfinished,
                }
            }
            Method::Invite if first_unacked || self.incoming_reinvite.unfinished() => {
                keep(busy(request))
            }
            // Section 14.2: both sides sent a re-INVITE at once.
            Method::Invite if self.own_reinvite.pending.is_some() => {
                keep(reply(request, 491, "Request Pending"))
            }
            Method::Invite
                if let Offer::TooSmall { min_se } =
                    session_timer::answer_request(&request.headers, self.session.config())
                    && !request.body.is_empty() =>
            {
                // Section 6: the interval is under what we take.
                let mut refusal = reply(request, 422, "Session Interval Too Small");
                refusal.headers.push("Min-SE", min_se.to_string());
                keep(refusal)
            }
            Method::Invite if !request.body.is_empty() => {
                if let Some(min_se) = session_timer::min_se(&request.headers)
                    && self.session.config().is_some()
                {
                    self.session.learn_min_se(min_se);
                }
                // A target refresh request: its Contact is the new remote target (section 12.2.2).
                dialog.refresh_target(&Response {
                    status: 200,
                    reason: String::new(),
                    headers: request.headers.clone(),
                    body: Bytes::new(),
                });
                self.incoming_reinvite.waiting = Some(request.clone());
                InDialogReply {
                    response: reply(request, 100, "Trying"),
                    ended: false,
                    event: Some(InDialogEvent::Reinvite {
                        offer: request.body.clone().into(),
                    }),
                    unfinished: None,
                }
            }
            Method::Invite => keep(reply(request, 488, "Not Acceptable Here")),
            Method::Options => keep(reply(request, 200, "OK")),
            _ => keep(reply(request, 405, "Method Not Allowed")),
        }
    }

    /// The far end's re-INVITE was handed up: answer its offer with 200 and `body`. Returns the
    /// 2xx, which [`poll_retransmit`](Self::poll_retransmit) repeats until the ACK.
    pub fn answer_reinvite(
        &mut self,
        body: Bytes,
        now: Instant,
    ) -> Result<Response, ReinviteAnswerError> {
        self.answer_reinvite_with(body, &[], now)
    }

    /// As [`answer_reinvite`](Self::answer_reinvite) with `headers` (name and value) on the 2xx,
    /// which the repeats carry too.
    pub fn answer_reinvite_with(
        &mut self,
        body: Bytes,
        headers: &[(&str, &str)],
        now: Instant,
    ) -> Result<Response, ReinviteAnswerError> {
        let State::Established { .. } = &self.state else {
            return Err(ReinviteAnswerError::NoRequest);
        };
        let request = self
            .incoming_reinvite
            .waiting
            .take()
            .ok_or(ReinviteAnswerError::NoRequest)?;
        let mut ok = reply(&request, 200, "OK");
        let mut kept = Headers::new();
        for (name, value) in ok.headers.iter().filter(|(n, _)| *n != "Content-Length") {
            kept.push(name, value);
        }
        ok.headers = kept;
        ok.headers.push("Contact", self.local_contact());
        ok.headers.push("Content-Type", "application/sdp");
        for (name, value) in headers {
            ok.headers.push(*name, *value);
        }
        if self.session.config().is_some() {
            match session_timer::answer_request(&request.headers, self.session.config()) {
                Offer::Timer {
                    interval,
                    refresher,
                } => {
                    for (name, value) in session_timer::response_headers(interval, refresher) {
                        ok.headers.push(name, value);
                    }
                    let side = match refresher {
                        Refresher::Uac => Side::Remote,
                        Refresher::Uas => Side::Local,
                    };
                    self.session.set(
                        Some(Agreed {
                            interval,
                            refresher: side,
                        }),
                        Some(now),
                    );
                }
                // Section 9: a request that asks for none leaves the session without one.
                Offer::None | Offer::TooSmall { .. } => self.session.set(None, Some(now)),
            }
        }
        ok.headers.push("Content-Length", body.len().to_string());
        ok.body = body;
        let incoming = &mut self.incoming_reinvite;
        incoming.sent = Some(SentOk {
            cseq: request.headers.cseq().map_or(0, |c| c.seq),
            ok: ok.clone(),
            repeat: (!incoming.reliable).then(|| (now + incoming.timers.t1, incoming.timers.t1)),
            give_up: now + incoming.timers.t1 * 64,
        });
        Ok(ok)
    }

    /// The far end's re-INVITE was handed up: refuse it with `status` (300 to 699), for an offer
    /// we cannot take. The session stays as it was.
    pub fn refuse_reinvite(
        &mut self,
        status: u16,
        reason: &str,
    ) -> Result<Response, ReinviteAnswerError> {
        if !(300..=699).contains(&status) {
            return Err(ReinviteAnswerError::NotAFailure);
        }
        let request = self
            .incoming_reinvite
            .waiting
            .take()
            .ok_or(ReinviteAnswerError::NoRequest)?;
        Ok(reply(&request, status, reason))
    }

    /// Set the timers and the reliability of the transport the 2xx to the far end's re-INVITE
    /// travels on (RFC 3261 section 13.3.1.4). A callee takes these from
    /// [`incoming_with`](Self::incoming_with); a caller has the defaults of an unreliable
    /// transport until told otherwise.
    pub fn set_transport(&mut self, timers: Timers, reliable: bool) {
        self.incoming_reinvite.timers = timers;
        self.incoming_reinvite.reliable = reliable;
    }

    /// Outgoing: cancel the INVITE in flight (RFC 3261 section 9.1). `via` is the top Via the
    /// INVITE went out with (the driver adds it; the CANCEL must carry exactly it).
    pub fn cancel(&mut self, via: &str) -> Option<Request> {
        let Role::Caller(caller) = &mut self.role else {
            return None;
        };
        if !matches!(self.state, State::Inviting) || caller.cancelled {
            return None;
        }
        caller.cancelled = true;
        if caller.provisional {
            return Some(cancel_for(&caller.invite, via));
        }
        // Section 9.1: no CANCEL before a provisional response.
        caller.held_via = Some(via.to_string());
        None
    }

    /// Hang up: the BYE to send, once. `None` before the call is established or after it ended.
    pub fn bye(&mut self) -> Option<Request> {
        let State::Established { dialog, .. } = &mut self.state else {
            return None;
        };
        let bye = dialog.request(Method::Bye);
        self.state = State::Ended;
        self.own_reinvite.pending = None;
        let incoming = &mut self.incoming_reinvite;
        incoming.unfinished_487 = incoming
            .waiting
            .take()
            .map(|invite| reply(&invite, 487, "Request Terminated"));
        incoming.sent = None;
        Some(bye)
    }

    /// After our own [`bye`](Self::bye): the 487 for a re-INVITE of the far end that had no final
    /// response (RFC 3261 section 15.1.2), once.
    pub fn take_unfinished(&mut self) -> Option<Response> {
        self.incoming_reinvite.unfinished_487.take()
    }

    fn fail(&mut self, response: &Response, reason: Option<String>) -> CallEvent {
        self.state = State::Ended;
        CallEvent::Failed {
            status: response.status,
            reason: reason.unwrap_or_else(|| response.reason.clone()),
        }
    }

    /// A response to the incoming INVITE with our tag, our Contact and the route back.
    fn respond(&self, status: u16, reason: &str, body: Bytes) -> Response {
        let Role::Callee(callee) = &self.role else {
            return Response {
                status,
                reason: reason.to_string(),
                headers: Headers::new(),
                body,
            };
        };
        let invite = &callee.invite;
        let to = match &self.state {
            State::Ringing { dialog }
            | State::Answering { dialog, .. }
            | State::Established { dialog, .. } => dialog.local().to_string(),
            _ => invite.headers.get("To").unwrap_or_default().to_string(),
        };
        let mut h = Headers::new();
        for name in ["Via", "Record-Route"] {
            for value in invite.headers.get_all(name) {
                h.push(name, value);
            }
        }
        for name in ["From", "Call-ID", "CSeq"] {
            if let Some(value) = invite.headers.get(name) {
                h.push(name, value);
            }
        }
        h.push("To", to);
        h.push("Contact", format!("<{}>", callee.contact.as_str()));
        if !body.is_empty() {
            h.push("Content-Type", "application/sdp");
        }
        h.push("Content-Length", body.len().to_string());
        Response {
            status,
            reason: reason.to_string(),
            headers: h,
            body,
        }
    }
}

impl Caller {
    /// The session timer we ask for, when it is on.
    fn timer(&self) -> Option<SessionTimerConfig> {
        self.timer
    }

    /// A 422 (RFC 4028 section 7.3): the same INVITE once more, asking for the `Min-SE` the
    /// response names. Credentials are asked for again by the server, if it wants them. `None`
    /// when there is nothing to retry: no timer asked for, a retry already made, or no usable
    /// `Min-SE`.
    fn retry_too_small(&mut self, response: &Response) -> Option<Request> {
        let timer = self.timer.as_mut()?;
        let min_se = response
            .headers
            .get("Min-SE")
            .and_then(|v| v.split(';').next()?.trim().parse::<u32>().ok())
            .filter(|m| *m > 0)?;
        if self.retried_too_small {
            return None;
        }
        self.retried_too_small = true;
        timer.min_se = timer.min_se.max(min_se);
        timer.interval = min_se.max(timer.min_se);
        self.authenticated = false;
        Some(self.build_invite())
    }

    /// The INVITE with the other offer, once. The server may challenge it anew.
    fn retry_with_fallback(&mut self) -> Option<Request> {
        self.offer = self.fallback.take()?;
        self.authenticated = false;
        self.provisional = false;
        Some(self.build_invite())
    }

    /// A far end answered a call that was given up (section 13.2.2.4): each gets its ACK, and the
    /// first time its BYE, unless it has hung up by itself.
    fn answered_late(&mut self, mut dialog: Dialog) -> CallEvent {
        let tag = dialog.remote_tag().to_string();
        if let Some((_, ack)) = self.late_acks.iter().find(|(known, _)| *known == tag) {
            return CallEvent::ResendAck(ack.clone());
        }
        let ack = self.build_ack(&dialog);
        let left = self.left_by.as_ref() == Some(&tag);
        self.late_acks.push((tag, ack.clone()));
        if left {
            return CallEvent::ResendAck(ack);
        }
        let bye = dialog.request(Method::Bye);
        CallEvent::HungUp { ack, bye }
    }

    /// When `request` is a BYE for this call: the far end's tag. We do not know it before the
    /// 2xx, but only who got our INVITE knows its Call-ID and our tag, and the called side may
    /// send a BYE only after its 2xx (section 15).
    fn bye_tag(&self, request: &Request) -> Option<String> {
        let h = &request.headers;
        let ours = request.method == Method::Bye
            && h.call_id() == Some(self.cfg.call_id.as_str())
            && h.to().ok()?.tag() == Some(self.cfg.from_tag.as_str());
        let from = h.from().ok()?;
        from.tag().filter(|_| ours).map(str::to_string)
    }

    fn is_for_invite(&self, response: &Response) -> bool {
        response
            .headers
            .cseq()
            .is_ok_and(|c| c.seq == self.cseq && c.method == Method::Invite)
    }

    fn build_invite(&mut self) -> Request {
        self.cseq += 1;
        let mut h = Headers::new();
        h.push(
            "From",
            format!(
                "<sip:{}@{}>;tag={}",
                self.cfg.user,
                uri_host(&self.cfg.domain),
                self.cfg.from_tag
            ),
        );
        h.push("To", format!("<{}>", self.target.as_str()));
        h.push("Call-ID", self.cfg.call_id.clone());
        h.push("CSeq", format!("{} INVITE", self.cseq));
        h.push("Max-Forwards", "70");
        h.push("Contact", format!("<{}>", self.cfg.contact.as_str()));
        if let Some(timer) = self.timer() {
            for (name, value) in session_timer::request_headers(timer.interval, timer.min_se) {
                h.push(name, value);
            }
        }
        h.push("Content-Type", "application/sdp");
        h.push("Content-Length", self.offer.len().to_string());
        self.invite = Request {
            method: Method::Invite,
            uri: self.target.clone(),
            headers: h,
            body: self.offer.0.clone(),
        };
        self.invite.clone()
    }

    /// The ACK for the 2xx. It repeats the INVITE's credentials (section 22.1).
    fn build_ack(&self, dialog: &Dialog) -> Request {
        let mut ack = dialog.ack(self.cseq);
        for name in ["Authorization", "Proxy-Authorization"] {
            if let Some(value) = self.invite.headers.get(name) {
                ack.headers.push(name, value);
            }
        }
        ack
    }

    /// Rebuild the INVITE with the challenge's credentials and a new CSeq. The error is the
    /// reason to report, when there is a better one than the response's.
    fn authorize(&mut self, response: &Response) -> Result<Request, Option<String>> {
        let proxy = response.status == 407;
        let challenges = if proxy {
            response.headers.proxy_authenticate()
        } else {
            response.headers.www_authenticate()
        }
        .map_err(|_| None)?;
        let challenge = challenges
            .iter()
            .filter(|c| c.scheme.eq_ignore_ascii_case("Digest"))
            .find_map(|c| DigestChallenge::try_from(c).ok())
            .ok_or(None)?;
        let creds = Credentials {
            username: self.cfg.user.clone(),
            password: self.cfg.password.clone(),
        };
        let value = authorize(
            &challenge,
            &creds,
            &Method::Invite,
            &self.target,
            &self.cfg.cnonce,
            1,
        )
        .map_err(|e| match e {
            DigestError::ControlCharacter(f) => Some(format!("challenge {e} ({f})")),
            _ => None,
        })?;
        let mut request = self.build_invite();
        request.headers.push(
            if proxy {
                "Proxy-Authorization"
            } else {
                "Authorization"
            },
            value,
        );
        self.invite = request.clone();
        self.authenticated = true;
        // A new transaction: the responses of the first INVITE do not count for it.
        self.provisional = false;
        Ok(request)
    }
}

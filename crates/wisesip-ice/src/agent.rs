//! An ICE agent for one data stream (RFC 8445): it checks which pairs of our addresses and the far
//! end's work, and both ends agree on one of them for each component.
//!
//! Regular nomination, as `ice2` asks: the controlling side picks a pair that has worked and says so
//! in one more check. The far end's answer to our candidates must be known at the start; checks that
//! came before it wait in the socket.
//!
//! On a chosen pair the far end is asked every few seconds whether it still wants what we send
//! (RFC 7675). The controlling side repeats its choice there, for a far end that has begun again.

use crate::stun::{BINDING, attr};
use crate::{Builder, Class, IntegrityError, Message, Timing, TransactionId};
use std::{
    collections::VecDeque,
    fmt,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

/// The time between two new checks (Ta, RFC 8445 section 14.2).
pub const PACING: Duration = Duration::from_millis(50);
/// How long the controlling side waits for a better pair after the first one that works.
const BETTER_PAIR: Duration = Duration::from_millis(300);
/// The longest time a check takes to fail, and the shortest before ICE does (RFC 8863).
const PATIENCE: Duration = Duration::from_millis(39_500);
/// Media may be sent for so long after the far end's last answer (RFC 7675 section 5.1).
const CONSENT: Duration = Duration::from_secs(30);
/// The most pairs we keep (RFC 8445 section 6.1.2.5).
const MAX_PAIRS: usize = 100;
/// Answers that wait to be sent; the far end sends its check again if we drop one.
const MAX_ANSWERS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Chooses the pairs: who made the first offer, unless the far end is lite.
    Controlling,
    Controlled,
}

impl Role {
    fn other(self) -> Role {
        match self {
            Role::Controlling => Role::Controlled,
            Role::Controlled => Role::Controlling,
        }
    }
}

/// How a candidate's address was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Host,
    ServerReflexive,
    PeerReflexive,
    Relayed,
}

impl Kind {
    /// The priority of a candidate of this kind (RFC 8445 section 5.1.2.1). `preference` orders the
    /// addresses of one kind; with a single address it is 65535.
    pub fn priority(self, preference: u16, component: u8) -> u32 {
        let kind: u32 = match self {
            Kind::Host => 126,
            Kind::PeerReflexive => 110,
            Kind::ServerReflexive => 100,
            Kind::Relayed => 0,
        };
        kind << 24 | u32::from(preference) << 8 | (256 - u32::from(component))
    }
}

/// An address where a stream may be received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Equal for candidates that will probably work, or not, together.
    pub foundation: String,
    /// 1 for RTP, or for both on one port; 2 for RTCP.
    pub component: u8,
    pub priority: u32,
    pub address: SocketAddr,
    pub kind: Kind,
    /// For one that is not a host's: the address it was made from.
    pub related: Option<SocketAddr>,
}

/// What one side signs its answers with, and the far end its checks. From the SDP.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    pub ufrag: String,
    pub password: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("ufrag", &self.ufrag)
            .finish_non_exhaustive()
    }
}

/// Our side.
pub struct Config {
    pub role: Role,
    pub credentials: Credentials,
    /// Random. The larger one wins when both sides think they have the same role.
    pub tie_breaker: u64,
    /// Each address is that of a socket, or a relayed one: what we can send from.
    pub candidates: Vec<Candidate>,
    /// Makes a random transaction id for each check.
    pub transactions: Box<dyn FnMut() -> TransactionId + Send>,
}

/// The far end, as its SDP describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub credentials: Credentials,
    pub candidates: Vec<Candidate>,
    /// It only answers checks, so we choose.
    pub lite: bool,
}

/// What to do now.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Send this from the socket at `from`, and ask again at once.
    Send {
        from: SocketAddr,
        to: SocketAddr,
        datagram: Vec<u8>,
    },
    /// Nothing before this time, or at all, unless a datagram arrives.
    Wait(Option<Instant>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Checking,
    /// Every component has its pair.
    Connected,
    /// No pair works. A check of the far end that arrives later starts it again.
    Failed,
}

/// A pair that both sides chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    /// The socket to send from.
    pub base: SocketAddr,
    /// Our address as the far end sees it: not the same as `base` behind a NAT.
    pub local: SocketAddr,
    pub remote: SocketAddr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Frozen,
    Waiting,
    Trying,
    Succeeded,
    Failed,
}

struct Check {
    component: u8,
    base: SocketAddr,
    local_priority: u32,
    remote: SocketAddr,
    remote_priority: u32,
    /// Of our candidate and the far end's; a peer-reflexive one has no other like it.
    foundation: (String, String),
    phase: Phase,
    /// The far end, which controls, chose this pair.
    chosen_by_far: bool,
    /// Our address in the answer, once there was one.
    mapped: Option<SocketAddr>,
    /// When the latest answer came.
    answered: Option<Instant>,
    /// Both sides know that this pair is chosen.
    nominated: bool,
}

struct Transaction {
    id: TransactionId,
    check: usize,
    role: Role,
    nominates: bool,
    request: Vec<u8>,
    sent: u32,
    wait: Duration,
    due: Instant,
    /// Another check of the pair took its place: an answer still counts, but it is not sent again,
    /// and no answer means nothing.
    cancelled: bool,
}

/// The consent of the far end to what we send on the chosen pair of this component.
struct Consent {
    component: u8,
    /// When to ask for it again.
    next: Instant,
    /// It was withdrawn, or not renewed in time. Only another agent can get it back.
    ended: bool,
}

/// A check for consent. It is sent once.
struct Asked {
    id: TransactionId,
    check: usize,
    role: Role,
    at: Instant,
}

pub struct Agent {
    config: Config,
    far: Credentials,
    role: Role,
    started: Instant,
    /// Highest local and remote priority first, as far as they were known at the start.
    checks: Vec<Check>,
    /// Pairs to check before any other, and whether that check nominates.
    triggered: VecDeque<(usize, bool)>,
    transactions: Vec<Transaction>,
    answers: VecDeque<(SocketAddr, SocketAddr, Vec<u8>)>,
    next_check: Instant,
    /// When the first pair of a component worked.
    worked: Vec<(u8, Instant)>,
    failed: bool,
    consents: Vec<Consent>,
    asked: Vec<Asked>,
    /// See [`Agent::has_contact`].
    contact: bool,
}

/// A STUN server may see the address of an IPv6 packet with a scope or a flow label; those do not
/// tell addresses apart here.
fn plain(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip(), address.port())
}

fn link_local(address: SocketAddr) -> bool {
    matches!(address.ip(), IpAddr::V6(ip) if ip.is_unicast_link_local())
}

impl Agent {
    pub fn new(config: Config, far: Remote, now: Instant) -> Agent {
        let mut checks: Vec<Check> = Vec::new();
        for ours in &config.candidates {
            for theirs in &far.candidates {
                let (base, remote) = (plain(ours.address), plain(theirs.address));
                if ours.component == theirs.component
                    && base.is_ipv4() == remote.is_ipv4()
                    && link_local(base) == link_local(remote)
                    && remote.port() != 0
                {
                    checks.push(Check {
                        component: ours.component,
                        base,
                        local_priority: ours.priority,
                        remote,
                        remote_priority: theirs.priority,
                        foundation: (ours.foundation.clone(), theirs.foundation.clone()),
                        phase: Phase::Frozen,
                        chosen_by_far: false,
                        mapped: None,
                        answered: None,
                        nominated: false,
                    });
                }
            }
        }
        let role = if far.lite {
            Role::Controlling
        } else {
            config.role
        };
        checks.sort_by_key(|check| std::cmp::Reverse(check.priority(role)));
        // The same two addresses twice, as when a candidate is listed as two kinds: once is enough.
        let mut seen = std::collections::HashSet::new();
        checks.retain(|check| seen.insert((check.base, check.remote)));
        checks.truncate(MAX_PAIRS);
        // The first of each foundation: the lowest component, then the highest priority.
        let mut order: Vec<usize> = (0..checks.len()).collect();
        order.sort_by_key(|i| checks[*i].component);
        let mut begun = std::collections::HashSet::new();
        for i in order {
            if begun.insert(checks[i].foundation.clone()) {
                checks[i].phase = Phase::Waiting;
            }
        }
        Agent {
            config,
            far: far.credentials,
            role,
            started: now,
            checks,
            triggered: VecDeque::new(),
            transactions: Vec::new(),
            answers: VecDeque::new(),
            next_check: now,
            worked: Vec::new(),
            failed: false,
            consents: Vec::new(),
            asked: Vec::new(),
            contact: false,
        }
    }

    /// Our user name.
    pub fn ufrag(&self) -> &str {
        &self.config.credentials.ufrag
    }

    pub fn role(&self) -> Role {
        self.role
    }

    /// The addresses of our sockets.
    pub fn bases(&self) -> Vec<SocketAddr> {
        let mut all: Vec<SocketAddr> = Vec::new();
        for candidate in &self.config.candidates {
            if !all.contains(&candidate.address) {
                all.push(candidate.address);
            }
        }
        all
    }

    pub fn state(&self) -> State {
        let mut components = self.checks.iter().map(|check| check.component).peekable();
        if components.peek().is_some() && components.all(|c| self.chosen(c).is_some()) {
            State::Connected
        } else if self.failed {
            State::Failed
        } else {
            State::Checking
        }
    }

    /// The pair for this component, once there is one. It can still change to one of a higher
    /// priority when the far end chooses more than one, as RFC 5245 allowed.
    pub fn selected(&self, component: u8) -> Option<Pair> {
        let check = &self.checks[self.chosen(component)?];
        Some(Pair {
            base: check.base,
            local: check.mapped?,
            remote: check.remote,
        })
    }

    /// Whether we may send to the chosen pair of this component: there is one, and the far end has
    /// answered on it in the last 30 s and not refused.
    pub fn has_consent(&self, component: u8) -> bool {
        let ended = |c: &Consent| c.component == component && c.ended;
        self.chosen(component).is_some() && !self.consents.iter().any(ended)
    }

    /// When the far end last answered on the chosen pair of this component.
    pub fn answered(&self, component: u8) -> Option<Instant> {
        self.checks[self.chosen(component)?].answered
    }

    /// Whether the far end's agent has shown itself: it has made a check, or answered one of ours.
    pub fn has_contact(&self) -> bool {
        self.contact
    }

    /// Tell the far end what we chose once more, until it answers, if we are the one that chooses. It
    /// may have begun again: some do when a description lists other candidates than the one before.
    pub fn affirm(&mut self) {
        if self.role != Role::Controlling {
            return;
        }
        for i in 0..self.consents.len() {
            let component = self.consents[i].component;
            if self.has_consent(component)
                && let Some(chosen) = self.chosen(component)
                && !self.triggered.contains(&(chosen, true))
            {
                self.triggered.push_back((chosen, true));
            }
        }
    }

    /// Whether the far end is at `address`: one of its candidates, or where a check signed with the
    /// password came from.
    pub fn knows(&self, address: SocketAddr) -> bool {
        let address = plain(address);
        self.checks.iter().any(|check| check.remote == address)
    }

    fn chosen(&self, component: u8) -> Option<usize> {
        self.best(component, |check| check.nominated)
    }

    fn best(&self, component: u8, wanted: impl Fn(&Check) -> bool) -> Option<usize> {
        (0..self.checks.len())
            .filter(|i| self.checks[*i].component == component && wanted(&self.checks[*i]))
            .max_by_key(|i| self.checks[*i].priority(self.role))
    }

    /// Whether this pair is still worth a check: none is chosen for its component, or the far end
    /// chose this one and it is better.
    fn matters(&self, check: usize) -> bool {
        let wanted = &self.checks[check];
        self.chosen(wanted.component).is_none_or(|chosen| {
            wanted.chosen_by_far
                && !wanted.nominated
                && wanted.priority(self.role) > self.checks[chosen].priority(self.role)
        })
    }

    pub fn poll(&mut self, now: Instant) -> Step {
        if let Some((from, to, datagram)) = self.answers.pop_front() {
            return Step::Send { from, to, datagram };
        }
        self.drop_needless();
        if let Some(step) = self.repeat(now) {
            return step;
        }
        self.nominate(now);
        if now >= self.next_check
            && let Some((check, nominates)) = self.next()
        {
            self.next_check = now + PACING;
            return self.start(check, nominates, now);
        }
        if let Some(step) = self.ask(now) {
            return step;
        }
        let connected = self.state() == State::Connected;
        if !connected && !self.busy() && now >= self.started + PATIENCE {
            self.failed = true;
        }
        let consents = self.consents.iter().filter(|c| !c.ended);
        let consents = consents.map(|c| match self.answered(c.component) {
            Some(answered) => c.next.min(answered + CONSENT),
            None => c.next,
        });
        if self.failed && !self.busy() {
            return Step::Wait(consents.min());
        }
        let checks = self.has_next().then_some(self.next_check);
        let repeats = self.transactions.iter().map(|t| t.due);
        let choices = self.choice_due(now);
        let patience =
            (!connected && now < self.started + PATIENCE).then_some(self.started + PATIENCE);
        let next = checks
            .into_iter()
            .chain(consents)
            .chain(repeats)
            .chain(choices)
            .chain(patience);
        Step::Wait(next.min())
    }

    /// The next check for consent that is due.
    fn ask(&mut self, now: Instant) -> Option<Step> {
        self.asked.retain(|asked| now < asked.at + CONSENT);
        let mut components: Vec<u8> = self.worked.iter().map(|(c, _)| *c).collect();
        components.retain(|c| self.chosen(*c).is_some());
        for component in components {
            let known = self.consents.iter().position(|c| c.component == component);
            let at = known.unwrap_or_else(|| {
                self.consents.push(Consent {
                    component,
                    next: now + consent_wait((self.config.transactions)()),
                    ended: false,
                });
                self.consents.len() - 1
            });
            self.expire(now);
            if !self.consents[at].ended && now >= self.consents[at].next {
                let check = self.chosen(component)?;
                let nominates = self.role == Role::Controlling;
                let (id, request) = self.request_for(check, nominates);
                self.consents[at].next = now + consent_wait(id);
                self.asked.push(Asked {
                    id,
                    check,
                    role: self.role,
                    at: now,
                });
                return Some(Step::Send {
                    from: self.checks[check].base,
                    to: self.checks[check].remote,
                    datagram: request,
                });
            }
        }
        None
    }

    /// End the consent that the far end has not renewed for 30 s. No later answer brings it back.
    fn expire(&mut self, now: Instant) {
        for i in 0..self.consents.len() {
            let answered = self.answered(self.consents[i].component);
            self.consents[i].ended |= answered.is_none_or(|at| now >= at + CONSENT);
        }
    }

    /// Whether this check tells the far end again what we chose.
    fn affirms(&self, check: usize, nominates: bool) -> bool {
        let check = &self.checks[check];
        nominates && check.nominated && self.has_consent(check.component)
    }

    /// Forget the checks that a chosen pair makes needless.
    fn drop_needless(&mut self) {
        let mut transactions = std::mem::take(&mut self.transactions);
        transactions.retain(|t| self.matters(t.check) || self.affirms(t.check, t.nominates));
        self.transactions = transactions;
        let mut triggered = std::mem::take(&mut self.triggered);
        triggered.retain(|(check, chosen)| self.matters(*check) || self.affirms(*check, *chosen));
        self.triggered = triggered;
        // They must not keep the frozen pairs of another component waiting for them either.
        for i in 0..self.checks.len() {
            if self.checks[i].phase != Phase::Succeeded && !self.matters(i) {
                self.checks[i].phase = Phase::Failed;
            }
        }
    }

    /// Whether a check is under way or still to be made.
    fn busy(&self) -> bool {
        self.has_next() || self.transactions.iter().any(|t| !t.cancelled)
    }

    fn has_next(&self) -> bool {
        !self.triggered.is_empty() || self.ordinary().is_some()
    }

    /// The next check that nothing triggered: the best waiting pair, or else the best frozen one whose
    /// foundation nobody is trying (RFC 8445 section 6.1.4.2).
    fn ordinary(&self) -> Option<usize> {
        let open = |i: &usize| self.chosen(self.checks[*i].component).is_none();
        let best = |i: &usize| self.checks[*i].priority(self.role);
        let of = |phase| (0..self.checks.len()).filter(move |i| self.checks[*i].phase == phase);
        let waiting = of(Phase::Waiting)
            .filter(|i| !self.triggered.iter().any(|(t, _)| t == i))
            .filter(open)
            .max_by_key(best);
        waiting.or_else(|| {
            of(Phase::Frozen)
                .filter(open)
                .filter(|i| {
                    !self.checks.iter().any(|check| {
                        check.foundation == self.checks[*i].foundation
                            && matches!(check.phase, Phase::Waiting | Phase::Trying)
                    })
                })
                .max_by_key(best)
        })
    }

    fn next(&mut self) -> Option<(usize, bool)> {
        self.triggered
            .pop_front()
            .or_else(|| self.ordinary().map(|check| (check, false)))
    }

    fn start(&mut self, index: usize, nominates: bool, now: Instant) -> Step {
        let nominates = nominates && self.role == Role::Controlling;
        if self.checks[index].phase != Phase::Succeeded {
            self.checks[index].phase = Phase::Trying;
        }
        let active = self
            .checks
            .iter()
            .filter(|check| matches!(check.phase, Phase::Waiting | Phase::Trying));
        let timing = Timing::default();
        let wait = timing.first_wait.max(PACING * active.count() as u32);
        let (id, request) = self.request_for(index, nominates);
        let check = &self.checks[index];
        let step = Step::Send {
            from: check.base,
            to: check.remote,
            datagram: request.clone(),
        };
        self.transactions.push(Transaction {
            id,
            check: index,
            role: self.role,
            nominates,
            request,
            sent: 1,
            wait: wait * 2,
            due: now + wait,
            cancelled: false,
        });
        step
    }

    /// A new check of this pair, and its transaction.
    fn request_for(&mut self, index: usize, nominates: bool) -> (TransactionId, Vec<u8>) {
        let id = (self.config.transactions)();
        let check = &self.checks[index];
        let user = format!("{}:{}", self.far.ufrag, self.config.credentials.ufrag);
        // What the priority would be if the far end learns a new address of ours from this check.
        let priority =
            Kind::PeerReflexive.priority(0, 0) & 0xff00_0000 | check.local_priority & 0x00ff_ffff;
        let role = match self.role {
            Role::Controlling => attr::ICE_CONTROLLING,
            Role::Controlled => attr::ICE_CONTROLLED,
        };
        let mut request = Builder::new(Class::Request, BINDING, id)
            .attribute(attr::USERNAME, user.as_bytes())
            .attribute(attr::PRIORITY, &priority.to_be_bytes())
            .attribute(role, &self.config.tie_breaker.to_be_bytes());
        if nominates {
            request = request.attribute(attr::USE_CANDIDATE, &[]);
        }
        let request = request
            .finish(Some(self.far.password.as_bytes()), true)
            .expect("the names of both sides fit");
        (id, request)
    }

    /// Send again what is due, and give up what was sent often enough.
    fn repeat(&mut self, now: Instant) -> Option<Step> {
        let timing = Timing::default();
        while let Some(at) = self.transactions.iter().position(|t| t.due <= now) {
            let t = &mut self.transactions[at];
            if t.sent < timing.requests && !t.cancelled {
                t.sent += 1;
                if t.sent == timing.requests {
                    t.due = now + timing.first_wait * timing.last_wait;
                } else {
                    t.due = now + t.wait;
                    t.wait *= 2;
                }
                let check = &self.checks[t.check];
                return Some(Step::Send {
                    from: check.base,
                    to: check.remote,
                    datagram: t.request.clone(),
                });
            }
            let t = self.transactions.swap_remove(at);
            if !t.cancelled {
                self.fail(t.check);
            }
        }
        None
    }

    /// This pair does not work (any more).
    fn fail(&mut self, check: usize) {
        let check = &mut self.checks[check];
        if !check.nominated {
            check.phase = Phase::Failed;
            check.mapped = None;
            check.chosen_by_far = false;
        }
    }

    /// The best pair that works, if this component waits for our choice and none was made.
    fn to_choose(&self, component: u8) -> Option<usize> {
        let undecided = self.role == Role::Controlling
            && self.chosen(component).is_none()
            && !self
                .triggered
                .iter()
                .map(|(check, nominates)| (*check, *nominates))
                .chain(self.transactions.iter().map(|t| (t.check, t.nominates)))
                .any(|(check, nominates)| nominates && self.checks[check].component == component);
        undecided
            .then(|| self.best(component, |check| check.phase == Phase::Succeeded))
            .flatten()
    }

    /// When we choose for this component: at once if no better pair can still work, or a little
    /// after the first that did.
    fn chooses_at(&self, component: u8, best: usize) -> Option<Instant> {
        let than = self.checks[best].priority(self.role);
        let better = |check: &Check| {
            check.priority(self.role) > than
                && matches!(check.phase, Phase::Frozen | Phase::Waiting | Phase::Trying)
        };
        let since = self.worked.iter().find(|(c, _)| *c == component)?.1;
        let wait = self.best(component, better).is_some();
        Some(if wait { since + BETTER_PAIR } else { since })
    }

    fn choice_due(&self, now: Instant) -> Vec<Instant> {
        self.worked
            .iter()
            .filter_map(|(component, _)| self.chooses_at(*component, self.to_choose(*component)?))
            .filter(|at| *at > now)
            .collect()
    }

    fn nominate(&mut self, now: Instant) {
        for i in 0..self.worked.len() {
            let component = self.worked[i].0;
            if let Some(best) = self.to_choose(component)
                && self.chooses_at(component, best).is_some_and(|at| now >= at)
            {
                self.triggered.push_back((best, true));
            }
        }
    }

    /// Check this pair again before the others (RFC 8445 section 7.3.1.4).
    fn trigger(&mut self, index: usize) {
        for t in &mut self.transactions {
            if t.check == index {
                t.cancelled = true;
            }
        }
        self.checks[index].phase = Phase::Waiting;
        if !self.triggered.iter().any(|(check, _)| *check == index) {
            self.triggered.push_back((index, false));
        }
        self.failed = false;
    }

    fn switch_role(&mut self) {
        self.role = self.role.other();
        for check in &mut self.checks {
            check.chosen_by_far = false;
        }
        for (_, nominates) in &mut self.triggered {
            *nominates = false;
        }
        for t in &mut self.transactions {
            t.nominates = false;
        }
    }

    /// A STUN message that came from `from` to our socket at `base`. Anything that is not a check or
    /// an answer of the far end's agent changes nothing.
    pub fn receive(&mut self, base: SocketAddr, from: SocketAddr, datagram: &[u8], now: Instant) {
        let (base, from) = (plain(base), plain(from));
        let Ok(message) = Message::parse(datagram) else {
            return;
        };
        if message.method() != BINDING || !message.has_fingerprint() {
            return;
        }
        // Before the message counts: it may be the answer that came too late.
        self.expire(now);
        match message.class() {
            Class::Request => {
                if let Some(answer) = self.request(base, from, &message, now)
                    && self.answers.len() < MAX_ANSWERS
                {
                    self.answers.push_back((base, from, answer));
                }
            }
            Class::Success | Class::Error => self.response(base, from, &message, now),
            Class::Indication => {}
        }
    }

    fn request(
        &mut self,
        base: SocketAddr,
        from: SocketAddr,
        message: &Message,
        now: Instant,
    ) -> Option<Vec<u8>> {
        let component = self
            .config
            .candidates
            .iter()
            .find(|candidate| plain(candidate.address) == base)?
            .component;
        let id = message.transaction();
        let key = self.config.credentials.password.clone();
        let refuse = |code: u16, reason: &str, signed: bool| {
            let mut value = vec![0, 0, (code / 100) as u8, (code % 100) as u8];
            value.extend(reason.as_bytes());
            let mut refusal =
                Builder::new(Class::Error, BINDING, id).attribute(attr::ERROR_CODE, &value);
            let unknown = message.unknown_required(&KNOWN_IN_REQUEST);
            if code == 420 {
                let types: Vec<u8> = unknown.iter().flat_map(|kind| kind.to_be_bytes()).collect();
                refusal = refusal.attribute(attr::UNKNOWN_ATTRIBUTES, &types);
            }
            refusal.finish(signed.then_some(key.as_bytes()), true).ok()
        };
        let user = message.attribute(attr::USERNAME);
        let integrity = message.check_integrity(key.as_bytes());
        let (Some(user), true) = (user, integrity != Err(IntegrityError::Missing)) else {
            return refuse(400, "Bad Request", false);
        };
        let ours = [self.config.credentials.ufrag.as_bytes(), b":"].concat();
        if integrity.is_err() || !user.starts_with(&ours) {
            return refuse(401, "Unauthorized", false);
        }
        if !message.unknown_required(&KNOWN_IN_REQUEST).is_empty() {
            return refuse(420, "Unknown Attribute", true);
        }
        let number = message.attribute(attr::PRIORITY).map(<[u8; 4]>::try_from);
        let Some(Ok(priority)) = number else {
            return refuse(400, "Bad Request", true);
        };
        // Both think they have the same role: the larger number stays controlling.
        let (same, stays) = match self.role {
            Role::Controlling => (attr::ICE_CONTROLLING, true),
            Role::Controlled => (attr::ICE_CONTROLLED, false),
        };
        if let Some(theirs) = message.attribute(same) {
            let Ok(theirs) = <[u8; 8]>::try_from(theirs) else {
                return refuse(400, "Bad Request", true);
            };
            let larger = self.config.tie_breaker >= u64::from_be_bytes(theirs);
            if larger == stays {
                return refuse(487, "Role Conflict", true);
            }
            self.switch_role();
            self.affirm();
        }
        // A check made for another call of the far end's is answered, but tells us nothing.
        if user[ours.len()..] == *self.far.ufrag.as_bytes() {
            self.contact = true;
            let nominates = message.attribute(attr::USE_CANDIDATE).is_some();
            self.learn(
                component,
                base,
                from,
                u32::from_be_bytes(priority),
                nominates,
                now,
            );
        }
        Builder::new(Class::Success, BINDING, id)
            .xor_address(attr::XOR_MAPPED_ADDRESS, from)
            .finish(Some(key.as_bytes()), true)
            .ok()
    }

    /// The far end reached us on this pair, so we check it too (RFC 8445 sections 7.3.1.3 to 7.3.1.5).
    fn learn(
        &mut self,
        component: u8,
        base: SocketAddr,
        from: SocketAddr,
        priority: u32,
        nominates: bool,
        now: Instant,
    ) {
        let known = |check: &Check| check.base == base && check.remote == from;
        let index = match self.checks.iter().position(known) {
            Some(index) => index,
            None if self.checks.len() >= MAX_PAIRS => return,
            None => {
                let ours = self
                    .config
                    .candidates
                    .iter()
                    .find(|candidate| plain(candidate.address) == base);
                let Some(ours) = ours else { return };
                self.checks.push(Check {
                    component,
                    base,
                    local_priority: ours.priority,
                    remote: from,
                    remote_priority: priority,
                    // No foundation in the SDP has a space.
                    foundation: (ours.foundation.clone(), format!("learned {from}")),
                    phase: Phase::Waiting,
                    chosen_by_far: false,
                    mapped: None,
                    answered: None,
                    nominated: false,
                });
                self.checks.len() - 1
            }
        };
        if nominates && self.role == Role::Controlled {
            self.checks[index].chosen_by_far = true;
        }
        // Chosen so long after our own check that we would have asked for consent since: we do first.
        let check = &self.checks[index];
        let stale = check.chosen_by_far
            && !check.nominated
            && check.answered.is_some_and(|at| now >= at + CONSENT_WAIT);
        if check.phase == Phase::Succeeded && !stale {
            self.settle(index);
        } else if self.matters(index) {
            self.trigger(index);
        }
    }

    /// The far end chose this pair, and it works for us too.
    fn settle(&mut self, index: usize) {
        let check = &mut self.checks[index];
        if check.chosen_by_far && check.mapped.is_some() {
            check.nominated = true;
        }
    }

    fn response(&mut self, base: SocketAddr, from: SocketAddr, message: &Message, now: Instant) {
        let id = message.transaction();
        let Some(at) = self.transactions.iter().position(|t| t.id == id) else {
            return self.consent(base, from, message, now);
        };
        // Only the far end can sign it; without that, anyone who saw our check could have sent it.
        if message
            .check_integrity(self.far.password.as_bytes())
            .is_err()
        {
            return;
        }
        self.contact = true;
        let t = self.transactions.swap_remove(at);
        let check = &mut self.checks[t.check];
        let expected = (check.base, check.remote) == (base, from);
        let mapped = message
            .xor_mapped_address()
            .filter(|_| expected && message.unknown_required(&KNOWN_IN_ANSWER).is_empty());
        match (message.class(), mapped) {
            (Class::Success, Some(mapped)) => {
                check.phase = Phase::Succeeded;
                check.mapped = Some(mapped);
                check.answered = Some(now);
                if t.nominates {
                    check.nominated = true;
                }
                let (component, foundation) = (check.component, check.foundation.clone());
                // A new check of the same pair that has not been sent yet is not needed.
                self.triggered
                    .retain(|(c, nominates)| *c != t.check || *nominates);
                for check in &mut self.checks {
                    if check.phase == Phase::Frozen && check.foundation == foundation {
                        check.phase = Phase::Waiting;
                    }
                }
                if !self.worked.iter().any(|(c, _)| *c == component) {
                    self.worked.push((component, now));
                }
                self.settle(t.check);
            }
            (Class::Error, _) if expected && message.error_code().is_some_and(|e| e.0 == 487) => {
                // Not if the far end's own check has made us switch already.
                self.yield_role(t.role);
                self.trigger(t.check);
            }
            (Class::Error, _)
                if expected
                    && check.nominated
                    && message.error_code().is_some_and(|e| e.0 == 403) =>
            {
                let component = check.component;
                self.revoke(component);
            }
            _ if t.cancelled => {}
            _ => self.fail(t.check),
        }
    }

    /// The far end keeps the role in which we made a check.
    fn yield_role(&mut self, role: Role) {
        if role == self.role {
            self.switch_role();
            let new = (self.config.transactions)();
            self.config.tie_breaker =
                u64::from_be_bytes(new.0[4..].try_into().expect("eight bytes"));
            self.affirm();
        }
    }

    /// The far end wants nothing more of us.
    fn revoke(&mut self, component: u8) {
        for consent in &mut self.consents {
            consent.ended |= consent.component == component;
        }
    }

    /// Take the answer to a check for consent (RFC 7675 section 5.1).
    fn consent(&mut self, base: SocketAddr, from: SocketAddr, message: &Message, now: Instant) {
        let id = message.transaction();
        let Some(at) = self.asked.iter().position(|asked| asked.id == id) else {
            return;
        };
        let Asked { check, role, .. } = self.asked[at];
        let of = &mut self.checks[check];
        if (of.base, of.remote) != (base, from)
            || message
                .check_integrity(self.far.password.as_bytes())
                .is_err()
            || !self
                .consents
                .iter()
                .any(|c| c.component == of.component && !c.ended)
        {
            return;
        }
        match (message.class(), message.error_code()) {
            (Class::Success, _) if message.unknown_required(&KNOWN_IN_ANSWER).is_empty() => {
                of.answered = Some(now);
            }
            (Class::Error, Some((403, _))) => {
                let component = of.component;
                self.revoke(component);
            }
            (Class::Error, Some((487, _))) => self.yield_role(role),
            _ => {}
        }
        self.asked.swap_remove(at);
    }
}

/// The longest time between two checks for consent.
const CONSENT_WAIT: Duration = Duration::from_secs(6);

/// 4 to 6 s (RFC 7675 section 5.1), by the random transaction of the check before.
fn consent_wait(id: TransactionId) -> Duration {
    let random = u16::from_be_bytes([id.0[10], id.0[11]]);
    CONSENT_WAIT - Duration::from_millis(u64::from(random) % 2001)
}

const KNOWN_IN_REQUEST: [u16; 3] = [attr::USERNAME, attr::PRIORITY, attr::USE_CANDIDATE];
const KNOWN_IN_ANSWER: [u16; 4] = [
    attr::USERNAME,
    attr::MAPPED_ADDRESS,
    attr::XOR_MAPPED_ADDRESS,
    attr::ERROR_CODE,
];

impl Check {
    /// RFC 8445 section 6.1.2.3.
    fn priority(&self, role: Role) -> u64 {
        let (local, remote) = (self.local_priority.into(), self.remote_priority.into());
        let (g, d): (u64, u64) = match role {
            Role::Controlling => (local, remote),
            Role::Controlled => (remote, local),
        };
        (g.min(d) << 32) + 2 * g.max(d) + u64::from(g > d)
    }
}

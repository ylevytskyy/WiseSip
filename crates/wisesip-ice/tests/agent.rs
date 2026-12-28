//! Two ICE agents (RFC 8445) over a network in memory, which loses, delays and reorders datagrams,
//! with a NAT where a test asks for one. Time is made up, so nothing here waits.

use std::{
    collections::HashMap,
    net::SocketAddr,
    time::{Duration, Instant},
};
use wisesip_ice::{
    Agent, AgentStep as Step, Builder, Candidate, Class, Config, Credentials, Kind, Message, Pair,
    Remote, Role, State, TransactionId, agent, stun,
};

const MS: Duration = Duration::from_millis(1);
/// What RFC 8863 asks for: 500 ms doubled six times, and 16 times 500 ms after the last.
const PATIENCE: Duration = Duration::from_millis(39_500);

fn addr(text: &str) -> SocketAddr {
    text.parse().unwrap()
}

/// The same random numbers in each run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }
}

fn credentials(name: &str) -> Credentials {
    Credentials {
        ufrag: format!("{name}frag"),
        password: format!("{name}-password-of-22-chars"),
    }
}

fn host(address: &str, component: u8) -> Candidate {
    host_at(address, component, 65_535)
}

fn host_at(address: &str, component: u8, preference: u16) -> Candidate {
    Candidate {
        foundation: preference.to_string(),
        component,
        priority: Kind::Host.priority(preference, component),
        address: addr(address),
        kind: Kind::Host,
        related: None,
    }
}

/// One side: who it is, and what it has.
#[derive(Clone)]
struct Side {
    name: &'static str,
    role: Role,
    tie_breaker: u64,
    candidates: Vec<Candidate>,
}

impl Side {
    fn new(name: &'static str, role: Role, candidates: Vec<Candidate>) -> Side {
        Side {
            name,
            role,
            tie_breaker: name.len() as u64,
            candidates,
        }
    }

    fn agent(&self, far: &Remote, now: Instant) -> Agent {
        let mut n = 0u64;
        let first = self.name.as_bytes()[0];
        Agent::new(
            Config {
                role: self.role,
                credentials: credentials(self.name),
                tie_breaker: self.tie_breaker,
                candidates: self.candidates.clone(),
                transactions: Box::new(move || {
                    n += 1;
                    let mut id = [first; 12];
                    id[4..].copy_from_slice(&n.to_be_bytes());
                    TransactionId(id)
                }),
            },
            far.clone(),
            now,
        )
    }

    fn remote(&self) -> Remote {
        Remote {
            credentials: credentials(self.name),
            candidates: self.candidates.clone(),
            lite: false,
        }
    }
}

/// A NAT in front of an address that lets in only what answers something sent (address and port
/// dependent filtering), with one outer port for each inner one.
struct Nat {
    inner: std::net::IpAddr,
    outer: std::net::IpAddr,
    open: Vec<(u16, SocketAddr)>,
}

struct Net {
    dice: Dice,
    /// Of each hundred datagrams, this many are lost.
    loss: u64,
    /// A datagram takes 1 ms to this many: later ones overtake earlier ones.
    delay: u64,
    nat: Option<Nat>,
    /// No datagram arrives at these.
    dead: Vec<SocketAddr>,
    flying: Vec<(Instant, SocketAddr, SocketAddr, Vec<u8>)>,
    sent: Vec<(Instant, SocketAddr, SocketAddr, Vec<u8>)>,
}

impl Net {
    fn new() -> Net {
        Net {
            dice: Dice(0x9e37_79b9_7f4a_7c15),
            loss: 0,
            delay: 1,
            nat: None,
            dead: Vec::new(),
            flying: Vec::new(),
            sent: Vec::new(),
        }
    }

    fn send(&mut self, now: Instant, mut from: SocketAddr, to: SocketAddr, datagram: Vec<u8>) {
        self.sent.push((now, from, to, datagram.clone()));
        if let Some(nat) = &mut self.nat {
            if from.ip() == nat.inner {
                nat.open.push((from.port(), to));
                from.set_ip(nat.outer);
            } else if to.ip() == nat.inner {
                return; // Nobody outside can reach the inner address.
            }
        }
        if self.dice.roll(100) < self.loss || self.dead.contains(&to) {
            return;
        }
        let at = now + MS * (1 + self.dice.roll(self.delay)) as u32;
        self.flying.push((at, from, to, datagram));
    }

    /// The next datagram that arrives by `now`: from, to (inside a NAT, the inner address), bytes.
    fn arrive(&mut self, now: Instant) -> Option<(SocketAddr, SocketAddr, Vec<u8>)> {
        let first = (0..self.flying.len()).min_by_key(|i| self.flying[*i].0)?;
        if self.flying[first].0 > now {
            return None;
        }
        let (_, from, mut to, datagram) = self.flying.swap_remove(first);
        if let Some(nat) = &self.nat
            && to.ip() == nat.outer
        {
            if !nat.open.contains(&(to.port(), from)) {
                return self.arrive(now);
            }
            to.set_ip(nat.inner);
        }
        Some((from, to, datagram))
    }
}

/// Runs both agents for `time`, or until both are connected and `after` more has passed.
fn run(agents: &mut [Agent; 2], net: &mut Net, start: Instant, time: Duration, after: Duration) {
    let bases: Vec<Vec<SocketAddr>> = agents.iter().map(|a| a.bases()).collect();
    let mut connected = None;
    let mut now = start;
    while now < start + time {
        while let Some((from, to, datagram)) = net.arrive(now) {
            if let Some(i) = (0..2).find(|i| bases[*i].contains(&to)) {
                agents[i].receive(to, from, &datagram, now);
            }
        }
        let mut next = start + time;
        for agent in agents.iter_mut() {
            let until = loop {
                match agent.poll(now) {
                    Step::Send { from, to, datagram } => net.send(now, from, to, datagram),
                    Step::Wait(until) => break until,
                }
            };
            next = next.min(until.unwrap_or(next));
        }
        if agents.iter().all(|a| a.state() == State::Connected) {
            let since = *connected.get_or_insert(now);
            if now >= since + after {
                return;
            }
            next = next.min(since + after);
        }
        now = net
            .flying
            .iter()
            .fold(next, |next, datagram| next.min(datagram.0));
    }
}

/// Both agree on a pair for each component: what one calls local is remote for the other.
#[track_caller]
fn assert_agreed(agents: &[Agent; 2], components: u8) {
    for agent in agents {
        assert_eq!(agent.state(), State::Connected);
        assert_eq!(agent.selected(components + 1), None);
    }
    for component in 1..=components {
        let [a, b] = agents.each_ref().map(|x| x.selected(component).unwrap());
        assert_eq!(
            (a.local, a.remote),
            (b.remote, b.local),
            "component {component}"
        );
    }
    let roles = agents.each_ref().map(Agent::role);
    assert_ne!(roles[0], roles[1]);
}

fn connect(sides: [&Side; 2], net: &mut Net) -> [Agent; 2] {
    let start = Instant::now();
    let mut agents = [
        sides[0].agent(&sides[1].remote(), start),
        sides[1].agent(&sides[0].remote(), start),
    ];
    run(&mut agents, net, start, Duration::from_secs(60), MS * 500);
    agents
}

fn one_each(roles: [Role; 2]) -> [Side; 2] {
    [
        Side::new("a", roles[0], vec![host("10.0.0.1:4000", 1)]),
        Side::new("bb", roles[1], vec![host("10.0.0.2:5000", 1)]),
    ]
}

const USUAL: [Role; 2] = [Role::Controlling, Role::Controlled];

#[test]
fn two_agents_with_one_candidate_each_choose_the_same_pair() {
    let [a, b] = one_each(USUAL);
    let agents = connect([&a, &b], &mut Net::new());
    assert_agreed(&agents, 1);
    let pair = agents[0].selected(1).unwrap();
    assert_eq!(pair.base, addr("10.0.0.1:4000"));
    assert_eq!(pair.remote, addr("10.0.0.2:5000"));
}

#[test]
fn loss_delay_and_reordering_do_not_make_them_differ() {
    // Three addresses each, of which some do not work, and two components.
    for seed in 1..=200u64 {
        let candidates = |net: &str, port: u16| {
            let mut all = Vec::new();
            for i in 1..=3u16 {
                for component in 1..=2u8 {
                    let address = format!("{net}.{i}:{}", port + u16::from(component));
                    all.push(host_at(&address, component, 1000 * i));
                }
            }
            all
        };
        let mut roles = USUAL;
        if seed % 2 == 0 {
            roles.reverse();
        }
        let a = Side::new("a", roles[0], candidates("10.0.0", 4000));
        let b = Side::new("bb", roles[1], candidates("10.0.1", 5000));
        let mut net = Net::new();
        net.dice = Dice(seed * 7919);
        // At 30 the seven requests of a nomination, or their answers, are all lost for a seed or two:
        // the far end then has a pair that we gave up.
        net.loss = 15;
        net.delay = 150;
        net.dead = vec![addr("10.0.0.3:4001"), addr("10.0.1.3:5002")];
        let agents = connect([&a, &b], &mut net);
        assert_agreed(&agents, 2);
    }
}

#[test]
fn the_best_pair_that_works_is_chosen() {
    let two = |net: &str| {
        vec![
            host_at(&format!("{net}.1:4000"), 1, 2000),
            host_at(&format!("{net}.2:4000"), 1, 1000),
        ]
    };
    let a = Side::new("a", Role::Controlling, two("10.0.0"));
    let b = Side::new("bb", Role::Controlled, two("10.0.1"));
    let mut net = Net::new();
    let agents = connect([&a, &b], &mut net);
    assert_agreed(&agents, 1);
    assert_eq!(agents[0].selected(1).unwrap().remote, addr("10.0.1.1:4000"));

    let mut net = Net::new();
    net.dead = vec![addr("10.0.1.1:4000")];
    let agents = connect([&a, &b], &mut net);
    assert_agreed(&agents, 1);
    let pair = agents[0].selected(1).unwrap();
    assert_eq!(
        (pair.base, pair.remote),
        (addr("10.0.0.1:4000"), addr("10.0.1.2:4000"))
    );
}

#[test]
fn each_role_works_and_a_conflict_is_settled_by_the_tie_breaker() {
    for roles in [
        USUAL,
        [Role::Controlled, Role::Controlling],
        [Role::Controlling, Role::Controlling],
        [Role::Controlled, Role::Controlled],
    ] {
        for (loss, delay) in [(0, 1), (15, 100)] {
            let [a, b] = one_each(roles);
            let mut net = Net::new();
            (net.loss, net.delay) = (loss, delay);
            let agents = connect([&a, &b], &mut net);
            assert_agreed(&agents, 1);
            if roles[0] == roles[1] {
                // `bb` has the larger number.
                assert_eq!(agents[1].role(), Role::Controlling, "{roles:?}");
            } else {
                assert_eq!(agents[0].role(), roles[0]);
            }
        }
    }
}

#[test]
fn two_components_get_a_pair_each_and_one_side_may_have_one_only() {
    let two = |ip: &str| {
        vec![
            host(&format!("{ip}:4000"), 1),
            host(&format!("{ip}:4001"), 2),
        ]
    };
    let a = Side::new("a", Role::Controlling, two("10.0.0.1"));
    let b = Side::new("bb", Role::Controlled, two("10.0.0.2"));
    let agents = connect([&a, &b], &mut Net::new());
    assert_agreed(&agents, 2);
    assert_eq!(agents[0].selected(2).unwrap().remote, addr("10.0.0.2:4001"));

    // The answer took rtcp-mux: it has component 1 only.
    let b = Side::new("bb", Role::Controlled, vec![host("10.0.0.2:4000", 1)]);
    let agents = connect([&a, &b], &mut Net::new());
    assert_agreed(&agents, 1);
}

#[test]
fn an_address_behind_a_nat_is_learned_from_the_checks() {
    for roles in [USUAL, [Role::Controlled, Role::Controlling]] {
        for (loss, delay) in [(0, 1), (15, 100)] {
            let [a, b] = one_each(roles);
            let mut net = Net::new();
            (net.loss, net.delay) = (loss, delay);
            net.nat = Some(Nat {
                inner: addr("10.0.0.1:1").ip(),
                outer: addr("192.0.2.7:1").ip(),
                open: Vec::new(),
            });
            let agents = connect([&a, &b], &mut net);
            assert_agreed(&agents, 1);
            let inside = agents[0].selected(1).unwrap();
            assert_eq!(inside.base, addr("10.0.0.1:4000"));
            assert_eq!(inside.local, addr("192.0.2.7:4000"));
            assert_eq!(
                agents[1].selected(1).unwrap().remote,
                addr("192.0.2.7:4000")
            );
        }
    }
}

#[test]
fn a_wrong_password_is_never_accepted() {
    let [a, b] = one_each(USUAL);
    let start = Instant::now();
    let mut wrong = b.remote();
    wrong.credentials.password = "some-other-password-22".to_string();
    // `a` signs its requests with the wrong password; `b` is as it should be.
    let mut agents = [a.agent(&wrong, start), b.agent(&a.remote(), start)];
    let mut net = Net::new();
    run(&mut agents, &mut net, start, Duration::from_secs(60), MS);
    for agent in &agents {
        assert_ne!(agent.state(), State::Connected);
        assert_eq!(agent.selected(1), None);
    }
    // `b` did tell why.
    assert!(net.sent.iter().any(|(_, from, _, datagram)| {
        *from == addr("10.0.0.2:5000")
            && Message::parse(datagram)
                .unwrap()
                .error_code()
                .is_some_and(|(code, _)| code == 401)
    }));
}

/// What `agent` sends when `datagram` comes from `from`.
fn answers(agent: &mut Agent, from: &str, datagram: &[u8], now: Instant) -> Vec<Vec<u8>> {
    while let Step::Send { .. } = agent.poll(now) {}
    let base = agent.bases()[0];
    agent.receive(base, addr(from), datagram, now);
    let mut sent = Vec::new();
    while let Step::Send { to, datagram, .. } = agent.poll(now) {
        assert_eq!(to, addr(from));
        sent.push(datagram);
    }
    sent
}

fn check(id: u8) -> Builder {
    Builder::new(Class::Request, stun::BINDING, TransactionId([id; 12]))
}

fn code(datagrams: &[Vec<u8>]) -> Option<u16> {
    assert_eq!(datagrams.len(), 1);
    Message::parse(&datagrams[0])
        .unwrap()
        .error_code()
        .map(|(code, _)| code)
}

#[test]
fn a_check_must_be_complete_and_signed() {
    use stun::attr::*;
    let [a, b] = one_each([Role::Controlled, Role::Controlling]);
    let now = Instant::now();
    let mut agent = a.agent(&b.remote(), now);
    let password = credentials("a").password;
    let key = Some(password.as_bytes());
    let from = "10.0.0.2:5000";
    let user = b"afrag:bbfrag";
    let priority = 1u32.to_be_bytes();
    let role = 9u64.to_be_bytes();
    let whole = |id| {
        check(id)
            .attribute(USERNAME, user)
            .attribute(PRIORITY, &priority)
            .attribute(ICE_CONTROLLING, &role)
    };
    // Without a fingerprint it may be something else's packet: no answer.
    let bare = whole(1).finish(key, false).unwrap();
    assert!(answers(&mut agent, from, &bare, now).is_empty());
    let unsigned = whole(2).finish(None, true).unwrap();
    assert_eq!(code(&answers(&mut agent, from, &unsigned, now)), Some(400));
    let other = check(3)
        .attribute(USERNAME, b"other:bbfrag")
        .attribute(PRIORITY, &priority)
        .finish(key, true)
        .unwrap();
    assert_eq!(code(&answers(&mut agent, from, &other, now)), Some(401));
    let nameless = check(4)
        .attribute(PRIORITY, &priority)
        .finish(key, true)
        .unwrap();
    assert_eq!(code(&answers(&mut agent, from, &nameless, now)), Some(400));
    let unknown = whole(5)
        .attribute(0x7777, b"what")
        .finish(key, true)
        .unwrap();
    let refused = answers(&mut agent, from, &unknown, now);
    assert_eq!(code(&refused), Some(420));
    let refused = Message::parse(&refused[0]).unwrap();
    assert_eq!(
        refused.attribute(UNKNOWN_ATTRIBUTES),
        Some(&[0x77, 0x77][..])
    );
    let without_priority = check(6)
        .attribute(USERNAME, user)
        .finish(key, true)
        .unwrap();
    assert_eq!(
        code(&answers(&mut agent, from, &without_priority, now)),
        Some(400)
    );

    let good = whole(7).finish(key, true).unwrap();
    let answer = answers(&mut agent, from, &good, now);
    assert_eq!(code(&answer), None);
    let answer = Message::parse(&answer[0]).unwrap();
    assert_eq!(answer.class(), Class::Success);
    assert_eq!(answer.xor_mapped_address(), Some(addr(from)));
    assert_eq!(answer.check_integrity(password.as_bytes()), Ok(()));
    assert!(answer.has_fingerprint());
}

/// Each refused check asks for all that a check can bring about: it comes from a new address, it
/// nominates, and it wants the role changed. An agent that has had them all goes on exactly as one
/// that has had none.
#[test]
fn a_refused_check_changes_nothing() {
    use stun::attr::*;
    for role in [Role::Controlling, Role::Controlled] {
        let [a, b] = one_each([role, Role::Controlling]);
        let now = Instant::now();
        let [mut agent, mut twin] = [(); 2].map(|()| a.agent(&b.remote(), now));
        let password = credentials("a").password;
        let key = Some(password.as_bytes());
        let (kind, number) = match role {
            Role::Controlling => (ICE_CONTROLLING, u64::MAX),
            Role::Controlled => (ICE_CONTROLLED, 0),
        };
        let whole = |id, user: &[u8]| {
            check(id)
                .attribute(USERNAME, user)
                .attribute(PRIORITY, &u32::MAX.to_be_bytes())
                .attribute(USE_CANDIDATE, &[])
                .attribute(kind, &number.to_be_bytes())
        };
        let user = b"afrag:bbfrag";
        let refused = [
            (whole(1, user).finish(None, true).unwrap(), 400),
            (whole(2, user).finish(Some(b"wrong"), true).unwrap(), 401),
            (whole(3, b"other:bbfrag").finish(key, true).unwrap(), 401),
            (
                whole(4, user)
                    .attribute(0x7777, b"what")
                    .finish(key, true)
                    .unwrap(),
                420,
            ),
        ];
        while let Step::Send { .. } = twin.poll(now) {}
        for from in ["10.0.0.2:5000", "10.0.0.9:9"] {
            for (datagram, expected) in &refused {
                let answer = answers(&mut agent, from, datagram, now);
                assert_eq!(code(&answer), Some(*expected));
            }
        }
        assert!(!agent.knows(addr("10.0.0.9:9")));
        for step in 0..100 {
            let now = now + 20 * step * MS;
            assert_eq!(agent.role(), role);
            assert_eq!(agent.state(), twin.state());
            assert_eq!(agent.selected(1), None);
            loop {
                match (agent.poll(now), twin.poll(now)) {
                    (
                        Step::Send { from, to, datagram },
                        Step::Send {
                            from: base,
                            to: far,
                            datagram: same,
                        },
                    ) => assert_eq!((from, to, datagram), (base, far, same)),
                    (Step::Wait(one), Step::Wait(other)) => {
                        assert_eq!(one, other);
                        break;
                    }
                    _ => panic!("one sends, the other waits"),
                }
            }
        }
        // The same check without the fault does all of that.
        let good = whole(5, user).finish(key, true).unwrap();
        assert_eq!(
            code(&answers_and_more(&mut agent, "10.0.0.9:9", &good, now)),
            None
        );
        assert!(agent.role() != role && agent.knows(addr("10.0.0.9:9")));
    }
}

/// The first thing that `agent` sends when `datagram` comes from `from`: its answer.
fn answers_and_more(agent: &mut Agent, from: &str, datagram: &[u8], now: Instant) -> Vec<Vec<u8>> {
    let base = agent.bases()[0];
    agent.receive(base, addr(from), datagram, now);
    match agent.poll(now) {
        Step::Send { datagram, .. } => vec![datagram],
        Step::Wait(_) => Vec::new(),
    }
}

#[test]
fn a_forged_answer_changes_nothing() {
    let [a, b] = one_each(USUAL);
    let now = Instant::now();
    let mut agent = a.agent(&b.remote(), now);
    let Step::Send { from, to, datagram } = agent.poll(now) else {
        panic!("no check");
    };
    let id = Message::parse(&datagram).unwrap().transaction();
    let answer = |class, key: Option<&[u8]>| {
        let answer = Builder::new(class, stun::BINDING, id);
        match class {
            Class::Success => answer.xor_address(stun::attr::XOR_MAPPED_ADDRESS, from),
            _ => answer.attribute(stun::attr::ERROR_CODE, &[0, 0, 4, 87]),
        }
        .finish(key, true)
        .unwrap()
    };
    for forged in [
        answer(Class::Success, None),
        answer(Class::Success, Some(b"guess")),
        answer(Class::Error, None),
        answer(Class::Error, Some(b"guess")),
    ] {
        agent.receive(from, to, &forged, now);
        assert_eq!(agent.role(), Role::Controlling);
    }
    // Still waiting for the answer: it sends the same request again after 500 ms.
    let mut again = now;
    let repeated = loop {
        match agent.poll(again) {
            Step::Send { datagram, .. } => break datagram,
            Step::Wait(until) => again = until.unwrap(),
        }
    };
    assert_eq!((again, repeated), (now + MS * 500, datagram));
}

#[test]
fn an_answer_from_another_address_fails_the_pair() {
    let [a, b] = one_each(USUAL);
    let now = Instant::now();
    let mut agent = a.agent(&b.remote(), now);
    let Step::Send { from, datagram, .. } = agent.poll(now) else {
        panic!("no check");
    };
    let id = Message::parse(&datagram).unwrap().transaction();
    let answer = Builder::new(Class::Success, stun::BINDING, id)
        .xor_address(stun::attr::XOR_MAPPED_ADDRESS, from)
        .finish(Some(credentials("bb").password.as_bytes()), true)
        .unwrap();
    agent.receive(from, addr("10.0.0.66:5000"), &answer, now);
    // Nothing is left to check, but the far end may still be heard: it waits as RFC 8863 says.
    assert_eq!(agent.poll(now), Step::Wait(Some(now + PATIENCE)));
    assert_eq!(agent.selected(1), None);
}

#[test]
fn failure_is_not_reported_before_39_5_seconds() {
    let [a, b] = one_each(USUAL);
    let start = Instant::now();
    // With a far end that never answers, and with one that no pair can be made with.
    let mut without = b.remote();
    without.candidates = vec![host("[2001:db8::2]:5000", 1)];
    for far in [b.remote(), without] {
        let mut agent = a.agent(&far, start);
        let mut now = start;
        let mut requests = 0;
        while agent.state() == State::Checking {
            match agent.poll(now) {
                Step::Send { .. } => requests += 1,
                Step::Wait(until) => {
                    if agent.state() == State::Checking {
                        let until = until.unwrap();
                        assert!(until > now);
                        now = until;
                    }
                }
            }
        }
        assert_eq!(agent.state(), State::Failed);
        assert_eq!(now, start + PATIENCE);
        assert!(requests == 7 || requests == 0, "{requests}");
    }
}

#[test]
fn a_check_that_comes_after_the_failure_revives_the_agent() {
    let [a, b] = one_each(USUAL);
    let start = Instant::now();
    let mut agent = a.agent(&b.remote(), start);
    let mut now = start;
    while agent.state() == State::Checking {
        if let Step::Wait(until) = agent.poll(now) {
            now = until.unwrap_or(now);
        }
    }
    let mut agents = [agent, b.agent(&a.remote(), now)];
    run(
        &mut agents,
        &mut Net::new(),
        now,
        Duration::from_secs(5),
        MS,
    );
    assert_agreed(&agents, 1);
}

#[test]
fn a_lite_far_end_is_controlled() {
    let [a, b] = one_each([Role::Controlled, Role::Controlled]);
    let mut lite = b.remote();
    lite.lite = true;
    assert_eq!(a.agent(&lite, Instant::now()).role(), Role::Controlling);
}

/// Two agents that have just agreed, and the time.
fn agreed(sides: &[Side; 2], net: &mut Net) -> ([Agent; 2], Instant) {
    let start = Instant::now();
    let [a, b] = sides;
    let mut agents = [a.agent(&b.remote(), start), b.agent(&a.remote(), start)];
    let second = Duration::from_secs(1);
    run(&mut agents, net, start, second, second);
    assert_agreed(&agents, 1);
    (agents, start + second)
}

fn is_check(datagram: &[u8]) -> bool {
    Message::parse(datagram).unwrap().class() == Class::Request
}

fn nominates(datagram: &[u8]) -> bool {
    let message = Message::parse(datagram).unwrap();
    is_check(datagram) && message.attribute(stun::attr::USE_CANDIDATE).is_some()
}

/// When `side` sent its checks from `since` on, and those.
fn checks_of(net: &Net, side: &Side, since: Instant) -> Vec<(Instant, Vec<u8>)> {
    let ours = net.sent.iter().filter(|(at, from, _, datagram)| {
        *at >= since && *from == side.candidates[0].address && is_check(datagram)
    });
    ours.map(|(at, _, _, datagram)| (*at, datagram.clone()))
        .collect()
}

const NEVER: Duration = Duration::from_secs(3600);

#[test]
fn a_chosen_pair_is_checked_every_4_to_6_seconds_and_answers_go_on() {
    let sides = one_each(USUAL);
    let mut net = Net::new();
    let (mut agents, now) = agreed(&sides, &mut net);
    run(&mut agents, &mut net, now, Duration::from_secs(120), NEVER);
    assert_agreed(&agents, 1);
    for (side, agent) in sides.iter().zip(&agents) {
        let checks = checks_of(&net, side, now);
        assert!((20..=30).contains(&checks.len()), "{}", checks.len());
        for pair in checks.windows(2) {
            let gap = pair[1].0 - pair[0].0;
            assert!((4000..=6000).contains(&gap.as_millis()), "{gap:?}");
            // Each is a new one, not the last one again.
            assert_ne!(pair[0].1, pair[1].1);
        }
        for (_, check) in &checks {
            assert_eq!(nominates(check), side.role == Role::Controlling);
        }
        assert!(agent.has_consent(1));
        assert!(agent.answered(1).unwrap() > now + Duration::from_secs(110));
    }
}

#[test]
fn consent_ends_30_seconds_after_the_last_answer_and_does_not_come_back() {
    let sides = one_each(USUAL);
    let mut net = Net::new();
    let (mut agents, now) = agreed(&sides, &mut net);
    let time = Duration::from_secs(20);
    run(&mut agents, &mut net, now, time, NEVER);
    let last = agents[0].answered(1).unwrap();
    let [agent, _] = &mut agents;
    let mut now = now + time;
    let mut unanswered = Vec::new();
    while agent.has_consent(1) {
        match agent.poll(now) {
            Step::Send { datagram, .. } => unanswered.push(datagram),
            Step::Wait(until) if agent.has_consent(1) => now = until.unwrap(),
            Step::Wait(_) => {}
        }
    }
    assert_eq!(now, last + Duration::from_secs(30));
    assert!((3..=7).contains(&unanswered.len()));
    // The answer to the last of them is late.
    let id = Message::parse(unanswered.last().unwrap())
        .unwrap()
        .transaction();
    let late = answer(id, Class::Success, "bb");
    agent.receive(agent.bases()[0], addr("10.0.0.2:5000"), &late, now);
    assert!(!agent.has_consent(1));
    assert_eq!(agent.poll(now + NEVER), Step::Wait(None));
    assert_eq!(agent.answered(1), Some(last));
}

/// Nothing has looked at the agent since then: a busy phone reads the answer before its own timer.
/// The check asks for consent only, or repeats the choice too.
#[test]
fn an_answer_that_is_read_after_the_30_seconds_renews_nothing() {
    let there = addr("10.0.0.2:5000");
    for (early, repeats) in [(0, false), (1, false), (0, true), (1, true)] {
        let (agents, now) = agreed(&one_each(USUAL), &mut Net::new());
        let [mut agent, _] = agents;
        let end = agent.answered(1).unwrap() + Duration::from_secs(30);
        if repeats {
            agent.affirm();
        }
        let (_, id) = next_check(&mut agent, now);
        let read = end - Duration::from_millis(early);
        let right = answer(id, Class::Success, "bb");
        agent.receive(agent.bases()[0], there, &right, read);
        assert_eq!(agent.has_consent(1), early == 1, "{repeats}");
        agent.poll(end);
        assert_eq!(agent.has_consent(1), early == 1, "{repeats}");
    }
}

/// The answer of the side called `name` to our check `id`.
fn answer(id: TransactionId, class: Class, name: &str) -> Vec<u8> {
    signed(
        Builder::new(class, stun::BINDING, id)
            .xor_address(stun::attr::XOR_MAPPED_ADDRESS, addr("10.0.0.1:4000")),
        name,
    )
}

fn signed(message: Builder, name: &str) -> Vec<u8> {
    let password = credentials(name).password;
    message.finish(Some(password.as_bytes()), true).unwrap()
}

/// The next check that `agent` makes by itself: when, and its transaction.
fn next_check(agent: &mut Agent, mut now: Instant) -> (Instant, TransactionId) {
    loop {
        match agent.poll(now) {
            Step::Send { datagram, .. } if is_check(&datagram) => {
                return (now, Message::parse(&datagram).unwrap().transaction());
            }
            Step::Send { .. } => {}
            Step::Wait(until) => now = until.expect("a check is due"),
        }
    }
}

fn refusal(id: TransactionId, code: u16) -> Builder {
    let value = [0, 0, (code / 100) as u8, (code % 100) as u8];
    Builder::new(Class::Error, stun::BINDING, id).attribute(stun::attr::ERROR_CODE, &value)
}

#[test]
fn only_a_signed_answer_of_the_far_end_renews_consent() {
    let (agents, now) = agreed(&one_each(USUAL), &mut Net::new());
    let [mut agent, _] = agents;
    let before = agent.answered(1).unwrap();
    let (now, id) = next_check(&mut agent, now);
    let there = "10.0.0.2:5000";
    let unsigned = Builder::new(Class::Success, stun::BINDING, id)
        .xor_address(stun::attr::XOR_MAPPED_ADDRESS, addr("10.0.0.1:4000"))
        .finish(None, true)
        .unwrap();
    let another = TransactionId([7; 12]);
    for (from, datagram) in [
        (there, unsigned),
        (there, answer(id, Class::Success, "a")),
        (there, answer(another, Class::Success, "bb")),
        ("10.0.0.3:5000", answer(id, Class::Success, "bb")),
        (there, signed(refusal(id, 400), "bb")),
        (there, vec![0x80; 172]),
    ] {
        agent.receive(agent.bases()[0], addr(from), &datagram, now);
        assert_eq!(agent.answered(1), Some(before));
    }
    let (now, id) = next_check(&mut agent, now);
    let right = answer(id, Class::Success, "bb");
    agent.receive(agent.bases()[0], addr(there), &right, now);
    assert_eq!(agent.answered(1), Some(now));
}

#[test]
fn a_signed_refusal_ends_consent_at_once() {
    let (agents, now) = agreed(&one_each(USUAL), &mut Net::new());
    let [mut agent, _] = agents;
    let there = addr("10.0.0.2:5000");
    let (now, id) = next_check(&mut agent, now);
    let forged = signed(refusal(id, 403), "a");
    agent.receive(agent.bases()[0], there, &forged, now);
    assert!(agent.has_consent(1));
    let refused = signed(refusal(id, 403), "bb");
    agent.receive(agent.bases()[0], there, &refused, now);
    assert!(!agent.has_consent(1));
    assert_eq!(agent.poll(now + NEVER), Step::Wait(None));
}

/// It may come in answer to a check that repeats the choice, too.
#[test]
fn a_refusal_of_the_choice_ends_consent_as_well() {
    let (agents, now) = agreed(&one_each(USUAL), &mut Net::new());
    let [mut agent, _] = agents;
    agent.affirm();
    let (now, id) = next_check(&mut agent, now);
    let there = addr("10.0.0.2:5000");
    let forged = signed(refusal(id, 403), "a");
    agent.receive(agent.bases()[0], there, &forged, now);
    assert!(agent.has_consent(1));
    let refused = signed(refusal(id, 403), "bb");
    agent.receive(agent.bases()[0], there, &refused, now);
    assert!(!agent.has_consent(1));
}

/// The far end chooses a pair that we checked so long ago that the answer is no consent any more,
/// or will soon be none.
#[test]
fn a_pair_that_is_chosen_late_is_checked_again_first() {
    for age in [7, 27, 31] {
        chosen_late(Duration::from_secs(age));
    }
}

fn chosen_late(age: Duration) {
    use stun::attr::*;
    let [a, b] = one_each([Role::Controlled, Role::Controlling]);
    let start = Instant::now();
    let (mut agent, there) = (a.agent(&b.remote(), start), addr("10.0.0.2:5000"));
    let base = agent.bases()[0];
    let choice = |id| {
        let password = credentials("a").password;
        check(id)
            .attribute(USERNAME, b"afrag:bbfrag")
            .attribute(PRIORITY, &1u32.to_be_bytes())
            .attribute(ICE_CONTROLLING, &9u64.to_be_bytes())
            .attribute(USE_CANDIDATE, &[])
            .finish(Some(password.as_bytes()), true)
            .unwrap()
    };
    let (now, id) = next_check(&mut agent, start);
    agent.receive(base, there, &answer(id, Class::Success, "bb"), now);
    let late = now + age;
    while let Step::Send { .. } = agent.poll(late) {}
    agent.receive(base, there, &choice(1), late);
    assert_eq!(agent.selected(1), None, "{age:?}: without a new answer");
    let (now, id) = next_check(&mut agent, late);
    agent.receive(base, there, &answer(id, Class::Success, "bb"), now);
    assert!(agent.selected(1).is_some() && agent.has_consent(1));
    while let Step::Send { .. } = agent.poll(now) {}
    assert!(agent.has_consent(1));

    // Consent that has ended is not begun anew by another choice of the same pair.
    let mut now = now;
    while agent.has_consent(1) {
        if let Step::Wait(until) = agent.poll(now) {
            now = until.unwrap_or(now);
        }
    }
    let sent = answers_and_more(&mut agent, "10.0.0.2:5000", &choice(2), now);
    assert!(!is_check(&sent[0]), "it is answered");
    assert_eq!(agent.poll(now), Step::Wait(None));
}

/// RTP has its pair and RTCP never gets one: that is a failure, and consent for RTP goes on.
#[test]
fn consent_goes_on_when_the_other_component_has_failed() {
    let two = |ip: &str| {
        vec![
            host(&format!("{ip}:4000"), 1),
            host(&format!("{ip}:4001"), 2),
        ]
    };
    let sides = [
        Side::new("a", Role::Controlling, two("10.0.0.1")),
        Side::new("bb", Role::Controlled, two("10.0.0.2")),
    ];
    let mut net = Net::new();
    net.dead = vec![addr("10.0.0.1:4001"), addr("10.0.0.2:4001")];
    let now = Instant::now();
    let mut agents = [
        sides[0].agent(&sides[1].remote(), now),
        sides[1].agent(&sides[0].remote(), now),
    ];
    let time = Duration::from_secs(120);
    run(&mut agents, &mut net, now, time, NEVER);
    for agent in &agents {
        assert_eq!(agent.state(), State::Failed);
        assert!(agent.has_consent(1) && !agent.has_consent(2));
        assert!(agent.answered(1).unwrap() > now + Duration::from_secs(110));
    }
}

#[test]
fn a_break_of_20_seconds_does_not_end_consent() {
    let sides = one_each(USUAL);
    let mut net = Net::new();
    let (mut agents, mut now) = agreed(&sides, &mut net);
    for dead in [
        sides.each_ref().map(|s| s.candidates[0].address).to_vec(),
        vec![],
    ] {
        net.dead = dead;
        let time = Duration::from_secs(20);
        run(&mut agents, &mut net, now, time, NEVER);
        now += time;
    }
    for agent in &agents {
        assert!(agent.has_consent(1));
        assert!(agent.answered(1).unwrap() > now - Duration::from_secs(7));
    }
}

/// Asterisk begins again when a re-INVITE lists other candidates than before, with the credentials it
/// has, and waits 10 s for our choice. The role follows from who sent the re-INVITE, not from what it was.
#[test]
fn a_far_end_that_begins_again_with_the_same_credentials_is_told_the_choice() {
    for (ours, theirs, first) in [
        (Role::Controlling, Role::Controlled, Role::Controlled),
        (Role::Controlled, Role::Controlled, Role::Controlling),
        (Role::Controlling, Role::Controlling, Role::Controlled),
    ] {
        // The tie breaker decides between equal roles: ours is the larger, then the smaller.
        for larger in [false, true] {
            let mut sides = one_each([ours, first]);
            sides[0].tie_breaker = if larger { 9 } else { 1 };
            let mut net = Net::new();
            net.loss = 20;
            let (mut agents, now) = agreed(&sides, &mut net);
            sides[1].role = theirs;
            agents[1] = sides[1].agent(&sides[0].remote(), now);
            agents[0].affirm();
            let time = Duration::from_secs(10);
            run(&mut agents, &mut net, now, time, MS);
            assert_agreed(&agents, 1);
            assert!(agents[0].has_consent(1));
        }
    }
}

#[test]
fn the_choice_is_sent_until_it_is_answered() {
    let sides = one_each(USUAL);
    let mut net = Net::new();
    let (agents, now) = agreed(&sides, &mut net);
    for (mut agent, controls) in agents.into_iter().zip([true, false]) {
        agent.affirm();
        let mut sent = Vec::new();
        while let Step::Send { datagram, .. } = agent.poll(now) {
            sent.push(datagram);
        }
        assert_eq!(sent.len(), usize::from(controls));
        assert!(sent.iter().all(|datagram| nominates(datagram)));
        if controls {
            let Step::Wait(Some(until)) = agent.poll(now) else {
                panic!("nothing is sent again");
            };
            assert_eq!(until, now + MS * 500);
            let Step::Send { datagram, .. } = agent.poll(until) else {
                panic!("it is not sent again");
            };
            assert_eq!(datagram, sent[0]);
        }
    }
}

#[test]
fn a_far_end_that_nominates_every_pair_is_followed_to_the_best_one() {
    // RFC 5245 allows that; the pair with the highest priority counts.
    let a = Side::new("a", Role::Controlled, vec![host("10.0.0.1:4000", 1)]);
    let b = Side::new(
        "bb",
        Role::Controlling,
        vec![
            host_at("10.0.1.1:5000", 1, 1000),
            host_at("10.0.1.2:5000", 1, 2000),
        ],
    );
    let start = Instant::now();
    let mut agent = a.agent(&b.remote(), start);
    let mut now = start;
    // The worse one first, then the better one, then the worse one again.
    for (id, remote) in [
        (1, "10.0.1.1:5000"),
        (2, "10.0.1.2:5000"),
        (3, "10.0.1.1:5000"),
    ] {
        let nomination = check(id)
            .attribute(stun::attr::USERNAME, b"afrag:bbfrag")
            .attribute(stun::attr::PRIORITY, &1u32.to_be_bytes())
            .attribute(stun::attr::ICE_CONTROLLING, &2u64.to_be_bytes())
            .attribute(stun::attr::USE_CANDIDATE, &[])
            .finish(Some(credentials("a").password.as_bytes()), true)
            .unwrap();
        agent.receive(addr("10.0.0.1:4000"), addr(remote), &nomination, now);
        // This far end answers only the pair that it nominates now.
        for _ in 0..200 {
            now += MS;
            while let Step::Send { from, to, datagram } = agent.poll(now) {
                let message = Message::parse(&datagram).unwrap();
                if message.class() == Class::Request && to == addr(remote) {
                    let answer = Builder::new(Class::Success, stun::BINDING, message.transaction())
                        .xor_address(stun::attr::XOR_MAPPED_ADDRESS, from)
                        .finish(Some(credentials("bb").password.as_bytes()), true)
                        .unwrap();
                    agent.receive(from, to, &answer, now);
                }
            }
        }
        let expected = if id == 1 {
            "10.0.1.1:5000"
        } else {
            "10.0.1.2:5000"
        };
        let pair: Pair = agent.selected(1).unwrap();
        assert_eq!(pair.remote, addr(expected), "after nomination {id}");
    }
}

#[test]
fn the_checks_are_at_least_50_ms_apart_and_carry_what_the_rfc_asks() {
    let many = |net: &str| {
        (1..=5u16)
            .map(|i| host_at(&format!("{net}.{i}:4000"), 1, i))
            .collect::<Vec<_>>()
    };
    let a = Side::new("a", Role::Controlling, many("10.0.0"));
    let b = Side::new("bb", Role::Controlled, many("10.0.1"));
    let start = Instant::now();
    let mut agent = a.agent(&b.remote(), start);
    let mut now = start;
    let mut seen: HashMap<TransactionId, Instant> = HashMap::new();
    while now < start + Duration::from_secs(5) {
        match agent.poll(now) {
            Step::Wait(until) => now = until.unwrap(),
            Step::Send { datagram, .. } => {
                let message = Message::parse(&datagram).unwrap();
                assert_eq!(
                    message.attribute(stun::attr::USERNAME),
                    Some(&b"bbfrag:afrag"[..])
                );
                assert_eq!(message.check_integrity(b"bb-password-of-22-chars"), Ok(()));
                assert!(message.has_fingerprint());
                // Peer-reflexive (110), whatever the kind of the candidate.
                assert_eq!(message.attribute(stun::attr::PRIORITY).unwrap()[0], 110);
                assert!(message.attribute(stun::attr::ICE_CONTROLLING).is_some());
                assert_eq!(message.attribute(stun::attr::USE_CANDIDATE), None);
                seen.entry(message.transaction()).or_insert(now);
            }
        }
    }
    let mut times: Vec<_> = seen.into_values().collect();
    times.sort();
    assert_eq!(times.len(), 25);
    assert!(times.windows(2).all(|w| w[1] - w[0] >= agent::PACING));
}

#[test]
fn a_flood_of_candidates_is_cut_to_a_hundred_pairs() {
    let many = (1..=200u16)
        .map(|i| host_at(&format!("10.0.1.{i}:5000"), 1, i))
        .collect();
    let a = Side::new("a", Role::Controlling, vec![host("10.0.0.1:4000", 1)]);
    let b = Side::new("bb", Role::Controlled, many);
    let start = Instant::now();
    let mut agent = a.agent(&b.remote(), start);
    let mut now = start;
    let mut to = std::collections::HashSet::new();
    while now < start + Duration::from_secs(30) {
        match agent.poll(now) {
            Step::Send { to: address, .. } => {
                to.insert(address);
            }
            Step::Wait(until) => now = until.unwrap(),
        }
    }
    assert_eq!(to.len(), 100);
    assert!(to.contains(&addr("10.0.1.200:5000")) && !to.contains(&addr("10.0.1.100:5000")));
}

#[test]
fn priorities_are_those_of_the_rfc() {
    // The example of RFC 8839 section 4.2.6.
    assert_eq!(Kind::Host.priority(65_535, 1), 2_130_706_431);
    assert_eq!(Kind::ServerReflexive.priority(65_535, 1), 1_694_498_815);
    assert!(Kind::PeerReflexive.priority(0, 255) > Kind::ServerReflexive.priority(65_535, 1));
    assert!(Kind::Relayed.priority(65_535, 1) < Kind::ServerReflexive.priority(0, 2));
}

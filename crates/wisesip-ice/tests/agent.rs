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

#[test]
fn a_chosen_pair_stays_and_checks_stop_but_answers_go_on() {
    let [a, b] = one_each(USUAL);
    let start = Instant::now();
    let mut agents = [a.agent(&b.remote(), start), b.agent(&a.remote(), start)];
    let mut net = Net::new();
    run(
        &mut agents,
        &mut net,
        start,
        Duration::from_secs(5),
        MS * 500,
    );
    assert_agreed(&agents, 1);
    let later = start + Duration::from_secs(10);
    let [first, second] = &mut agents;
    for agent in [&mut *first, &mut *second] {
        assert_eq!(agent.poll(later), Step::Wait(None));
    }
    // Asterisk goes on checking for the whole call.
    let consent = check(9)
        .attribute(stun::attr::USERNAME, b"afrag:bbfrag")
        .attribute(stun::attr::PRIORITY, &1u32.to_be_bytes())
        .attribute(stun::attr::ICE_CONTROLLED, &2u64.to_be_bytes())
        .finish(Some(credentials("a").password.as_bytes()), true)
        .unwrap();
    assert_eq!(
        code(&answers(first, "10.0.0.2:5000", &consent, later)),
        None
    );
    assert_agreed(&agents, 1);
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

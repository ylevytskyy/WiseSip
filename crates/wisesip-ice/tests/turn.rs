//! The client of a TURN server, with a clock of the test's own and a server that says what it wants.

use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use wisesip_ice::stun::attr;
use wisesip_ice::turn::method::*;
use wisesip_ice::{
    Allocation, Builder, Class, Message, Received, Timing, TransactionId, Turn, TurnConfig,
    TurnError, TurnState, TurnStep, long_term_key,
};

const REALM: &str = "example.org";
const SECOND: Duration = Duration::from_secs(1);

fn relayed() -> SocketAddr {
    "198.51.100.1:50000".parse().unwrap()
}

fn mapped() -> SocketAddr {
    "203.0.113.5:4242".parse().unwrap()
}

fn peer() -> SocketAddr {
    "192.0.2.7:9000".parse().unwrap()
}

fn key() -> [u8; 16] {
    long_term_key("anna", REALM, "secret")
}

fn config() -> TurnConfig {
    let mut last = 0u8;
    TurnConfig {
        username: "anna".to_string(),
        password: "secret".to_string(),
        transactions: Box::new(move || {
            last += 1;
            TransactionId([last; 12])
        }),
        timing: Timing::default(),
        both: true,
    }
}

/// Everything that goes out now.
fn sent(turn: &mut Turn, now: Instant) -> Vec<Vec<u8>> {
    let mut all = Vec::new();
    while let TurnStep::Send(datagram) = turn.poll(now) {
        all.push(datagram);
        assert!(all.len() < 200, "it never stops");
    }
    all
}

fn one(turn: &mut Turn, now: Instant) -> Vec<u8> {
    let mut all = sent(turn, now);
    assert_eq!(all.len(), 1, "one datagram");
    all.remove(0)
}

fn is(request: &[u8], method: u16) -> bool {
    Message::parse(request).is_ok_and(|m| (m.class(), m.method()) == (Class::Request, method))
}

fn refusal(request: &[u8], code: u16, nonce: &str) -> Vec<u8> {
    let message = Message::parse(request).unwrap();
    Builder::new(Class::Error, message.method(), message.transaction())
        .attribute(
            attr::ERROR_CODE,
            &[0, 0, (code / 100) as u8, (code % 100) as u8, b'N', b'o'],
        )
        .attribute(attr::REALM, REALM.as_bytes())
        .attribute(attr::NONCE, nonce.as_bytes())
        .finish(None, false)
        .unwrap()
}

/// The request is signed with the password and has this nonce.
fn signed(request: &[u8], nonce: &str) -> bool {
    let message = Message::parse(request).unwrap();
    message.attribute(attr::USERNAME) == Some(b"anna")
        && message.attribute(attr::REALM) == Some(REALM.as_bytes())
        && message.attribute(attr::NONCE) == Some(nonce.as_bytes())
        && message.check_integrity(&key()).is_ok()
}

#[test]
fn turn_answers_401_with_one_signed_allocate() {
    let now = Instant::now();
    let mut turn = Turn::new(config(), now);
    let first = one(&mut turn, now);
    assert!(is(&first, ALLOCATE));
    let message = Message::parse(&first).unwrap();
    assert_eq!(
        message.attribute(attr::REQUESTED_TRANSPORT),
        Some(&[17, 0, 0, 0][..])
    );
    assert!(
        message.attribute(attr::USERNAME).is_none(),
        "no name unasked"
    );
    turn.receive(&refusal(&first, 401, "n1"), now);
    let second = one(&mut turn, now);
    assert!(is(&second, ALLOCATE) && signed(&second, "n1"));
    assert_ne!(
        message.transaction(),
        Message::parse(&second).unwrap().transaction()
    );
    assert_eq!(turn.state(), &TurnState::Asking);
}

/// The server's yes, signed.
fn granted(request: &[u8], with: impl FnOnce(Builder) -> Builder) -> Vec<u8> {
    let message = Message::parse(request).unwrap();
    with(Builder::new(
        Class::Success,
        message.method(),
        message.transaction(),
    ))
    .finish(Some(&key()), false)
    .unwrap()
}

fn allocated(request: &[u8], seconds: u32) -> Vec<u8> {
    granted(request, |yes| {
        yes.xor_address(attr::XOR_RELAYED_ADDRESS, relayed())
            .xor_address(attr::XOR_MAPPED_ADDRESS, mapped())
            .attribute(attr::LIFETIME, &seconds.to_be_bytes())
    })
}

/// A client with its allocation, which lasts `seconds`.
fn lasting(seconds: u32, now: Instant) -> Turn {
    let mut turn = Turn::new(config(), now);
    let first = one(&mut turn, now);
    turn.receive(&refusal(&first, 401, "n1"), now);
    let second = one(&mut turn, now);
    turn.receive(&allocated(&second, seconds), now);
    assert_eq!(turn.state(), &TurnState::Allocated(only_ipv4()));
    turn
}

fn only_ipv4() -> Allocation {
    Allocation {
        relayed: relayed(),
        other: None,
        mapped: mapped(),
    }
}

fn relayed_v6() -> SocketAddr {
    "[2001:db8:1::1]:50001".parse().unwrap()
}

fn peer_v6() -> SocketAddr {
    "[2001:db8:2::7]:9000".parse().unwrap()
}

/// The Allocate request that comes after the first 401.
fn asked(turn: &mut Turn, now: Instant) -> Vec<u8> {
    let first = one(turn, now);
    assert!(is(&first, ALLOCATE) && wants_both(&first));
    turn.receive(&refusal(&first, 401, "n1"), now);
    one(turn, now)
}

/// Whether it asks for an address of IPv6 beside that of IPv4 (RFC 8656 section 18.11).
fn wants_both(request: &[u8]) -> bool {
    let message = Message::parse(request).unwrap();
    match message.attribute(0x8000) {
        Some(value) => {
            assert_eq!(value, [2, 0, 0, 0]);
            true
        }
        None => false,
    }
}

/// The answer to an Allocate, with these relayed addresses in this order.
fn given(request: &[u8], relayed: &[SocketAddr]) -> Vec<u8> {
    granted(request, |yes| {
        let each = relayed.iter();
        each.fold(yes, |yes, at| {
            yes.xor_address(attr::XOR_RELAYED_ADDRESS, *at)
        })
        .xor_address(attr::XOR_MAPPED_ADDRESS, mapped())
        .attribute(attr::LIFETIME, &600u32.to_be_bytes())
    })
}

#[test]
fn turn_gets_an_address_of_each_family() {
    for order in [[relayed(), relayed_v6()], [relayed_v6(), relayed()]] {
        let now = Instant::now();
        let mut turn = Turn::new(config(), now);
        let request = asked(&mut turn, now);
        assert!(wants_both(&request) && signed(&request, "n1"));
        turn.receive(&given(&request, &order), now);
        let both = Allocation {
            other: Some(relayed_v6()),
            ..only_ipv4()
        };
        assert_eq!(turn.state(), &TurnState::Allocated(both));
        for peer in [peer(), peer_v6()] {
            turn.send(peer, b"hello", now);
            let permit = one(&mut turn, now);
            assert!(is(&permit, CREATE_PERMISSION));
            turn.receive(&yes(&permit), now);
            assert_eq!(indicated(&one(&mut turn, now)), (peer, b"hello".to_vec()));
        }
    }
}

#[test]
fn turn_goes_on_with_the_one_address_that_a_server_gives() {
    let nowhere: SocketAddr = "[::]:0".parse().unwrap();
    for given_ones in [
        vec![relayed()],
        vec![relayed(), nowhere],
        vec![nowhere, relayed()],
    ] {
        let now = Instant::now();
        let mut turn = Turn::new(config(), now);
        let request = asked(&mut turn, now);
        turn.receive(&given(&request, &given_ones), now);
        assert_eq!(turn.state(), &TurnState::Allocated(only_ipv4()));
        turn.permit(peer_v6().ip(), now);
        assert_eq!(sent(&mut turn, now).len(), 0, "no permission for IPv6");
    }
}

#[test]
fn turn_asks_for_one_address_when_the_server_refuses_to_give_both() {
    for code in [400, 420, 440, 508] {
        let now = Instant::now();
        let mut turn = Turn::new(config(), now);
        let request = asked(&mut turn, now);
        turn.receive(&refusal(&request, code, "n1"), now);
        let request = one(&mut turn, now);
        assert!(is(&request, ALLOCATE) && signed(&request, "n1"));
        assert!(!wants_both(&request), "after a {code}");
        turn.receive(&refusal(&request, 438, "n2"), now);
        let request = one(&mut turn, now);
        assert!(!wants_both(&request) && signed(&request, "n2"));
        turn.receive(&allocated(&request, 600), now);
        assert_eq!(turn.state(), &TurnState::Allocated(only_ipv4()));
    }
}

#[test]
fn turn_asks_for_ipv6_only_if_it_is_to() {
    let now = Instant::now();
    let config = TurnConfig {
        both: false,
        ..config()
    };
    let mut turn = Turn::new(config, now);
    let first = one(&mut turn, now);
    turn.receive(&refusal(&first, 401, "n1"), now);
    let second = one(&mut turn, now);
    assert!(!wants_both(&first) && !wants_both(&second));
}

#[test]
fn turn_asks_no_third_time_when_the_server_has_nothing_to_give() {
    // Nothing would change with only one address: the server is full, or does not want us.
    for (code, more) in [(486, 0), (403, 0), (508, 1)] {
        let now = Instant::now();
        let mut turn = Turn::new(config(), now);
        let request = asked(&mut turn, now);
        turn.receive(&refusal(&request, code, "n1"), now);
        for _ in 0..more {
            let request = one(&mut turn, now);
            turn.receive(&refusal(&request, code, "n1"), now);
        }
        assert_eq!(
            sent(&mut turn, now + 60 * SECOND).len(),
            0,
            "after a {code}"
        );
        let state = turn.state();
        assert!(
            matches!(state, TurnState::Failed(TurnError::Refused { code: c, .. }) if *c == code),
            "{state:?}"
        );
    }
}

fn yes(request: &[u8]) -> Vec<u8> {
    granted(request, |yes| yes)
}

fn wake(turn: &mut Turn, now: Instant) -> Option<Instant> {
    match turn.poll(now) {
        TurnStep::Wait(at) => at,
        TurnStep::Send(_) => panic!("something to send"),
    }
}

/// A server that says yes to everything, for `length`: what it was asked and when.
fn served(turn: &mut Turn, start: Instant, length: Duration) -> Vec<(u16, Duration)> {
    let (mut now, mut asked) = (start, Vec::new());
    while now < start + length {
        for request in sent(turn, now) {
            let method = Message::parse(&request).unwrap().method();
            asked.push((method, now - start));
            let answer = match method {
                REFRESH => granted(&request, |yes| {
                    yes.attribute(attr::LIFETIME, &600u32.to_be_bytes())
                }),
                _ => yes(&request),
            };
            turn.receive(&answer, now);
        }
        now = wake(turn, now).expect("it always has something to refresh");
    }
    asked
}

#[test]
fn turn_gives_up_on_wrong_credentials_at_once() {
    let now = Instant::now();
    let mut turn = Turn::new(config(), now);
    for nonce in ["n1", "n2"] {
        let request = one(&mut turn, now);
        turn.receive(&refusal(&request, 401, nonce), now);
    }
    assert_eq!(sent(&mut turn, now + 60 * SECOND).len(), 0);
    let TurnState::Failed(why) = turn.state() else {
        panic!("{:?}", turn.state());
    };
    assert!(matches!(why, TurnError::Refused { code: 401, .. }));
    assert!(!format!("{why} {why:?}").contains("secret"));
}

#[test]
fn turn_takes_a_new_nonce_once_for_each_request() {
    let now = Instant::now();
    let mut turn = Turn::new(config(), now);
    let first = one(&mut turn, now);
    turn.receive(&refusal(&first, 401, "n1"), now);
    let second = one(&mut turn, now);
    turn.receive(&refusal(&second, 438, "n2"), now);
    let third = one(&mut turn, now);
    assert!(is(&third, ALLOCATE) && signed(&third, "n2"));
    turn.receive(&allocated(&third, 600), now);
    // Later requests have the new nonce at once, and may meet another one.
    turn.permit(peer().ip(), now);
    let permission = one(&mut turn, now);
    assert!(is(&permission, CREATE_PERMISSION) && signed(&permission, "n2"));
    turn.receive(&refusal(&permission, 438, "n3"), now);
    let again = one(&mut turn, now);
    assert!(is(&again, CREATE_PERMISSION) && signed(&again, "n3"));
    turn.receive(&refusal(&again, 438, "n4"), now);
    assert_eq!(sent(&mut turn, now).len(), 0, "not a third time");
    assert_eq!(turn.wrap(peer(), b"x"), None);
}

#[test]
fn turn_refreshes_allocation_permission_and_channel_before_they_end() {
    let start = Instant::now();
    let mut turn = lasting(600, start);
    turn.permit(peer().ip(), start);
    turn.bind(peer(), start);
    let asked = served(&mut turn, start, 3600 * SECOND);
    for (method, lasts) in [
        (REFRESH, 600),
        (CREATE_PERMISSION, 300),
        (CHANNEL_BIND, 600),
    ] {
        // The allocation itself was made at the start.
        let mut last = Duration::ZERO;
        let times = asked
            .iter()
            .filter(|(m, _)| *m == method)
            .map(|(_, at)| *at);
        for at in times.chain([3600 * SECOND]) {
            let left = (lasts * SECOND).checked_sub(at - last);
            // A lost request may take 40 s to be answered.
            assert!(
                at == 3600 * SECOND || left >= Some(40 * SECOND),
                "{method} at {at:?}"
            );
            assert!(left.is_some(), "{method} ended before {at:?}");
            last = at;
        }
        let count = asked.iter().filter(|(m, _)| *m == method).count();
        assert!((6..=16).contains(&count), "{method}: {count} times an hour");
    }
}

#[test]
fn turn_goes_by_the_lifetime_that_the_server_gives() {
    let start = Instant::now();
    for (seconds, wait) in [(600, 540), (90, 45), (0, 1), (u32::MAX, 3540)] {
        let mut turn = lasting(seconds, start);
        assert_eq!(
            wake(&mut turn, start),
            Some(start + wait * SECOND),
            "{seconds}"
        );
    }
}

#[test]
fn turn_loses_the_relay_when_a_refresh_is_refused_or_never_answered() {
    let start = Instant::now();
    let at = start + 540 * SECOND;
    let mut refused = lasting(600, start);
    let request = one(&mut refused, at);
    assert!(is(&request, REFRESH));
    refused.receive(&refusal(&request, 437, "n1"), at);
    assert!(matches!(
        refused.state(),
        TurnState::Failed(TurnError::Refused { code: 437, .. })
    ));
    let mut silent = lasting(600, start);
    let mut now = at;
    let mut requests = 0;
    loop {
        requests += sent(&mut silent, now).len();
        match wake(&mut silent, now) {
            Some(next) => now = next,
            None => break,
        }
    }
    assert_eq!(requests, 7);
    assert_eq!(now - at, Duration::from_millis(39_500));
    assert_eq!(silent.state(), &TurnState::Failed(TurnError::NoAnswer));
}

/// The peer and the data of a Send indication.
fn indicated(datagram: &[u8]) -> (SocketAddr, Vec<u8>) {
    let message = Message::parse(datagram).unwrap();
    assert_eq!(
        (message.class(), message.method()),
        (Class::Indication, SEND)
    );
    (
        message.xor_address(attr::XOR_PEER_ADDRESS).unwrap(),
        message.attribute(attr::DATA).unwrap().to_vec(),
    )
}

#[test]
fn turn_sends_when_it_has_the_permission_and_not_before() {
    let now = Instant::now();
    let mut turn = lasting(600, now);
    turn.send(peer(), b"check", now);
    let request = one(&mut turn, now);
    assert!(is(&request, CREATE_PERMISSION) && signed(&request, "n1"));
    let asked = Message::parse(&request).unwrap();
    let ip = asked.xor_address(attr::XOR_PEER_ADDRESS).unwrap().ip();
    assert_eq!(ip, peer().ip());
    assert_eq!(turn.wrap(peer(), b"media"), None, "media does not wait");
    turn.receive(&yes(&request), now);
    assert_eq!(indicated(&one(&mut turn, now)), (peer(), b"check".to_vec()));
    let media = turn.wrap(peer(), b"media").unwrap();
    assert_eq!(indicated(&media), (peer(), b"media".to_vec()));
    // The permission is for the whole address.
    let other = SocketAddr::new(peer().ip(), 1);
    turn.send(other, b"more", now);
    assert_eq!(indicated(&one(&mut turn, now)), (other, b"more".to_vec()));
}

#[test]
fn turn_uses_a_channel_once_it_is_bound() {
    let now = Instant::now();
    let mut turn = lasting(600, now);
    turn.permit(peer().ip(), now);
    let request = one(&mut turn, now);
    turn.receive(&yes(&request), now);
    turn.bind(peer(), now);
    turn.bind(peer(), now);
    let request = one(&mut turn, now);
    assert!(is(&request, CHANNEL_BIND) && signed(&request, "n1"));
    let message = Message::parse(&request).unwrap();
    assert_eq!(
        message.attribute(attr::CHANNEL_NUMBER),
        Some(&[0x40, 0, 0, 0][..])
    );
    assert_eq!(message.xor_address(attr::XOR_PEER_ADDRESS), Some(peer()));
    assert_eq!(indicated(&turn.wrap(peer(), b"a").unwrap()).0, peer());
    turn.receive(&yes(&request), now);
    let framed = [0x40, 0, 0, 5, b'm', b'e', b'd', b'i', b'a'];
    assert_eq!(turn.wrap(peer(), b"media").unwrap(), framed);
    assert_eq!(
        turn.receive(&framed, now),
        Received::Data {
            peer: peer(),
            data: b"media"
        }
    );
    // Another peer has a number of its own.
    let other = SocketAddr::new(peer().ip(), 1);
    turn.bind(other, now);
    let request = one(&mut turn, now);
    turn.receive(&yes(&request), now);
    assert_eq!(turn.wrap(other, b"").unwrap(), [0x40, 1, 0, 0]);
}

#[test]
fn turn_goes_on_without_a_channel_that_is_refused() {
    let now = Instant::now();
    let mut turn = lasting(600, now);
    turn.permit(peer().ip(), now);
    turn.bind(peer(), now);
    for request in sent(&mut turn, now) {
        let answer = match is(&request, CHANNEL_BIND) {
            true => refusal(&request, 400, "n1"),
            false => yes(&request),
        };
        turn.receive(&answer, now);
    }
    assert_eq!(indicated(&turn.wrap(peer(), b"a").unwrap()).0, peer());
    assert!(turn.allocation().is_some());
}

/// The server has a bad moment: neither a 5xx nor silence costs the peer for good.
#[test]
fn turn_asks_again_when_a_permission_is_not_renewed() {
    for silent in [false, true] {
        let start = Instant::now();
        let mut turn = lasting(3600, start);
        turn.permit(peer().ip(), start);
        served(&mut turn, start, 200 * SECOND);
        let (mut now, mut failed) = (start + 200 * SECOND, 0);
        while failed == 0 || (silent && now < start + 285 * SECOND) {
            for request in sent(&mut turn, now) {
                assert!(is(&request, CREATE_PERMISSION));
                failed += 1;
                if !silent {
                    turn.receive(&refusal(&request, 508, "n1"), now);
                }
            }
            now += SECOND;
        }
        assert!(turn.is_permitted(peer().ip()), "silent: {silent}");
        let asked = served(&mut turn, now, 60 * SECOND);
        assert!(asked.iter().any(|(method, _)| *method == CREATE_PERMISSION));
    }
}

#[test]
fn turn_keeps_the_relay_when_one_peer_is_forbidden() {
    let now = Instant::now();
    let mut turn = lasting(600, now);
    let forbidden: SocketAddr = "10.0.0.1:9000".parse().unwrap();
    turn.send(forbidden, b"check", now);
    turn.send(peer(), b"check", now);
    for request in sent(&mut turn, now) {
        let asked = Message::parse(&request).unwrap();
        let ip = asked.xor_address(attr::XOR_PEER_ADDRESS).unwrap().ip();
        let answer = match ip == forbidden.ip() {
            true => refusal(&request, 403, "n1"),
            false => yes(&request),
        };
        turn.receive(&answer, now);
    }
    assert_eq!(indicated(&one(&mut turn, now)).0, peer());
    turn.send(forbidden, b"check", now);
    assert_eq!(sent(&mut turn, now).len(), 0, "it is not asked for again");
    assert!(turn.allocation().is_some());
}

#[test]
fn turn_unwraps_only_what_comes_from_a_peer_it_knows() {
    let now = Instant::now();
    let mut turn = lasting(600, now);
    turn.permit(peer().ip(), now);
    let from = |peer| {
        Builder::new(Class::Indication, DATA, TransactionId([1; 12]))
            .xor_address(attr::XOR_PEER_ADDRESS, peer)
            .attribute(attr::DATA, b"hello")
            .finish(None, false)
            .unwrap()
    };
    let known = from(peer());
    assert_eq!(
        turn.receive(&known, now),
        Received::Data {
            peer: peer(),
            data: b"hello"
        }
    );
    let stranger = from("192.0.2.8:9000".parse().unwrap());
    assert_eq!(turn.receive(&stranger, now), Received::Handled);
    // A channel that nobody bound, and one cut short.
    assert_eq!(turn.receive(&[0x40, 0, 0, 1, 7], now), Received::Handled);
    turn.bind(peer(), now);
    assert_eq!(turn.receive(&[0x40, 0, 0, 2, 7], now), Received::Handled);
    assert_eq!(turn.receive(&[0x40, 0], now), Received::Other);
    // The answer to a Binding request to the same server is somebody else's.
    let binding = Builder::new(Class::Success, 1, TransactionId([9; 12]));
    let binding = binding.finish(None, false).unwrap();
    assert_eq!(turn.receive(&binding, now), Received::Other);
}

#[test]
fn turn_ignores_a_success_that_the_server_did_not_sign() {
    let now = Instant::now();
    let mut turn = Turn::new(config(), now);
    let first = one(&mut turn, now);
    turn.receive(&refusal(&first, 401, "n1"), now);
    let second = one(&mut turn, now);
    let message = Message::parse(&second).unwrap();
    for key in [None, Some(&b"another key"[..])] {
        let forged = Builder::new(Class::Success, ALLOCATE, message.transaction())
            .xor_address(
                attr::XOR_RELAYED_ADDRESS,
                "192.0.2.66:6666".parse().unwrap(),
            )
            .xor_address(attr::XOR_MAPPED_ADDRESS, mapped())
            .finish(key, false)
            .unwrap();
        turn.receive(&forged, now);
        assert_eq!(turn.state(), &TurnState::Asking);
    }
    turn.receive(&allocated(&second, 600), now);
    assert_eq!(turn.allocation().unwrap().relayed, relayed());
}

#[test]
fn turn_gives_the_relay_back() {
    let now = Instant::now();
    let mut turn = lasting(600, now);
    turn.permit(peer().ip(), now);
    turn.release(now);
    let request = one(&mut turn, now);
    assert!(is(&request, REFRESH) && signed(&request, "n1"));
    let message = Message::parse(&request).unwrap();
    assert_eq!(message.attribute(attr::LIFETIME), Some(&[0; 4][..]));
    turn.receive(&refusal(&request, 438, "n2"), now);
    let request = one(&mut turn, now);
    let message = Message::parse(&request).unwrap();
    assert!(signed(&request, "n2") && message.attribute(attr::LIFETIME) == Some(&[0; 4][..]));
    assert_eq!(turn.state(), &TurnState::Releasing);
    turn.receive(&yes(&request), now);
    assert_eq!(turn.state(), &TurnState::Released);
    assert_eq!(wake(&mut turn, now), None);
    assert_eq!(turn.wrap(peer(), b"late"), None);
}

/// The server may have made it, and its answer is on the way.
#[test]
fn turn_gives_back_a_relay_that_it_has_not_heard_of_yet() {
    let now = Instant::now();
    let mut turn = Turn::new(config(), now);
    let first = one(&mut turn, now);
    let mut early = Turn::new(config(), now);
    early.release(now);
    assert_eq!(early.state(), &TurnState::Released);
    turn.receive(&refusal(&first, 401, "n1"), now);
    turn.release(now);
    assert!(is(&one(&mut turn, now), REFRESH));
}

#[test]
fn turn_asks_for_few_permissions_however_many_peers_there_are() {
    let now = Instant::now();
    let mut turn = lasting(600, now);
    for last in 0..=255 {
        turn.send(SocketAddr::from(([192, 0, 2, last], 9)), b"check", now);
    }
    assert_eq!(sent(&mut turn, now).len(), 32);
    // An IPv4 relay has no way to an IPv6 address.
    let mut turn = lasting(600, now);
    turn.permit("2001:db8::1".parse().unwrap(), now);
    assert_eq!(sent(&mut turn, now).len(), 0);
}

/// A connection loses nothing: a request goes out once, and the server has as long for its answer.
#[test]
fn turn_sends_nothing_twice_on_a_connection() {
    let start = Instant::now();
    let config = TurnConfig {
        timing: Timing::reliable(),
        ..config()
    };
    let mut turn = Turn::new(config, start);
    one(&mut turn, start);
    let TurnStep::Wait(Some(end)) = turn.poll(start) else {
        panic!("it does not wait for the answer");
    };
    assert_eq!(end - start, Duration::from_millis(39_500));
    assert_eq!(turn.poll(end), TurnStep::Wait(None));
    assert_eq!(*turn.state(), TurnState::Failed(TurnError::NoAnswer));
}

/// The connection to the server has ended, and with it the relay.
#[test]
fn turn_loses_the_relay_with_the_connection() {
    let start = Instant::now();
    let why = || "gone".to_string();
    let mut turn = lasting(600, start);
    turn.permit(peer().ip(), start);
    turn.lose(why());
    assert_eq!(*turn.state(), TurnState::Failed(TurnError::Lost(why())));
    assert_eq!(turn.poll(start + SECOND * 700), TurnStep::Wait(None));
    assert_eq!(turn.wrap(peer(), b"audio"), None);

    // One that is given back needs nothing more, and one that is over stays as it was.
    let mut turn = lasting(600, start);
    turn.release(start);
    turn.lose(why());
    assert_eq!(*turn.state(), TurnState::Released);
    turn.lose(why());
    assert_eq!(*turn.state(), TurnState::Released);
}

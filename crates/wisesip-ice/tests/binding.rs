//! One question to a STUN server: when it is sent again, what ends it and what is ignored.

use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use wisesip_ice::stun::attr;
use wisesip_ice::{Binding, BindingError, Builder, Class, Message, Step, Timing, TransactionId};

const ID: TransactionId = TransactionId([9; 12]);

fn server() -> SocketAddr {
    "198.51.100.1:3478".parse().unwrap()
}

fn asked() -> Binding {
    Binding::new(server(), ID, Timing::default(), Instant::now())
}

fn answer(class: Class, id: TransactionId) -> Builder {
    Builder::new(class, 1, id)
}

fn mapped() -> SocketAddr {
    "203.0.113.5:4242".parse().unwrap()
}

fn good() -> Vec<u8> {
    answer(Class::Success, ID)
        .xor_address(attr::XOR_MAPPED_ADDRESS, mapped())
        .finish(None, false)
        .unwrap()
}

/// The example of RFC 8489 section 6.2.1.
#[test]
fn an_unanswered_request_is_sent_seven_times_and_given_up_after_39_and_a_half_seconds() {
    let start = Instant::now();
    let mut binding = Binding::new(server(), ID, Timing::default(), start);
    let mut now = start;
    let mut sent = Vec::new();
    loop {
        match binding.poll(now) {
            Step::Send(bytes) => {
                let message = Message::parse(bytes).unwrap();
                assert_eq!((message.class(), message.method()), (Class::Request, 1));
                assert_eq!(message.transaction(), ID);
                sent.push((now - start).as_millis());
            }
            Step::Wait(until) => {
                assert!(until > now);
                assert!(matches!(
                    binding.poll(until - Duration::from_millis(1)),
                    Step::Wait(_)
                ));
                now = until;
            }
            Step::TimedOut => break,
        }
    }
    assert_eq!(sent, [0, 500, 1500, 3500, 7500, 15500, 31500]);
    assert_eq!((now - start).as_millis(), 39500);
}

#[test]
fn the_answer_is_the_mapped_address() {
    assert_eq!(asked().receive(server(), &good()), Some(Ok(mapped())));
}

#[test]
fn what_is_not_the_answer_is_ignored() {
    let elsewhere: SocketAddr = "198.51.100.2:3478".parse().unwrap();
    let other_port: SocketAddr = "198.51.100.1:3479".parse().unwrap();
    assert_eq!(asked().receive(elsewhere, &good()), None);
    assert_eq!(asked().receive(other_port, &good()), None);
    let write = |builder: Builder| {
        builder
            .xor_address(attr::XOR_MAPPED_ADDRESS, mapped())
            .finish(None, false)
            .unwrap()
    };
    for (what, bytes) in [
        (
            "another transaction",
            write(answer(Class::Success, TransactionId([8; 12]))),
        ),
        ("a request", write(answer(Class::Request, ID))),
        ("an indication", write(answer(Class::Indication, ID))),
        ("another method", write(Builder::new(Class::Success, 3, ID))),
        ("not STUN", b"hello, is anyone there?".to_vec()),
    ] {
        assert_eq!(asked().receive(server(), &bytes), None, "{what}");
    }
}

#[test]
fn an_error_response_is_reported_with_its_code() {
    let bytes = answer(Class::Error, ID)
        .attribute(attr::ERROR_CODE, b"\0\0\x04\x00Bad Request")
        .finish(None, false)
        .unwrap();
    assert_eq!(
        asked().receive(server(), &bytes),
        Some(Err(BindingError::Refused {
            code: 400,
            reason: "Bad Request".to_owned()
        }))
    );
}

#[test]
fn an_answer_we_cannot_use_ends_the_question() {
    let no_address = answer(Class::Success, ID).finish(None, false).unwrap();
    assert_eq!(
        asked().receive(server(), &no_address),
        Some(Err(BindingError::Unusable))
    );
    let no_code = answer(Class::Error, ID).finish(None, false).unwrap();
    assert_eq!(
        asked().receive(server(), &no_code),
        Some(Err(BindingError::Unusable))
    );
    // RFC 8489 section 6.3.3: one that must be understood, and is not.
    let unknown = answer(Class::Success, ID)
        .attribute(0x7abc, b"")
        .xor_address(attr::XOR_MAPPED_ADDRESS, mapped())
        .finish(None, false)
        .unwrap();
    assert_eq!(
        asked().receive(server(), &unknown),
        Some(Err(BindingError::Unusable))
    );
}

/// Servers from before RFC 5389 add these; they are known, only of no use to us.
#[test]
fn attributes_of_old_servers_do_not_spoil_the_answer() {
    let address = [0, 1, 0x0d, 0x96, 198, 51, 100, 1];
    let bytes = answer(Class::Success, ID)
        .attribute(0x0001, &address)
        .attribute(0x0004, &address)
        .attribute(0x0005, &address)
        .xor_address(attr::XOR_MAPPED_ADDRESS, mapped())
        .finish(None, false)
        .unwrap();
    assert_eq!(asked().receive(server(), &bytes), Some(Ok(mapped())));
}

/// The timing comes from the application: no value of it may stop the program.
#[test]
fn an_extreme_timing_does_no_harm() {
    let now = Instant::now();
    for (first_wait, requests, last_wait) in [
        (Duration::MAX, 1, 16),
        (Duration::MAX, 7, 16),
        (Duration::MAX / 2, 3, u32::MAX),
        (Duration::ZERO, 200, 0),
        (Duration::from_millis(500), u32::MAX, 16),
        (Duration::from_millis(500), 0, 16),
    ] {
        let timing = Timing {
            first_wait,
            requests,
            last_wait,
        };
        let mut binding = Binding::new(server(), ID, timing, now);
        let mut at = now;
        for _ in 0..200 {
            match binding.poll(at) {
                Step::Send(_) => {}
                Step::Wait(until) => at = until,
                Step::TimedOut => break,
            }
        }
    }
}

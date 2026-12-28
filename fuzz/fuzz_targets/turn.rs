#![no_main]

use libfuzzer_sys::fuzz_target;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};
use wisesip_ice::stun::attr;
use wisesip_ice::{
    Builder, Class, Message, Received, Timing, TransactionId, Turn, TurnConfig, TurnStep,
    long_term_key,
};

const REALM: &str = "r";

/// The input tells what the server sends and what we do, two bytes for each step. The server knows
/// the requests and the password, so that the answers get past the transaction and the signature.
fn run(data: &[u8]) {
    let mut last = 0u64;
    let config = TurnConfig {
        username: "u".into(),
        password: "p".into(),
        transactions: Box::new(move || {
            last += 1;
            let mut id = [0; 12];
            id[..8].copy_from_slice(&last.to_be_bytes());
            TransactionId(id)
        }),
        timing: Timing::default(),
        both: true,
    };
    let key = long_term_key("u", REALM, "p");
    let peers: [SocketAddr; 3] = [
        ([192, 0, 2, 1], 9).into(),
        ([192, 0, 2, 2], 9).into(),
        "[2001:db8::1]:9".parse().unwrap(),
    ];
    let mut now = Instant::now();
    let mut turn = Turn::new(config, now);
    let mut request = Vec::new();
    let mut rest = data;
    while let [what, how, tail @ ..] = rest {
        rest = tail;
        let peer = peers[usize::from(how % 3)];
        // What the server says, of its own or raw from the input.
        let length = usize::from(*how).min(rest.len());
        let mut answer = None;
        match what % 10 {
            0 => now += Duration::from_secs(u64::from(*how) * 4),
            1 => turn.permit(peer.ip(), now),
            2 => turn.bind(peer, now),
            3 => turn.send(peer, &rest[..length], now),
            4 => {
                let _ = turn.wrap(peer, &rest[..length]);
            }
            5 if how % 16 == 0 => turn.release(now),
            5 if how % 16 == 1 => turn.lose("closed".into()),
            6 => answer = Some(rest[..length].to_vec()),
            7 => {
                let mut framed = vec![0x40, how % 4, 0, length as u8];
                framed.extend(&rest[..length]);
                answer = Some(framed);
            }
            8 | 9 => {
                if let Ok(asked) = Message::parse(&request) {
                    let yes = what % 10 == 8;
                    let class = if yes { Class::Success } else { Class::Error };
                    let code: [u8; 2] = [[4, 1], [4, 38], [4, 3], [5, 8]][usize::from(how % 4)];
                    let lifetime = u32::from(*how) * 16;
                    let mut said = Builder::new(class, asked.method(), asked.transaction());
                    if yes {
                        // Of the other family too, or of the same one twice.
                        if how % 4 != 0 {
                            let second = peers[usize::from(how % 4 - 1)];
                            said = said.xor_address(attr::XOR_RELAYED_ADDRESS, second);
                        }
                        said = said
                            .xor_address(
                                attr::XOR_RELAYED_ADDRESS,
                                peers[usize::from(how / 128) * 2],
                            )
                            .xor_address(attr::XOR_MAPPED_ADDRESS, peers[1])
                            .attribute(attr::LIFETIME, &lifetime.to_be_bytes());
                    } else {
                        said = said
                            .attribute(attr::ERROR_CODE, &[0, 0, code[0], code[1]])
                            .attribute(attr::REALM, REALM.as_bytes())
                            .attribute(attr::NONCE, &[*how]);
                    }
                    answer = said.finish(yes.then_some(&key[..]), false).ok();
                }
            }
            _ => {}
        }
        if let Some(answer) = answer
            && let Received::Data { data, .. } = turn.receive(&answer, now)
        {
            assert!(data.len() <= answer.len());
        }
        let mut sent = 0;
        loop {
            match turn.poll(now) {
                TurnStep::Send(datagram) => {
                    if Message::parse(&datagram).is_ok_and(|m| m.class() == Class::Request) {
                        request = datagram;
                    }
                }
                TurnStep::Wait(until) => {
                    assert!(until.is_none_or(|until| until > now), "it would spin");
                    break;
                }
            }
            sent += 1;
            assert!(sent < 1000, "it never stops");
        }
    }
}

fuzz_target!(|data: &[u8]| run(data));

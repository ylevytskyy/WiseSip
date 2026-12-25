#![no_main]

use libfuzzer_sys::fuzz_target;
use std::time::Instant;
use wisesip_ice::stun::attr;
use wisesip_ice::{Binding, Builder, Message, Timing};

const KINDS: [u16; 9] = [
    attr::MAPPED_ADDRESS,
    attr::USERNAME,
    attr::ERROR_CODE,
    attr::REALM,
    attr::NONCE,
    attr::XOR_MAPPED_ADDRESS,
    attr::PRIORITY,
    attr::SOFTWARE,
    attr::ICE_CONTROLLED,
];
const KEY: &[u8] = b"key";

fn check(bytes: &[u8]) {
    let Ok(first) = Message::parse(bytes) else {
        return;
    };
    assert_eq!(bytes.len() % 4, 0);
    let _ = first.check_integrity(KEY);
    let _ = first.unknown_required(&KINDS);
    if let Some((code, _)) = first.error_code() {
        assert!((300..=699).contains(&code));
    }
    // What we write from a parsed message must read back the same.
    let mut builder = Builder::new(first.class(), first.method(), first.transaction());
    for kind in KINDS {
        if let Some(value) = first.attribute(kind) {
            builder = builder.attribute(kind, value);
        }
    }
    let Ok(written) = builder.finish(Some(KEY), true) else {
        // Only one that is near the limit already grows past it.
        assert!(bytes.len() > 65_000);
        return;
    };
    let second = Message::parse(&written).expect("a written message must parse");
    assert_eq!(
        (second.class(), second.method(), second.transaction()),
        (first.class(), first.method(), first.transaction())
    );
    for kind in KINDS {
        assert_eq!(second.attribute(kind), first.attribute(kind));
    }
    assert_eq!(second.xor_mapped_address(), first.xor_mapped_address());
    assert_eq!(second.check_integrity(KEY), Ok(()));
    assert!(second.has_fingerprint());
    // The answer to a question must do no harm either.
    let server = ([192, 0, 2, 1], 3478).into();
    let mut binding = Binding::new(
        server,
        first.transaction(),
        Timing::default(),
        Instant::now(),
    );
    let _ = binding.receive(server, bytes);
}

fuzz_target!(|data: &[u8]| {
    check(data);
    // The same input as a type, a transaction and attributes behind a right header, so that the
    // cookie and the length do not have to be found by chance.
    if let Some((head, attributes)) = data.split_at_checked(14)
        && let Ok(len) = u16::try_from(attributes.len() & !3)
    {
        let mut message = vec![head[0] & 0x3f, head[1]];
        message.extend(len.to_be_bytes());
        message.extend(0x2112_a442u32.to_be_bytes());
        message.extend(&head[2..]);
        message.extend(&attributes[..usize::from(len)]);
        check(&message);
    }
});

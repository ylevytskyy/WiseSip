//! How long a text may be (slice 2.2): the pre-key message is the largest thing the engine sends,
//! and it has to fit Asterisk's 1024-byte MessageSend cap once the Core wraps it in `WSENV/1`.

use std::time::Instant;

use wisesip_core::{
    E2E_TEXT_MAX, E2E_WIRE_MAX, E2eEngine, E2eEvent, E2eOutput, MediaType, MessageCipher,
    OLM_CONTENT_TYPE, envelope,
};
use wisesip_e2e_vodozemac::VodozemacCipher;

const A: &str = "<sip:1201@pbx.test>";
const B: &str = "<sip:1202@pbx.test>";
const B_PEER: &str = "1202@pbx.test";

/// The bytes on the wire for an Olm body: what `PhoneHandle::send_message` sends for it.
fn wire_len(olm_body: &[u8]) -> usize {
    let media = MediaType::parse(OLM_CONTENT_TYPE).expect("the Olm type parses");
    envelope::wrap(&media, olm_body).len()
}

/// The text of 4-byte characters (the widest UTF-8) of exactly `bytes` bytes.
fn text_of(bytes: usize) -> String {
    assert_eq!(
        bytes % 4,
        0,
        "{bytes} is not a whole number of 4-byte characters"
    );
    "😀".repeat(bytes / 4)
}

/// The inner frame the engine encrypts for a text: version, kind, 8 bytes of id, the UTF-8.
fn inner_frame(text: &str) -> Vec<u8> {
    let mut plain = vec![1, 1];
    plain.extend_from_slice(&u64::MAX.to_be_bytes());
    plain.extend_from_slice(text.as_bytes());
    plain
}

/// Ciphers that have exchanged a bundle: A can send to B, and B has not answered yet.
fn pair() -> (VodozemacCipher, VodozemacCipher, wisesip_core::IdentityKey) {
    let mut a = VodozemacCipher::new();
    let mut b = VodozemacCipher::new();
    let b_identity = a
        .start_session(B_PEER, &b.new_bundle("1201@pbx.test"))
        .expect("session");
    (a, b, b_identity)
}

#[test]
fn a_text_of_the_maximum_size_sent_as_a_pre_key_message_fits_the_wire_cap_and_a_bit_more_does_not()
{
    const { assert!(E2E_TEXT_MAX >= 400) };

    // Through two engines over the real cipher: the first message of a fresh pair is a pre-key one.
    let now = Instant::now();
    let mut a = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    let mut b = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    let text = text_of(E2E_TEXT_MAX);
    a.send_text(now, "1202", &text)
        .expect("the maximum is taken");
    let mut olm_body = None;
    for _ in 0..8 {
        while let Some(output) = a.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                if content_type == OLM_CONTENT_TYPE {
                    olm_body = Some(body.clone());
                }
                b.on_message(now, A, content_type, &body);
            }
        }
        while let Some(output) = b.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                a.on_message(now, B, content_type, &body);
            }
        }
    }
    let olm_body = olm_body.expect("the text went out");
    assert_eq!(
        olm_body[0], 0,
        "the first message of a pair is a pre-key message"
    );
    let len = wire_len(&olm_body);
    assert!(
        len <= E2E_WIRE_MAX,
        "{E2E_TEXT_MAX} bytes of text is {len} on the wire"
    );
    // Sixteen bytes more (one more AES block) no longer fits, in the same framing.
    let (mut raw_a, _raw_b, identity) = pair();
    let big = text_of(E2E_TEXT_MAX + 16);
    let body = raw_a
        .encrypt(B_PEER, &identity, &inner_frame(&big))
        .unwrap();
    let len = wire_len(&body);
    assert!(
        len > E2E_WIRE_MAX,
        "{} bytes of text is only {len} on the wire",
        big.len()
    );
}

#[test]
fn the_maximum_text_fits_in_every_pre_key_message_a_sender_makes_before_any_answer() {
    // A sends and sends; B never answers, so every message stays a pre-key message and its
    // message index grows (its encoding with it).
    let (mut a, _b, identity) = pair();
    let frame = inner_frame(&text_of(E2E_TEXT_MAX));
    // 17 000 passes the points where the index's encoding grows (128 and 16 384).
    for n in 0..17_000 {
        let body = a.encrypt(B_PEER, &identity, &frame).unwrap();
        assert_eq!(body[0], 0, "message {n} is a pre-key message");
        let len = wire_len(&body);
        assert!(
            len <= E2E_WIRE_MAX,
            "message {n} is {len} bytes on the wire"
        );
    }
}

#[test]
fn what_the_engine_sends_for_the_maximum_text_is_read_by_the_peer() {
    let now = Instant::now();
    let mut a = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    let mut b = E2eEngine::new(Box::new(VodozemacCipher::new()), "pbx.test");
    let text = text_of(E2E_TEXT_MAX);
    a.send_text(now, "1202", &text).unwrap();
    let mut events = Vec::new();
    for _ in 0..8 {
        while let Some(output) = a.poll_output() {
            if let E2eOutput::Send {
                content_type, body, ..
            } = output
            {
                b.on_message(now, A, content_type, &body);
            }
        }
        while let Some(output) = b.poll_output() {
            match output {
                E2eOutput::Send {
                    content_type, body, ..
                } => a.on_message(now, B, content_type, &body),
                E2eOutput::Event(event) => events.push(event),
            }
        }
    }
    assert!(
        events
            .iter()
            .any(|e| matches!(e, E2eEvent::TextReceived { text: got, .. } if *got == text)),
        "{events:?}"
    );
}

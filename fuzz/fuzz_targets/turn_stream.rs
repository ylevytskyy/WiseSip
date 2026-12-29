#![no_main]

use libfuzzer_sys::fuzz_target;
use wisesip_ice::{Framer, Message, NotTurn, framed};

fn all(framer: &mut Framer) -> Vec<Result<Vec<u8>, NotTurn>> {
    std::iter::from_fn(|| framer.next_message()).collect()
}

/// The first byte tells how long the reads are. How a stream is cut into reads makes no difference,
/// each message is one that the parser or a channel can have, and it goes out as it came in.
fn run(data: &[u8]) {
    let Some((read, stream)) = data.split_first() else {
        return;
    };
    let mut whole = Framer::new();
    whole.push(stream);
    let messages = all(&mut whole);

    let mut cut = Framer::new();
    let mut in_pieces = Vec::new();
    for piece in stream.chunks(usize::from(*read) + 1) {
        cut.push(piece);
        in_pieces.extend(all(&mut cut));
    }
    assert_eq!(messages, in_pieces);

    let mut at = 0;
    for (n, message) in messages.iter().enumerate() {
        let Ok(message) = message else {
            assert_eq!(n + 1, messages.len(), "something came after the error");
            break;
        };
        assert_eq!(message[..], stream[at..at + message.len()]);
        if message[0] < 0x40 {
            let _ = Message::parse(message);
        }
        at += framed(message.clone()).len();
        assert!(at <= stream.len());
    }
}

fuzz_target!(|data: &[u8]| run(data));

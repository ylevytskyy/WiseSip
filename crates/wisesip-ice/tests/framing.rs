//! TURN messages on a stream: where each one ends.

use wisesip_ice::{Builder, Class, Framer, NotTurn, TransactionId, framed};

/// A Binding request with an attribute of `length` bytes.
fn stun(length: usize) -> Vec<u8> {
    Builder::new(Class::Request, 1, TransactionId([7; 12]))
        .attribute(0x8022, &vec![b'x'; length])
        .finish(None, false)
        .unwrap()
}

/// What a server sends on a channel: `data` behind its number and length, and zeros up to a multiple of four.
fn channel_data(data: &[u8]) -> Vec<u8> {
    let mut message = vec![0x40, 1, 0, data.len() as u8];
    message.extend(data);
    message.resize(message.len().next_multiple_of(4), 0);
    message
}

/// Everything whole that the framer has.
fn all(framer: &mut Framer) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| framer.next_message())
        .map(|message| message.expect("no TURN"))
        .collect()
}

#[test]
fn channel_data_split_over_three_reads_comes_out_whole_without_its_padding() {
    let mut framer = Framer::new();
    let stream = [channel_data(b"hello"), channel_data(b"next")].concat();
    // In the header, in the data, and between the data and its padding.
    framer.push(&stream[..3]);
    assert_eq!(all(&mut framer), Vec::<Vec<u8>>::new());
    framer.push(&stream[3..7]);
    assert_eq!(all(&mut framer), Vec::<Vec<u8>>::new());
    framer.push(&stream[7..]);
    assert_eq!(
        all(&mut framer),
        [&b"\x40\x01\x00\x05hello"[..], b"\x40\x01\x00\x04next"]
    );
}

#[test]
fn messages_of_both_kinds_come_out_in_order_however_they_are_cut() {
    let whole = [stun(0), stun(5), stun(700)];
    let mut stream = Vec::new();
    let mut wanted = Vec::new();
    for (message, data) in whole.iter().zip(["", "a", "abcd"]) {
        stream.extend(message);
        wanted.push(message.clone());
        stream.extend(channel_data(data.as_bytes()));
        wanted.push([&[0x40, 1, 0, data.len() as u8], data.as_bytes()].concat());
    }
    for size in [1, 2, 3, 4, 7, 19, 20, 21, 500, stream.len()] {
        let mut framer = Framer::new();
        let mut come = Vec::new();
        for piece in stream.chunks(size) {
            framer.push(piece);
            come.extend(all(&mut framer));
        }
        assert_eq!(come, wanted, "in pieces of {size}");
    }
}

/// Such as a web server's answer, or a stream that lost its place: there is no way back.
#[test]
fn what_is_no_turn_is_said_once_and_ends_the_stream() {
    let mut cookie = stun(4);
    cookie[4] ^= 1;
    let mut length = stun(4);
    length[3] = 6;
    let others: [&[u8]; 6] = [
        b"HTTP/1.1 400 Bad Request\r\n\r\n",
        b"\x50\x00\x00\x04abcd",
        b"\x80\x00\x00\x04abcd",
        b"\xff\xff\xff\xff",
        &cookie,
        &length,
    ];
    for other in others {
        let mut framer = Framer::new();
        framer.push(&channel_data(b"good"));
        framer.push(other);
        assert_eq!(
            framer.next_message(),
            Some(Ok(b"\x40\x01\x00\x04good".to_vec()))
        );
        assert_eq!(framer.next_message(), Some(Err(NotTurn)), "{other:?}");
        framer.push(&stun(0));
        assert_eq!(framer.next_message(), None);
    }
}

/// The first bytes are enough to see it: no waiting for a length that means nothing.
#[test]
fn what_is_no_turn_is_seen_at_its_first_bytes() {
    let cookie = b"\x00\x01\x00\x00\x21\x12\xa4\x43";
    for start in [&b"H"[..], b"\x50", b"\x00\x01\x00\x03", cookie] {
        let mut framer = Framer::new();
        framer.push(start);
        assert_eq!(framer.next_message(), Some(Err(NotTurn)), "{start:?}");
    }
}

#[test]
fn what_goes_out_on_a_stream_is_padded_to_four() {
    assert_eq!(
        framed(b"\x40\x01\x00\x05hello".to_vec()),
        channel_data(b"hello")
    );
    assert_eq!(
        framed(b"\x40\x01\x00\x04next".to_vec()),
        channel_data(b"next")
    );
    assert_eq!(framed(stun(5)), stun(5));
}

/// It may hold a key or somebody's voice.
#[test]
fn debug_output_has_no_bytes_of_the_stream() {
    let mut framer = Framer::new();
    framer.push(b"\x40\x01\x00\x40secret");
    let output = format!("{framer:?}");
    assert!(
        !output.contains("115") && !output.contains("secret"),
        "{output}"
    );
}

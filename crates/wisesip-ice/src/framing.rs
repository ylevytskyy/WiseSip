//! TURN on a stream, over TCP or TLS: where each message ends (RFC 8656 section 12.5).
//!
//! Sans-IO: push what was read, take out whole messages.

use crate::stun::{COOKIE, HEADER};
use std::fmt;

/// The number and the length in front of what goes over a channel.
pub(crate) const CHANNEL_HEADER: usize = 4;

/// The stream is not TURN, or has lost its place: the connection has to be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotTurn;

impl fmt::Display for NotTurn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("what the server sends is not TURN")
    }
}

impl std::error::Error for NotTurn {}

/// Holds what has arrived of one message, and of those behind it that came in the same read.
#[derive(Default)]
pub struct Framer {
    buffer: Vec<u8>,
    /// An error was reported: everything else is dropped.
    dead: bool,
}

/// Only sizes: there are voices in it.
impl fmt::Debug for Framer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Framer")
            .field("buffer", &self.buffer.len())
            .field("dead", &self.dead)
            .finish()
    }
}

impl Framer {
    pub fn new() -> Framer {
        Framer::default()
    }

    /// Add bytes read from the stream.
    pub fn push(&mut self, bytes: &[u8]) {
        if !self.dead {
            self.buffer.extend_from_slice(bytes);
        }
    }

    /// The next whole message, if one has arrived, without padding. An error is reported once; after
    /// it nothing more comes.
    pub fn next_message(&mut self) -> Option<Result<Vec<u8>, NotTurn>> {
        if self.dead {
            return None;
        }
        let length = match length(&self.buffer) {
            Ok(length) => length?,
            Err(NotTurn) => {
                self.dead = true;
                self.buffer = Vec::new();
                return Some(Err(NotTurn));
            }
        };
        let padded = length.next_multiple_of(4);
        if self.buffer.len() < padded {
            return None;
        }
        let mut message: Vec<u8> = self.buffer.drain(..padded).collect();
        message.truncate(length);
        Some(Ok(message))
    }
}

/// How long the message is that starts here, without padding; `None` when that has not arrived yet.
fn length(start: &[u8]) -> Result<Option<usize>, NotTurn> {
    let said = start
        .get(2..4)
        .map(|length| usize::from(u16::from_be_bytes([length[0], length[1]])));
    match start.first() {
        None => Ok(None),
        // The client binds the first channels only. An HTTP server's answer would be a higher one.
        Some(0x40) => Ok(said.map(|said| CHANNEL_HEADER + said)),
        // STUN has its own padding inside, and the same four bytes in every header.
        Some(0..=0x3f) => {
            let cookie = start.get(4..8).is_none_or(|cookie| cookie == COOKIE);
            match cookie && said.is_none_or(|said| said % 4 == 0) {
                true => Ok(said.map(|said| HEADER + said)),
                false => Err(NotTurn),
            }
        }
        Some(_) => Err(NotTurn),
    }
}

/// `message` as it goes out on a stream: with padding, which its length does not count.
pub fn framed(mut message: Vec<u8>) -> Vec<u8> {
    message.resize(message.len().next_multiple_of(4), 0);
    message
}

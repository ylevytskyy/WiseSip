//! Cutting a byte stream into SIP messages (RFC 3261 section 18.3). On a stream transport the
//! Content-Length header is the only thing that says where a message ends.
//!
//! Sans-IO: push what was read, take out whole messages.

/// The header section of one message may not be larger than this.
const MAX_HEADER: usize = 64 * 1024;
const HEADER_END: &[u8] = b"\r\n\r\n";

/// The stream cannot be cut into messages any more; the connection has to be closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FrameError {
    #[error("a header section is larger than {MAX_HEADER} bytes")]
    HeaderTooLarge,
    #[error("a body is larger than the limit")]
    BodyTooLarge,
    #[error("a message has no Content-Length")]
    MissingContentLength,
    #[error("a message has a Content-Length that is not one number")]
    BadContentLength,
}

pub struct StreamFramer {
    buffer: Vec<u8>,
    max_body: usize,
    /// The buffer holds no end of headers before this offset, so the search resumes here
    /// instead of reading the same bytes again on every call.
    scanned: usize,
    /// Header and body length of the message at the front, once its headers are complete.
    front: Option<(usize, usize)>,
    /// An error was reported: the boundary is lost and everything else is dropped.
    dead: bool,
}

/// Messages only by their size: a session description may have a media key in it.
impl std::fmt::Debug for StreamFramer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StreamFramer")
            .field("buffer", &self.buffer.len())
            .field("max_body", &self.max_body)
            .field("scanned", &self.scanned)
            .field("front", &self.front)
            .field("dead", &self.dead)
            .finish()
    }
}

impl StreamFramer {
    /// `max_body` is the largest body accepted, in bytes.
    pub fn new(max_body: usize) -> Self {
        StreamFramer {
            buffer: Vec::new(),
            max_body,
            scanned: 0,
            front: None,
            dead: false,
        }
    }

    /// Add bytes read from the stream.
    pub fn push(&mut self, bytes: &[u8]) {
        if !self.dead {
            self.buffer.extend_from_slice(bytes);
        }
    }

    /// The next whole message, if one has arrived. An error is reported once; after it the
    /// framer yields nothing more.
    pub fn next_message(&mut self) -> Option<Result<Vec<u8>, FrameError>> {
        if self.dead {
            return None;
        }
        // Line ends between messages are keep-alives (RFC 5626 section 3.5.1).
        let keep_alives = self
            .buffer
            .chunks(2)
            .take_while(|pair| *pair == b"\r\n")
            .count();
        if keep_alives > 0 {
            self.buffer.drain(..keep_alives * 2);
            self.scanned = 0;
            self.front = None;
        }

        let (header_len, body_len) = match self.front {
            Some(lengths) => lengths,
            None => {
                let from = self.scanned;
                let Some(header_len) =
                    find(&self.buffer[from..], HEADER_END).map(|at| from + at + HEADER_END.len())
                else {
                    // No end of headers yet: wait, unless this can no longer be a sane
                    // message. The last bytes may be the start of the end of headers.
                    self.scanned = self.buffer.len().saturating_sub(HEADER_END.len() - 1);
                    return (self.buffer.len() > MAX_HEADER)
                        .then(|| self.fail(FrameError::HeaderTooLarge));
                };
                if header_len > MAX_HEADER {
                    return Some(self.fail(FrameError::HeaderTooLarge));
                }
                let body_len = match content_length(&self.buffer[..header_len]) {
                    Ok(len) if len > self.max_body => {
                        return Some(self.fail(FrameError::BodyTooLarge));
                    }
                    Ok(len) => len,
                    Err(e) => return Some(self.fail(e)),
                };
                self.front = Some((header_len, body_len));
                (header_len, body_len)
            }
        };
        let Some(total) = header_len.checked_add(body_len) else {
            return Some(self.fail(FrameError::BodyTooLarge));
        };
        if self.buffer.len() < total {
            return None;
        }
        self.scanned = 0;
        self.front = None;
        Some(Ok(self.buffer.drain(..total).collect()))
    }

    fn fail(&mut self, error: FrameError) -> Result<Vec<u8>, FrameError> {
        self.dead = true;
        self.buffer = Vec::new();
        self.scanned = 0;
        self.front = None;
        Err(error)
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The value of Content-Length (or its compact form `l`) in a header section.
fn content_length(header: &[u8]) -> Result<usize, FrameError> {
    let mut found = None;
    // The first line is the request or status line; a line that starts with white space
    // continues the header before it.
    for line in header.split(|b| *b == b'\n').skip(1) {
        if matches!(line.first(), Some(b' ' | b'\t')) {
            continue;
        }
        let Some(colon) = line.iter().position(|b| *b == b':') else {
            continue;
        };
        let name = line[..colon].trim_ascii();
        if !name.eq_ignore_ascii_case(b"content-length") && !name.eq_ignore_ascii_case(b"l") {
            continue;
        }
        // Digits only, as in the message parser: `parse` alone would also take "+5".
        let value = std::str::from_utf8(line[colon + 1..].trim_ascii())
            .ok()
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<usize>().ok())
            .ok_or(FrameError::BadContentLength)?;
        if found.is_some_and(|previous| previous != value) {
            return Err(FrameError::BadContentLength);
        }
        found = Some(value);
    }
    found.ok_or(FrameError::MissingContentLength)
}

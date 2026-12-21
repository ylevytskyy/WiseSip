//! The RFC 4733 telephone-event payload (section 2.3), and the digit-to-event table.
//!
//! Pure functions and plain types: packet timing, repetition and stream state belong to the
//! caller.

/// The size of one event block.
pub const PAYLOAD_LEN: usize = 4;

/// Event codes 0-15 in digit order (RFC 4733 section 3.2): `0-9`, `*`, `#`, `A-D`.
const DIGITS: [char; 16] = [
    '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', '*', '#', 'A', 'B', 'C', 'D',
];

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DtmfError {
    #[error("the event payload is shorter than four bytes")]
    TooShort,
}

/// One event block: event code, end bit, volume (6 bits) and duration in timestamp units.
/// The reserved bit is ignored on parse and written as zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtmfEvent {
    pub event: u8,
    pub end: bool,
    /// Only the low 6 bits are written.
    pub volume: u8,
    pub duration: u16,
}

impl DtmfEvent {
    /// Read the first block of `bytes`; later bytes are ignored. An event code above 15 is
    /// not an error: see [`DtmfEvent::digit`].
    pub fn parse(bytes: &[u8]) -> Result<DtmfEvent, DtmfError> {
        let [event, flags, d0, d1] = *bytes
            .first_chunk::<PAYLOAD_LEN>()
            .ok_or(DtmfError::TooShort)?;
        Ok(DtmfEvent {
            event,
            end: flags & 0x80 != 0,
            volume: flags & 0x3f,
            duration: u16::from_be_bytes([d0, d1]),
        })
    }

    pub fn write(&self) -> [u8; PAYLOAD_LEN] {
        let [d0, d1] = self.duration.to_be_bytes();
        [
            self.event,
            u8::from(self.end) << 7 | (self.volume & 0x3f),
            d0,
            d1,
        ]
    }

    /// The digit this event stands for, or `None` for a code above 15.
    pub fn digit(&self) -> Option<char> {
        code_digit(self.event)
    }
}

/// The event code of `0-9 * # A-D`; `None` for any other character.
pub fn digit_code(digit: char) -> Option<u8> {
    DIGITS.iter().position(|&d| d == digit).map(|i| i as u8)
}

/// The digit of event code 0-15; `None` above 15.
pub fn code_digit(code: u8) -> Option<char> {
    DIGITS.get(usize::from(code)).copied()
}

//! H.264 RTP payload format (RFC 6184), packetization mode 1.
//!
//! NAL units are bare: the header byte first, no start code. We send single NAL unit packets and
//! FU-A; we read those and STAP-A. Ordering and loss detection are not done here: the
//! [`Depacketizer`] works one payload at a time and keeps only the FU-A being reassembled.

// NAL unit types 1 to 23 are carried as they are in a single NAL unit packet; these two are
// packet types of their own.
const STAP_A: u8 = 24;
const FU_A: u8 = 28;

/// Why a NAL unit could not be packetized or a payload could not be read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum H264PayloadError {
    #[error("empty NAL unit or payload")]
    EmptyNal,
    #[error("the payload ends inside its headers or a STAP-A unit")]
    Truncated,
    #[error("NAL unit type {0} is not allowed here")]
    ForbiddenType(u8),
    #[error("the forbidden_zero_bit is set")]
    ForbiddenBit,
    #[error("an FU-A packet continues or ends a fragmented NAL unit that did not start")]
    FuWithoutStart,
    #[error("an FU-A start, a single NAL unit or a STAP-A arrived before the open FU-A ended")]
    FuInterrupted,
    #[error("an FU-A packet has start and end bits together, or no fragment")]
    BadFragment,
    #[error("the payload size limit leaves no room for a fragment")]
    LimitTooSmall,
}

/// Check a bare NAL unit's header: a type this format carries as a single NAL unit.
fn check_nal_header(header: u8) -> Result<(), H264PayloadError> {
    if header & 0x80 != 0 {
        return Err(H264PayloadError::ForbiddenBit);
    }
    match header & 0x1f {
        1..=23 => Ok(()),
        t => Err(H264PayloadError::ForbiddenType(t)),
    }
}

/// Packetize one bare NAL unit into payloads of at most `max_payload` bytes: one single NAL unit
/// packet if it fits, else FU-A packets (so `max_payload` must be at least 3 then).
pub fn packetize_nal(nal: &[u8], max_payload: usize) -> Result<Vec<Vec<u8>>, H264PayloadError> {
    let (&header, body) = nal.split_first().ok_or(H264PayloadError::EmptyNal)?;
    check_nal_header(header)?;
    if nal.len() <= max_payload {
        return Ok(vec![nal.to_vec()]);
    }
    if max_payload < 3 {
        return Err(H264PayloadError::LimitTooSmall);
    }
    let indicator = (header & 0xe0) | FU_A;
    let kind = header & 0x1f;
    let chunks: Vec<&[u8]> = body.chunks(max_payload - 2).collect();
    let last = chunks.len() - 1;
    Ok(chunks
        .into_iter()
        .enumerate()
        .map(|(i, chunk)| {
            let mut fu_header = kind;
            if i == 0 {
                fu_header |= 0x80;
            }
            if i == last {
                fu_header |= 0x40;
            }
            let mut payload = Vec::with_capacity(2 + chunk.len());
            payload.extend_from_slice(&[indicator, fu_header]);
            payload.extend_from_slice(chunk);
            payload
        })
        .collect())
}

/// Packetize the NAL units of one picture, in order, each by [`packetize_nal`].
pub fn packetize<N: AsRef<[u8]>>(
    nals: &[N],
    max_payload: usize,
) -> Result<Vec<Vec<u8>>, H264PayloadError> {
    let mut out = Vec::new();
    for nal in nals {
        out.extend(packetize_nal(nal.as_ref(), max_payload)?);
    }
    Ok(out)
}

/// Reads RTP payloads one at a time and gives back the bare NAL units they complete.
#[derive(Debug, Default)]
pub struct Depacketizer {
    /// The NAL unit being reassembled from FU-A packets: its rebuilt header byte, then the
    /// fragments so far.
    fragment: Option<Vec<u8>>,
}

impl Depacketizer {
    pub fn new() -> Depacketizer {
        Depacketizer::default()
    }

    /// Forget a partly reassembled NAL unit, for example after a packet was lost.
    pub fn reset(&mut self) {
        self.fragment = None;
    }

    /// Read one payload. Single NAL unit and STAP-A packets give their NAL units at once; an FU-A
    /// packet gives the NAL unit when its end bit arrives. An error leaves no partial NAL unit
    /// behind. An FU-A start, a single NAL unit or a STAP-A that arrives while an FU-A is open is
    /// an error ([`H264PayloadError::FuInterrupted`]): the unfinished NAL unit is gone.
    pub fn push(&mut self, payload: &[u8]) -> Result<Vec<Vec<u8>>, H264PayloadError> {
        let (&first, rest) = payload.split_first().ok_or(H264PayloadError::EmptyNal)?;
        if first & 0x80 != 0 {
            self.fragment = None;
            return Err(H264PayloadError::ForbiddenBit);
        }
        match first & 0x1f {
            1..=23 => {
                self.close_open_fragment()?;
                Ok(vec![payload.to_vec()])
            }
            STAP_A => {
                self.close_open_fragment()?;
                read_stap_a(rest)
            }
            FU_A => self.push_fu_a(first, rest),
            t => {
                self.fragment = None;
                Err(H264PayloadError::ForbiddenType(t))
            }
        }
    }

    /// A packet that is not a continuation of an FU-A arrived: an FU-A still open was cut off.
    /// That is an error, and the unfinished NAL unit is dropped.
    fn close_open_fragment(&mut self) -> Result<(), H264PayloadError> {
        match self.fragment.take() {
            Some(_) => Err(H264PayloadError::FuInterrupted),
            None => Ok(()),
        }
    }

    fn push_fu_a(&mut self, indicator: u8, rest: &[u8]) -> Result<Vec<Vec<u8>>, H264PayloadError> {
        let result = self.fu_a(indicator, rest);
        if result.is_err() {
            self.fragment = None;
        }
        result
    }

    fn fu_a(&mut self, indicator: u8, rest: &[u8]) -> Result<Vec<Vec<u8>>, H264PayloadError> {
        let (&fu_header, fragment) = rest.split_first().ok_or(H264PayloadError::Truncated)?;
        let start = fu_header & 0x80 != 0;
        let end = fu_header & 0x40 != 0;
        let kind = fu_header & 0x1f;
        if start && end {
            return Err(H264PayloadError::BadFragment);
        }
        if !(1..STAP_A).contains(&kind) {
            return Err(H264PayloadError::ForbiddenType(kind));
        }
        if start {
            if fragment.is_empty() {
                return Err(H264PayloadError::BadFragment);
            }
            // F and NRI come from the indicator, the type from the fragment header.
            let mut nal = vec![(indicator & 0xe0) | kind];
            nal.extend_from_slice(fragment);
            if self.fragment.is_some() {
                return Err(H264PayloadError::FuInterrupted);
            }
            self.fragment = Some(nal);
            return Ok(Vec::new());
        }
        let nal = self
            .fragment
            .as_mut()
            .ok_or(H264PayloadError::FuWithoutStart)?;
        nal.extend_from_slice(fragment);
        if end {
            Ok(self.fragment.take().into_iter().collect())
        } else {
            Ok(Vec::new())
        }
    }
}

/// The units of a STAP-A packet after its header byte: each a 2-byte size and a NAL unit.
fn read_stap_a(mut rest: &[u8]) -> Result<Vec<Vec<u8>>, H264PayloadError> {
    if rest.is_empty() {
        return Err(H264PayloadError::Truncated);
    }
    let mut nals = Vec::new();
    while !rest.is_empty() {
        let size_bytes = rest.first_chunk::<2>().ok_or(H264PayloadError::Truncated)?;
        let size = usize::from(u16::from_be_bytes(*size_bytes));
        if size == 0 {
            return Err(H264PayloadError::EmptyNal);
        }
        let nal = rest.get(2..2 + size).ok_or(H264PayloadError::Truncated)?;
        check_nal_header(nal[0])?;
        nals.push(nal.to_vec());
        rest = &rest[2 + size..];
    }
    Ok(nals)
}

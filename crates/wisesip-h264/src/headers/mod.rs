//! Parameter sets and slice headers (H.264 clauses 7.3.2.1, 7.3.2.2 and 7.3.3).
//!
//! Parsing covers what Constrained Baseline streams use. Syntax outside that scope (slice groups, CABAC,
//! field pictures, B/SP/SI slices, weighted prediction, high-profile SPS) is rejected with
//! [`HeaderError::Unsupported`] rather than skipped, so a later layer never decodes with a wrong header.

mod pps;
mod slice;
mod sps;

use std::collections::BTreeMap;
use std::fmt;

use crate::bits::BitError;

pub use pps::Pps;
pub use slice::{Deblocking, DecRefPicMarking, Mmco, RefListMod, SliceHeader, SliceKind};
pub use sps::{FrameCrop, PocType, Sps};

/// Why a header failed to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderError {
    /// The RBSP ended inside the header.
    Truncated,
    /// An Exp-Golomb code too long for 32 bits.
    ExpGolombOverflow,
    /// A syntax element outside its allowed range; names the element.
    OutOfRange(&'static str),
    /// Valid syntax that Constrained Baseline does not use; names the feature.
    Unsupported(&'static str),
    /// A slice names a parameter set that was never received.
    MissingParameterSet { kind: &'static str, id: u32 },
    /// A slice header in a NAL unit type that does not carry one this decoder reads.
    WrongNalUnitType(u8),
}

impl From<BitError> for HeaderError {
    fn from(e: BitError) -> Self {
        match e {
            BitError::Truncated => HeaderError::Truncated,
            BitError::ExpGolombOverflow => HeaderError::ExpGolombOverflow,
        }
    }
}

impl fmt::Display for HeaderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HeaderError::Truncated => write!(f, "header ends early"),
            HeaderError::ExpGolombOverflow => write!(f, "Exp-Golomb code longer than 32 bits"),
            HeaderError::OutOfRange(what) => write!(f, "{what} is out of range"),
            HeaderError::Unsupported(what) => write!(f, "unsupported: {what}"),
            HeaderError::MissingParameterSet { kind, id } => {
                write!(f, "no {kind} with id {id} was received")
            }
            HeaderError::WrongNalUnitType(t) => write!(f, "NAL unit type {t} has no slice header"),
        }
    }
}

impl std::error::Error for HeaderError {}

/// Checks `value <= max` and narrows it, naming the syntax element on failure.
fn bounded(value: u32, max: u32, what: &'static str) -> Result<u32, HeaderError> {
    if value <= max {
        Ok(value)
    } else {
        Err(HeaderError::OutOfRange(what))
    }
}

/// Checks `min <= value <= max`.
fn bounded_signed(value: i32, min: i32, max: i32, what: &'static str) -> Result<i32, HeaderError> {
    if (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(HeaderError::OutOfRange(what))
    }
}

/// The parameter sets received so far, by id. A new set with an id already held replaces it, and a slice
/// header is parsed against the sets held when it arrives (activation, clause 7.4.1.2.1).
#[derive(Debug, Clone, Default)]
pub struct ParameterSets {
    sps: BTreeMap<u32, Sps>,
    pps: BTreeMap<u32, Pps>,
}

impl ParameterSets {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert_sps(&mut self, sps: Sps) {
        self.sps.insert(sps.seq_parameter_set_id, sps);
    }

    pub fn insert_pps(&mut self, pps: Pps) {
        self.pps.insert(pps.pic_parameter_set_id, pps);
    }

    pub fn sps(&self, id: u32) -> Option<&Sps> {
        self.sps.get(&id)
    }

    pub fn pps(&self, id: u32) -> Option<&Pps> {
        self.pps.get(&id)
    }

    /// The PPS a slice names and the SPS that PPS names.
    pub fn active_for(&self, pps_id: u32) -> Result<(&Pps, &Sps), HeaderError> {
        let pps = self.pps(pps_id).ok_or(HeaderError::MissingParameterSet {
            kind: "PPS",
            id: pps_id,
        })?;
        let sps = self
            .sps(pps.seq_parameter_set_id)
            .ok_or(HeaderError::MissingParameterSet {
                kind: "SPS",
                id: pps.seq_parameter_set_id,
            })?;
        Ok((pps, sps))
    }
}

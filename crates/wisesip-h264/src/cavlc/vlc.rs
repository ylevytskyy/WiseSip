//! Prefix-code decoding from the standard's (length, code) tables.

use crate::bits::{BitError, BitReader};

/// Set on a node entry that is a leaf; the low 15 bits are then the decoded symbol.
const LEAF: u16 = 0x8000;

/// A binary decoding tree. Node 0 is the root; an entry of 0 means no code continues that way.
pub(super) struct Vlc {
    nodes: Vec<[u16; 2]>,
}

/// Why a code could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VlcError {
    Bits(BitError),
    /// The bits read so far start no code of the table.
    NoSuchCode,
}

impl From<BitError> for VlcError {
    fn from(e: BitError) -> Self {
        VlcError::Bits(e)
    }
}

impl Vlc {
    /// Builds the tree from `(length, code, symbol)` entries. Panics when the entries are not a
    /// prefix-free set: the tables are constants, and a test checks them.
    pub(super) fn new(codes: impl Iterator<Item = (u8, u32, u16)>) -> Vlc {
        let mut nodes: Vec<[u16; 2]> = vec![[0, 0]];
        for (len, code, symbol) in codes {
            assert!(len > 0 && symbol < LEAF, "invalid table entry");
            let mut node = 0usize;
            for depth in (0..len).rev() {
                let bit = ((code >> depth) & 1) as usize;
                if depth == 0 {
                    assert_eq!(nodes[node][bit], 0, "code table is not prefix-free");
                    nodes[node][bit] = LEAF | symbol;
                } else {
                    let child = nodes[node][bit];
                    assert_eq!(child & LEAF, 0, "code table is not prefix-free");
                    node = if child == 0 {
                        nodes.push([0, 0]);
                        let new = nodes.len() - 1;
                        nodes[node][bit] = u16::try_from(new).expect("code tree fits u16");
                        new
                    } else {
                        usize::from(child)
                    };
                }
            }
        }
        Vlc { nodes }
    }

    pub(super) fn read(&self, r: &mut BitReader) -> Result<u16, VlcError> {
        let mut node = 0usize;
        loop {
            let bit = usize::from(r.read_bit()?);
            let next = self.nodes[node][bit];
            if next == 0 {
                return Err(VlcError::NoSuchCode);
            }
            if next & LEAF != 0 {
                return Ok(next & !LEAF);
            }
            node = usize::from(next);
        }
    }
}

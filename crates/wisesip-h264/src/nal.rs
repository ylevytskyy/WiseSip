//! Annex B byte stream splitting and NAL unit access.

/// One NAL unit: the header byte plus its payload, still escaped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Nal<'a> {
    bytes: &'a [u8],
}

impl<'a> Nal<'a> {
    /// `nal_unit_type`, the low five bits of the header byte.
    pub fn nal_unit_type(&self) -> u8 {
        self.bytes[0] & 0x1f
    }

    /// `forbidden_zero_bit`: set only in a corrupt stream.
    pub fn forbidden_zero_bit(&self) -> bool {
        self.bytes[0] & 0x80 != 0
    }

    /// `nal_ref_idc`, bits 5 and 6 of the header byte.
    pub fn nal_ref_idc(&self) -> u8 {
        (self.bytes[0] >> 5) & 3
    }

    /// The payload after the header byte, with emulation-prevention bytes removed.
    pub fn rbsp(&self) -> Vec<u8> {
        remove_emulation_prevention(&self.bytes[1..])
    }

    /// The whole NAL unit, header byte included, still escaped: what [`crate::Decoder::decode_nal`] takes.
    pub fn as_bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// Length of the NAL unit before emulation-prevention removal: the header byte plus the escaped payload.
    /// JM's trace prints this number.
    pub fn escaped_len(&self) -> usize {
        self.bytes.len()
    }
}

/// Splits an Annex B byte stream into NAL units.
pub struct NalIter<'a> {
    rest: &'a [u8],
}

impl<'a> NalIter<'a> {
    pub fn new(stream: &'a [u8]) -> Self {
        NalIter { rest: stream }
    }
}

/// Position of the first `00 00 01` in `bytes`.
fn find_start_code(bytes: &[u8]) -> Option<usize> {
    bytes.windows(3).position(|w| w == [0, 0, 1])
}

impl<'a> Iterator for NalIter<'a> {
    type Item = Nal<'a>;

    /// Bytes before the first start code (leading zeros) and zero bytes after a NAL unit are not part of any
    /// NAL unit. A start code followed directly by another one yields nothing.
    fn next(&mut self) -> Option<Nal<'a>> {
        loop {
            let start = find_start_code(self.rest)? + 3;
            let body = &self.rest[start..];
            let (nal, rest) = match find_start_code(body) {
                Some(end) => body.split_at(end),
                None => (body, &body[body.len()..]),
            };
            self.rest = rest;
            let end = nal.iter().rposition(|&b| b != 0).map_or(0, |last| last + 1);
            if end > 0 {
                return Some(Nal { bytes: &nal[..end] });
            }
        }
    }
}

/// Removes emulation-prevention bytes (`00 00 03` becomes `00 00`) from an escaped NAL payload.
pub fn remove_emulation_prevention(escaped: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(escaped.len());
    let mut zeros = 0;
    for &byte in escaped {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emulation_prevention_byte_before_a_zero_is_removed() {
        assert_eq!(
            remove_emulation_prevention(&[0x00, 0x00, 0x03, 0x00]),
            [0x00, 0x00, 0x00]
        );
    }

    #[test]
    fn emulation_prevention_byte_before_a_three_is_removed_and_the_three_kept() {
        assert_eq!(
            remove_emulation_prevention(&[0x00, 0x00, 0x03, 0x03]),
            [0x00, 0x00, 0x03]
        );
    }

    #[test]
    fn trailing_emulation_prevention_byte_is_removed() {
        assert_eq!(
            remove_emulation_prevention(&[0x65, 0x00, 0x00, 0x03]),
            [0x65, 0x00, 0x00]
        );
    }

    #[test]
    fn a_three_after_one_zero_is_data() {
        assert_eq!(
            remove_emulation_prevention(&[0x00, 0x03, 0x01]),
            [0x00, 0x03, 0x01]
        );
    }

    #[test]
    fn the_zero_count_restarts_after_a_removed_byte() {
        // 00 00 03 00 00 03: both 03 are emulation prevention; 00 00 03 03 00 00 03 03 likewise.
        assert_eq!(
            remove_emulation_prevention(&[0, 0, 3, 0, 0, 3]),
            [0, 0, 0, 0]
        );
        assert_eq!(
            remove_emulation_prevention(&[0, 0, 3, 3, 0, 0, 3, 3]),
            [0, 0, 3, 0, 0, 3]
        );
    }

    #[test]
    fn a_nal_unit_exposes_its_rbsp() {
        let stream = [0, 0, 1, 0x65, 0x00, 0x00, 0x03, 0x01];
        let nal = NalIter::new(&stream).next().unwrap();
        assert_eq!(nal.escaped_len(), 5);
        assert_eq!(nal.rbsp(), [0x00, 0x00, 0x01]);
    }

    fn split(stream: &[u8]) -> Vec<(u8, usize)> {
        NalIter::new(stream)
            .map(|n| (n.nal_unit_type(), n.escaped_len()))
            .collect()
    }

    #[test]
    fn three_and_four_byte_start_codes_both_split() {
        let stream = [
            0, 0, 0, 1, 0x67, 0xAA, 0, 0, 1, 0x68, 0xBB, 0xCC, 0, 0, 0, 1, 0x65, 0x11,
        ];
        assert_eq!(split(&stream), [(7, 2), (8, 3), (5, 2)]);
    }

    #[test]
    fn trailing_zero_bytes_are_not_part_of_the_nal_unit() {
        let stream = [0, 0, 1, 0x67, 0xAA, 0, 0, 0, 0, 0, 1, 0x68, 0xBB, 0, 0];
        assert_eq!(split(&stream), [(7, 2), (8, 2)]);
    }

    #[test]
    fn leading_zero_bytes_before_the_first_start_code_are_skipped() {
        assert_eq!(split(&[0, 0, 0, 0, 0, 1, 0x41, 0x80]), [(1, 2)]);
    }

    #[test]
    fn a_stream_without_a_start_code_has_no_nal_units() {
        assert_eq!(split(&[0x65, 0x88, 0x84]), []);
        assert_eq!(split(&[]), []);
    }

    #[test]
    fn a_start_code_with_nothing_after_it_yields_no_nal_unit() {
        assert_eq!(split(&[0, 0, 1, 0x67, 0xAA, 0, 0, 1]), [(7, 2)]);
    }

    #[test]
    fn header_fields_are_read_from_the_first_byte() {
        let stream = [0, 0, 1, 0xE5, 0x01];
        let nal = NalIter::new(&stream).next().unwrap();
        assert_eq!(
            (
                nal.forbidden_zero_bit(),
                nal.nal_ref_idc(),
                nal.nal_unit_type()
            ),
            (true, 3, 5)
        );
    }
}

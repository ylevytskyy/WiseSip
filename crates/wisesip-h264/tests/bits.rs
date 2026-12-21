//! Exp-Golomb and fixed-length reads (H.264 clause 9.1, Table 9-3).

mod common;

use common::BitWriter;
use wisesip_h264::bits::{BitError, BitReader};

#[test]
fn ue_reads_the_codewords_of_table_9_3() {
    // 1 | 010 | 011 | 00100 | 00101 | 00110 | 00111 | 0001000  =  codeNum 0..=7
    let data = [
        0b1010_0110,
        0b0100_0010,
        0b1001_1000,
        0b1110_0010,
        0b0000_0000,
    ];
    let mut r = BitReader::new(&data);
    let got: Vec<u32> = (0..8).map(|_| r.read_ue().unwrap()).collect();
    assert_eq!(got, [0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn se_maps_code_numbers_to_alternating_signs() {
    // codeNum 0..=4 -> 0, 1, -1, 2, -2 (Table 9-3)
    let data = [0b1010_0110, 0b0100_0010, 0b1000_0000];
    let mut r = BitReader::new(&data);
    let got: Vec<i32> = (0..5).map(|_| r.read_se().unwrap()).collect();
    assert_eq!(got, [0, 1, -1, 2, -2]);
}

#[test]
fn ue_reads_the_largest_value_a_32_bit_field_holds() {
    // codeNum 2^32 - 2: 31 zeros, a one, then 31 ones.
    let mut w = BitWriter::new();
    w.bits(0, 31);
    w.bit(true);
    w.bits(0x7fff_ffff, 31);
    let data = w.finish();
    assert_eq!(BitReader::new(&data).read_ue(), Ok(u32::MAX - 1));
}

#[test]
fn se_reads_the_extremes_of_a_32_bit_field() {
    // codeNum 2^32 - 2 is -(2^31 - 1); codeNum 2^32 - 3 is 2^31 - 1.
    let mut w = BitWriter::new();
    w.bits(0, 31);
    w.bit(true);
    w.bits(0x7fff_ffff, 31);
    w.bits(0, 31);
    w.bit(true);
    w.bits(0x7fff_fffe, 31);
    let data = w.finish();
    let mut r = BitReader::new(&data);
    assert_eq!(r.read_se(), Ok(-(i32::MAX)));
    assert_eq!(r.read_se(), Ok(i32::MAX));
}

#[test]
fn ue_with_32_leading_zeros_is_an_overflow() {
    let mut w = BitWriter::new();
    w.bits(0, 32);
    w.bit(true);
    w.bits(0, 32);
    let data = w.finish();
    assert_eq!(
        BitReader::new(&data).read_ue(),
        Err(BitError::ExpGolombOverflow)
    );
}

#[test]
fn reads_past_the_end_are_truncation_errors_not_panics() {
    let mut r = BitReader::new(&[0b1010_0000]);
    assert_eq!(r.read_bits(3), Ok(0b101));
    assert_eq!(r.read_bits(6), Err(BitError::Truncated));
    assert_eq!(BitReader::new(&[0, 0]).read_ue(), Err(BitError::Truncated));
    assert_eq!(BitReader::new(&[]).read_bit(), Err(BitError::Truncated));
}

#[test]
fn fixed_length_reads_cross_byte_boundaries_up_to_32_bits() {
    let data = [0xde, 0xad, 0xbe, 0xef, 0x01];
    let mut r = BitReader::new(&data);
    assert_eq!(r.read_bits(4), Ok(0xd));
    assert_eq!(r.read_bits(32), Ok(0xeadb_eef0));
    assert_eq!(r.position(), 36);
    assert_eq!(r.read_bits(0), Ok(0));
}

#[test]
fn from_bit_offset_starts_reading_inside_a_byte() {
    // 1010 0110 0100 0010: from bit 3 the bits are 0 0110 0100 ...
    let data = [0b1010_0110, 0b0100_0010];
    let mut r = BitReader::from_bit_offset(&data, 3);
    assert_eq!(r.position(), 3);
    assert_eq!(r.read_bits(4), Ok(0b0011));
    assert_eq!(r.position(), 7);
}

#[test]
fn more_rbsp_data_is_false_once_only_the_trailing_bits_remain() {
    // Payload 11, then rbsp_stop_one_bit and alignment zeros: 1110 0000.
    let data = [0b1110_0000];
    let mut r = BitReader::new(&data);
    assert!(r.more_rbsp_data());
    r.read_bits(1).unwrap();
    assert!(r.more_rbsp_data());
    r.read_bits(1).unwrap();
    assert!(!r.more_rbsp_data(), "only the stop bit is left");
}

#[test]
fn more_rbsp_data_looks_past_whole_zero_bytes_to_the_stop_bit() {
    // The stop bit is the last set bit even when zero bytes (cabac_zero_words style) follow it.
    let data = [0b1000_0000, 0b0100_0000, 0x00, 0x00];
    let mut r = BitReader::new(&data);
    assert!(r.more_rbsp_data());
    r.read_bits(8).unwrap();
    assert!(
        r.more_rbsp_data(),
        "bit 8 is payload, the stop bit is bit 9"
    );
    r.read_bits(1).unwrap();
    assert!(!r.more_rbsp_data());
    assert!(
        !BitReader::new(&[0x00]).more_rbsp_data(),
        "no stop bit at all"
    );
}

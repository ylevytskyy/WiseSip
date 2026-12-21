//! AC-4: the I-macroblock syntax (mb_type, intra modes, coded_block_pattern, mb_qp_delta and every
//! coefficient level) parses to what JM's trace shows, for every I macroblock of the `intra` set.
//!
//! JM's trace prints a residual block's codewords, not its levels, so the expected levels are decoded
//! here from the traced codewords and the traced `suffixLength` (`vlc=`), which JM computed itself.
//! `total_zeros` and `run_before` values are checked through the traced `vlc=` of every `run` line, which
//! is `min(zerosLeft - 1, 6)` at that read, and through the number of bits the macroblock takes.

mod common;

use common::{
    Stream, TraceBlock, TraceBlockKind, TraceMb, TraceSlice, manifest, read_trace_slices,
};
use wisesip_h264::bits::BitReader;
use wisesip_h264::cavlc::{CavlcError, ResidualBlock, read_residual_block};
use wisesip_h264::headers::{ParameterSets, Pps, SliceHeader, SliceKind, Sps};
use wisesip_h264::mb::intra::{
    Intra4x4Mode, IntraMacroblock, IntraPrediction, MbError, TotalCoeffMap, parse_i_macroblock,
};
use wisesip_h264::nal::NalIter;

fn stream(name: &str) -> Stream {
    manifest()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the manifest"))
}

/// A slice of the stream, ready to parse: its header, its RBSP and what JM traced for it.
struct SliceUnderTest {
    header: SliceHeader,
    rbsp: Vec<u8>,
    width_mbs: usize,
    height_mbs: usize,
    trace: TraceSlice,
}

/// Walks the slice NAL units of `stream` in order, with the parameter sets in force for each. Stops when
/// `visit` returns false.
fn for_each_slice(stream: &Stream, mut visit: impl FnMut(SliceUnderTest) -> bool) {
    let bytes = std::fs::read(stream.bitstream_path())
        .unwrap_or_else(|e| panic!("{} bitstream: {e}", stream.name));
    let mut traces = read_trace_slices(&stream.trace_path()).into_iter();
    let mut sets = ParameterSets::new();
    for nal in NalIter::new(&bytes) {
        let rbsp = nal.rbsp();
        match nal.nal_unit_type() {
            7 => sets.insert_sps(Sps::parse(&rbsp).expect("SPS parses")),
            8 => sets.insert_pps(Pps::parse(&rbsp).expect("PPS parses")),
            kind @ (1 | 5) => {
                let header = SliceHeader::parse(kind, nal.nal_ref_idc(), &rbsp, &sets)
                    .expect("slice header parses");
                let (_, sps) = sets
                    .active_for(header.pic_parameter_set_id)
                    .expect("parameter sets");
                let trace = traces.next().expect("a traced slice for every slice NAL");
                let more = visit(SliceUnderTest {
                    width_mbs: sps.pic_width_in_mbs as usize,
                    height_mbs: sps.pic_height_in_mbs as usize,
                    header,
                    rbsp,
                    trace,
                });
                if !more {
                    return;
                }
            }
            _ => {}
        }
    }
    assert!(traces.next().is_none(), "traced slices left over");
}

/// The levels of a traced block in decoding order (highest frequency first), from its codewords
/// (clause 9.2.2.1).
fn expected_levels(block: &TraceBlock) -> Vec<i32> {
    assert_eq!(
        block.trailing_one_negative.len() as u32,
        block.trailing_ones,
        "trailing-one signs"
    );
    let mut levels: Vec<i32> = block
        .trailing_one_negative
        .iter()
        .map(|&negative| if negative { -1 } else { 1 })
        .collect();
    for (i, code) in block.level_codes.iter().enumerate() {
        let prefix = code.len - (32 - code.bits.leading_zeros());
        let suffix_size = code.len - prefix - 1;
        let suffix = code.bits & ((1 << suffix_size) - 1);
        let mut level_code = ((prefix.min(15) << code.suffix_length) + suffix) as i32;
        if prefix >= 15 && code.suffix_length == 0 {
            level_code += 15;
        }
        if i == 0 && block.trailing_ones < 3 {
            level_code += 2;
        }
        levels.push(if level_code % 2 == 0 {
            (level_code + 2) >> 1
        } else {
            (-level_code - 1) >> 1
        });
    }
    levels
}

/// Scan positions of the non-zero coefficients, lowest first.
fn positions(block: &ResidualBlock) -> Vec<usize> {
    (0..16).filter(|&k| block.coeffs[k] != 0).collect()
}

/// The `vlc=` every `run` line of the block should show, from the block's coefficient positions.
fn expected_run_vlcs(block: &ResidualBlock) -> Vec<u32> {
    let p = positions(block);
    let Some(&last) = p.last() else {
        return Vec::new();
    };
    let mut zeros_left = last + 1 - p.len();
    let mut vlcs = Vec::new();
    for i in (1..p.len()).rev() {
        if zeros_left == 0 {
            break;
        }
        vlcs.push((zeros_left - 1).min(6) as u32);
        zeros_left -= p[i] - p[i - 1] - 1;
    }
    vlcs
}

fn nc_table(nc: i32) -> u32 {
    match nc {
        0..=1 => 0,
        2..=3 => 1,
        4..=7 => 2,
        _ => 3,
    }
}

/// The blocks the macroblock's syntax carries, in syntax order, with the kind JM labels them.
fn coded_blocks(mb: &IntraMacroblock) -> Vec<(TraceBlockKind, &ResidualBlock)> {
    let mut blocks = Vec::new();
    let intra16x16 = mb.mb_type != 0;
    if intra16x16 {
        blocks.push((TraceBlockKind::Lum16Dc, &mb.luma_dc));
    }
    for blk in 0..16 {
        if mb.coded_block_pattern & (1 << (blk / 4)) != 0 {
            let kind = if intra16x16 {
                TraceBlockKind::Lum16Ac
            } else {
                TraceBlockKind::Luma
            };
            blocks.push((kind, &mb.luma[blk]));
        }
    }
    let chroma = mb.coded_block_pattern >> 4;
    if chroma != 0 {
        blocks.extend(mb.chroma_dc.iter().map(|b| (TraceBlockKind::ChrDc, b)));
    }
    if chroma == 2 {
        blocks.extend(
            mb.chroma_ac
                .iter()
                .flatten()
                .map(|b| (TraceBlockKind::ChrAc, b)),
        );
    }
    blocks
}

fn max_num_coeff(kind: TraceBlockKind) -> u32 {
    match kind {
        TraceBlockKind::ChrDc => 4,
        TraceBlockKind::Lum16Ac | TraceBlockKind::ChrAc => 15,
        _ => 16,
    }
}

/// Every difference between a parsed macroblock and its trace.
fn differences(trace: &TraceMb, mb: &IntraMacroblock, bits: usize) -> Vec<String> {
    let mut diffs = Vec::new();
    if mb.mb_type != trace.mb_type {
        diffs.push(format!("mb_type {} vs trace {}", mb.mb_type, trace.mb_type));
    }
    let modes: Vec<i32> = match &mb.prediction {
        IntraPrediction::Intra4x4 { modes } => modes
            .iter()
            .map(|m| match m {
                Intra4x4Mode::Predicted => -1,
                Intra4x4Mode::Remainder(r) => i32::from(*r),
            })
            .collect(),
        _ => Vec::new(),
    };
    if modes != trace.pred_modes {
        diffs.push(format!(
            "intra4x4 modes {modes:?} vs trace {:?}",
            trace.pred_modes
        ));
    }
    if Some(u32::from(mb.intra_chroma_pred_mode)) != trace.chroma_pred_mode {
        diffs.push(format!(
            "intra_chroma_pred_mode {} vs trace {:?}",
            mb.intra_chroma_pred_mode, trace.chroma_pred_mode
        ));
    }
    if let Some(cbp) = trace.coded_block_pattern
        && u32::from(mb.coded_block_pattern) != cbp
    {
        diffs.push(format!(
            "coded_block_pattern {} vs trace {cbp}",
            mb.coded_block_pattern
        ));
    }
    if mb.mb_qp_delta != trace.mb_qp_delta.unwrap_or(0) {
        diffs.push(format!(
            "mb_qp_delta {} vs trace {:?}",
            mb.mb_qp_delta, trace.mb_qp_delta
        ));
    }
    if bits != trace.bits {
        diffs.push(format!("{bits} bits vs trace {}", trace.bits));
    }
    let ours = coded_blocks(mb);
    let kinds_ours: Vec<_> = ours.iter().map(|b| b.0).collect();
    let kinds_trace: Vec<_> = trace.blocks.iter().map(|b| b.kind).collect();
    if kinds_ours != kinds_trace {
        diffs.push(format!("blocks {kinds_ours:?} vs trace {kinds_trace:?}"));
        return diffs;
    }
    for (n, ((kind, block), traced)) in ours.iter().zip(&trace.blocks).enumerate() {
        let mut block_diffs = Vec::new();
        if u32::from(block.total_coeff) != traced.total_coeff
            || u32::from(block.trailing_ones) != traced.trailing_ones
        {
            block_diffs.push(format!(
                "coeff_token ({}, {}) vs trace ({}, {})",
                block.total_coeff, block.trailing_ones, traced.total_coeff, traced.trailing_ones
            ));
        }
        match traced.table {
            Some(table) if table != nc_table(block.nc) => block_diffs.push(format!(
                "nC {} picks table {} vs trace {table}",
                block.nc,
                nc_table(block.nc)
            )),
            None if block.nc != -1 => block_diffs.push(format!("nC {} for chroma DC", block.nc)),
            _ => {}
        }
        let levels: Vec<i32> = positions(block)
            .iter()
            .rev()
            .map(|&k| block.coeffs[k])
            .collect();
        if levels != expected_levels(traced) {
            block_diffs.push(format!(
                "levels {levels:?} vs trace {:?}",
                expected_levels(traced)
            ));
        }
        if expected_run_vlcs(block) != traced.run_vlcs {
            block_diffs.push(format!(
                "run_before reads {:?} vs trace {:?}",
                expected_run_vlcs(block),
                traced.run_vlcs
            ));
        }
        let has_total_zeros =
            block.total_coeff > 0 && u32::from(block.total_coeff) < max_num_coeff(*kind);
        if has_total_zeros != traced.has_total_zeros {
            block_diffs.push("total_zeros presence".to_string());
        }
        if !block_diffs.is_empty() {
            diffs.push(format!("block {n} ({kind:?}): {}", block_diffs.join("; ")));
        }
    }
    diffs
}

/// Parses every macroblock of every slice of `stream` and compares it with the trace. Returns how many
/// macroblocks were compared.
fn check_stream(stream: &Stream) -> usize {
    let mut checked = 0;
    let mut slice_no = 0u32;
    for_each_slice(stream, |slice| {
        let ctx = format!("{} slice {slice_no}", stream.name);
        assert_eq!(slice.header.kind(), SliceKind::I, "{ctx}: an I slice");
        assert_eq!(
            slice.header.slice_data_bit_offset, slice.trace.header_bits,
            "{ctx}: slice header length against the traced SH elements"
        );
        let mut r = BitReader::from_bit_offset(&slice.rbsp, slice.header.slice_data_bit_offset);
        let mut map = TotalCoeffMap::new(slice.width_mbs, slice.height_mbs);
        let first = slice.header.first_mb_in_slice as usize;
        assert_eq!(slice.trace.mbs[0].mb_addr, first, "{ctx}: first macroblock");
        for (i, traced) in slice.trace.mbs.iter().enumerate() {
            let start = r.position();
            let mb = parse_i_macroblock(&mut r, &mut map, first + i, 0)
                .unwrap_or_else(|e| panic!("{ctx} mb {}: {e}", first + i));
            let diffs = differences(traced, &mb, r.position() - start);
            assert!(
                diffs.is_empty(),
                "{ctx} mb {}: {}",
                first + i,
                diffs.join("\n  ")
            );
            checked += 1;
        }
        assert!(
            !r.more_rbsp_data(),
            "{ctx}: data left after the last macroblock"
        );
        slice_no += 1;
        true
    });
    checked
}

#[test]
fn the_first_macroblock_of_nl1_sony_d_has_the_mb_type_and_coefficients_of_its_jm_trace() {
    let stream = stream("NL1_Sony_D");
    let mut parsed: Option<(IntraMacroblock, usize)> = None;
    for_each_slice(&stream, |slice| {
        assert_eq!(slice.header.kind(), SliceKind::I);
        let mut r = BitReader::from_bit_offset(&slice.rbsp, slice.header.slice_data_bit_offset);
        let mut map = TotalCoeffMap::new(slice.width_mbs, slice.height_mbs);
        let start = r.position();
        let mb = parse_i_macroblock(&mut r, &mut map, 0, 0).expect("the macroblock parses");
        parsed = Some((mb, r.position() - start));
        false
    });
    let (mb, bits) = parsed.expect("a slice");

    // Read off .cache/h264-conformance/NL1_Sony_D/trace_dec.txt, lines 91-226 (macroblock 0 of picture 0).
    assert_eq!(mb.mb_type, 0, "I_NxN");
    use Intra4x4Mode::{Predicted, Remainder};
    let expected_modes = [
        Predicted,
        Predicted,
        Remainder(0),
        Predicted,
        Predicted,
        Predicted,
        Remainder(0),
        Remainder(7),
        Remainder(0),
        Remainder(2),
        Remainder(0),
        Remainder(0),
        Remainder(7),
        Remainder(0),
        Predicted,
        Remainder(6),
    ];
    assert_eq!(
        mb.prediction,
        IntraPrediction::Intra4x4 {
            modes: expected_modes
        }
    );
    assert_eq!(mb.intra_chroma_pred_mode, 0);
    assert_eq!(mb.coded_block_pattern, 31, "luma 15, chroma 1");
    assert_eq!(mb.mb_qp_delta, 0);

    // Luma block 0: coeff_token #c=4 #t1=1, the trailing one is negative (sign bit 1), the levels'
    // codewords are 0000000001 (suffixLength 0, first level after fewer than 3 trailing ones, so one
    // larger in magnitude than the code alone gives: -6), 000000000101 (suffixLength 2: -19) and 01010
    // (suffixLength 3: +6). The run lines' vlc= 2, 2 show 3 zeros left at the first read: total_zeros 3,
    // run_before 0 then 3. So scan positions 0, 1, 5, 6 hold +6, -19, -6, -1.
    let block = &mb.luma[0];
    assert_eq!((block.total_coeff, block.trailing_ones), (4, 1));
    assert_eq!(block.total_zeros, 3);
    assert_eq!(
        block.coeffs,
        [6, -19, 0, 0, 0, -6, -1, 0, 0, 0, 0, 0, 0, 0, 0, 0]
    );
    // Blocks 1 and 2 are empty (coeff_token 1111), block 3 has #c=8 #t1=1.
    assert_eq!(mb.luma[1].total_coeff, 0);
    assert_eq!(mb.luma[2].total_coeff, 0);
    assert_eq!((mb.luma[3].total_coeff, mb.luma[3].trailing_ones), (8, 1));
    // The next macroblock's mb_type is traced at @626, this one's at @204.
    assert_eq!(bits, 626 - 204);
}

#[test]
fn every_i_macroblock_of_the_intra_set_matches_its_jm_trace() {
    let intra: Vec<Stream> = manifest()
        .into_iter()
        .filter(|s| s.set == "intra")
        .collect();
    assert!(intra.len() >= 6, "the intra set has at least 6 streams");
    let total: usize = intra.iter().map(check_stream).sum();
    // Four streams of 17 pictures and two of 30, 99 macroblocks each (the traces' macroblock counts).
    assert!(
        total >= 4 * 17 * 99 + 2 * 30 * 99,
        "{total} macroblocks compared"
    );
}

fn read(bits: &[u8], nc: i32, max: usize) -> Result<ResidualBlock, CavlcError> {
    let mut r = BitReader::new(bits);
    read_residual_block(&mut r, nc, max)
}

/// The bytes of a bit pattern written with spaces for readability, then padded.
fn bits_of(pattern: &str) -> Vec<u8> {
    let mut w = common::BitWriter::new();
    for c in pattern.chars().filter(|c| !c.is_whitespace()) {
        w.bit(c == '1');
    }
    w.finish()
}

#[test]
fn a_level_prefix_of_15_carries_a_12_bit_suffix() {
    // nC 0, #c=1 #t1=0: coeff_token 000101. level_prefix 15 (15 zeros, a one), suffix 12 bits = 0:
    // levelCode = 15 + 0, +15 (prefix 15 at suffixLength 0), +2 (first level, fewer than 3 trailing
    // ones) = 32, so level +17. total_zeros for #c=1 is "1" (0).
    let block = read(&bits_of("000101 0000000000000001 000000000000 1"), 0, 16).unwrap();
    assert_eq!(block.coeffs[0], 17);
    assert_eq!(block.total_coeff, 1);
}

#[test]
fn a_level_prefix_of_14_at_suffix_length_0_carries_a_4_bit_suffix() {
    // prefix 14, suffix 1111: levelCode = 14 + 15 + 2 = 31, odd, level -(31 + 1) / 2 = -16.
    let block = read(&bits_of("000101 000000000000001 1111 1"), 0, 16).unwrap();
    assert_eq!(block.coeffs[0], -16);
}

#[test]
fn a_level_prefix_above_15_is_refused() {
    let result = read(&bits_of("000101 00000000000000001 0000000000000"), 0, 16);
    assert_eq!(result, Err(CavlcError::LevelPrefixTooLong));
}

#[test]
fn nc_of_8_or_more_reads_a_6_bit_coeff_token() {
    // 000011 is an empty block.
    assert_eq!(read(&bits_of("000011"), 8, 16).unwrap().total_coeff, 0);
    // 000101: #c = 2, #t1 = 1. Sign 1 (-1); the level's prefix 0 at suffixLength 0 gives levelCode 0,
    // +2 for the first level after fewer than 3 trailing ones = 2, so +2; total_zeros for #c=2 is
    // "111" (0), so no run_before.
    let block = read(&bits_of("000101 1 1 111"), 8, 16).unwrap();
    assert_eq!((block.total_coeff, block.trailing_ones), (2, 1));
    assert_eq!(block.coeffs[..2], [2, -1]);
}

#[test]
fn a_chroma_dc_block_has_four_positions() {
    // nC -1: coeff_token 1 is #c=1 #t1=1 (01 would be an empty block); sign 0 (+1); total_zeros for
    // #c=1 in a 2x2 block: "1" is 0.
    let block = read(&bits_of("1 0 1"), -1, 4).unwrap();
    assert_eq!(block.coeffs[..4], [1, 0, 0, 0]);
}

#[test]
fn a_truncated_block_is_an_error_not_a_panic() {
    // The coeff_token is 6 bits and the block needs 36 more, so every shorter prefix of the data must fail.
    let bytes = bits_of("000101 0000000000000001 000000000000 1");
    for len in 0..5 {
        assert_eq!(
            read(&bytes[..len], 0, 16),
            Err(CavlcError::Truncated),
            "{len} bytes"
        );
    }
}

#[test]
fn an_i_pcm_macroblock_carries_its_samples_after_alignment() {
    let mut w = common::BitWriter::new();
    w.ue(25);
    while !w.is_aligned() {
        w.bit(false);
    }
    for i in 0..384u32 {
        w.bits(i % 251, 8);
    }
    let data = w.finish();
    let mut r = BitReader::new(&data);
    let mut map = TotalCoeffMap::new(2, 1);
    let mb = parse_i_macroblock(&mut r, &mut map, 0, 0).unwrap();
    let IntraPrediction::Pcm(pcm) = &mb.prediction else {
        panic!("not I_PCM: {:?}", mb.prediction);
    };
    assert_eq!(mb.mb_type, 25);
    // Sample i is i % 251: luma 255 is 4, Cb starts at 256, Cr's last is sample 383.
    assert_eq!(
        (pcm.luma[0], pcm.luma[255], pcm.cb[0], pcm.cr[63]),
        (0, 4, 5, 132)
    );
    // ue(25) takes 9 bits, then 7 alignment bits.
    assert_eq!(r.position(), 16 + 384 * 8);
}

#[test]
fn a_hostile_macroblock_header_is_an_error_not_a_panic() {
    let parse = |build: &dyn Fn(&mut common::BitWriter)| {
        let mut w = common::BitWriter::new();
        build(&mut w);
        let data = w.finish();
        let mut r = BitReader::new(&data);
        parse_i_macroblock(&mut r, &mut TotalCoeffMap::new(1, 1), 0, 0)
    };
    assert_eq!(parse(&|w| w.ue(26)), Err(MbError::OutOfRange("mb_type")));
    // I_16x16 with an out-of-range qp delta: mb_type 1, chroma mode 0, mb_qp_delta 30.
    assert_eq!(
        parse(&|w| {
            w.ue(1);
            w.ue(0);
            w.se(30);
        }),
        Err(MbError::OutOfRange("mb_qp_delta"))
    );
    assert_eq!(
        parse(&|w| {
            w.ue(0);
            for _ in 0..16 {
                w.bit(true);
            }
            w.ue(4);
        }),
        Err(MbError::OutOfRange("intra_chroma_pred_mode"))
    );
    assert_eq!(
        parse(&|w| {
            w.ue(0);
            for _ in 0..16 {
                w.bit(true);
            }
            w.ue(0);
            w.ue(48);
        }),
        Err(MbError::OutOfRange("coded_block_pattern"))
    );
    assert_eq!(parse(&|_| {}), Err(MbError::Truncated));
}

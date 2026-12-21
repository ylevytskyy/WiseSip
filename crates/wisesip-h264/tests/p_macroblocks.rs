//! AC-7: the P-slice syntax (mb_skip_run, mb_type, sub_mb_type, ref_idx_l0, mvd_l0 and the residual)
//! parses to what JM's trace shows, for every P slice of the `inter` set.
//!
//! The shared trace reader in `common` knows the residual and intra lines but not the P-only ones, so the
//! trace is read twice: the P-only lines (`mb_skip_run`, `sub_mb_type`, `ref_idx_l0`, `mvd*_l0`) are
//! lifted out here, and the rest goes through `common::read_trace_slices` from a filtered copy. As in the
//! I-slice test, JM prints codewords rather than levels, so the levels are derived from the codewords.

mod common;

use std::path::PathBuf;

use common::{
    Stream, TraceBlock, TraceBlockKind, TraceMb, TraceSlice, manifest, read_trace_slices,
};
use wisesip_h264::bits::BitReader;
use wisesip_h264::cavlc::ResidualBlock;
use wisesip_h264::headers::{ParameterSets, Pps, SliceHeader, SliceKind, Sps};
use wisesip_h264::mb::inter::{
    InterMacroblock, MbError, PMacroblock, PSliceMbKind, parse_p_macroblock, parse_p_slice_data,
};
use wisesip_h264::mb::intra::{
    Intra4x4Mode, IntraMacroblock, IntraPrediction, TotalCoeffMap, parse_i_macroblock,
};
use wisesip_h264::nal::NalIter;

fn stream(name: &str) -> Stream {
    manifest()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the manifest"))
}

/// The lines of one macroblock group that the shared reader does not know.
#[derive(Debug, Default, Clone)]
struct PLines {
    skip_run: Option<i64>,
    sub_mb_types: Vec<i64>,
    ref_idx: Vec<i64>,
    /// Every `mvd*_l0` value in syntax order: x then y of each motion vector.
    mvd: Vec<i64>,
    /// Bits of those lines.
    bits: usize,
}

/// A trace read in two parts: the P-only lines per macroblock group, and the shared reader's slices.
struct SplitTrace {
    p_lines: Vec<PLines>,
    slices: Vec<TraceSlice>,
}

/// Splits `@pos   name   pattern (value)` into the name, the pattern's length and the value.
fn element(line: &str) -> Option<(&str, usize, i64)> {
    let body = line.strip_prefix('@')?;
    let body = body
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start();
    let open = body.rfind('(')?;
    let close = body.rfind(')')?;
    let value = body[open + 1..close].trim().parse().ok()?;
    let before = body[..open].trim_end();
    let pattern_start = before.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let name = before[..pattern_start].trim();
    Some((name, before.len() - pattern_start, value))
}

fn read_split_trace(stream: &Stream) -> SplitTrace {
    let text = std::fs::read_to_string(stream.trace_path())
        .unwrap_or_else(|e| panic!("{} trace: {e}", stream.name));
    let mut kept = String::with_capacity(text.len());
    let mut p_lines: Vec<PLines> = Vec::new();
    for line in text.lines() {
        if line.starts_with("*********** POC: ") {
            p_lines.push(PLines::default());
        } else if let Some((name, bits, value)) = element(line) {
            let group = p_lines.last_mut();
            let is_p_line = matches!(
                name,
                "mb_skip_run" | "sub_mb_type" | "ref_idx_l0" | "mvd_l0" | "mvd0_l0" | "mvd1_l0"
            );
            if is_p_line {
                let group = group.expect("a P-only line before any macroblock");
                group.bits += bits;
                match name {
                    "mb_skip_run" => group.skip_run = Some(value),
                    "sub_mb_type" => group.sub_mb_types.push(value),
                    "ref_idx_l0" => group.ref_idx.push(value),
                    _ => group.mvd.push(value),
                }
                continue;
            }
        }
        kept.push_str(line);
        kept.push('\n');
    }
    let path: PathBuf = std::env::temp_dir().join(format!(
        "wisesip-h264-p-trace-{}-{}.txt",
        std::process::id(),
        stream.name
    ));
    std::fs::write(&path, kept).expect("write the filtered trace");
    let slices = read_trace_slices(&path);
    std::fs::remove_file(&path).ok();
    let groups: usize = slices.iter().map(|s| s.mbs.len()).sum();
    assert_eq!(groups, p_lines.len(), "macroblock groups of both readings");
    SplitTrace { p_lines, slices }
}

/// A slice of the stream, ready to parse.
struct SliceUnderTest {
    header: SliceHeader,
    rbsp: Vec<u8>,
    width_mbs: usize,
    height_mbs: usize,
}

/// The slice NAL units of `stream` in order, with the parameter sets in force for each.
fn slices_of(stream: &Stream) -> Vec<SliceUnderTest> {
    let bytes = std::fs::read(stream.bitstream_path())
        .unwrap_or_else(|e| panic!("{} bitstream: {e}", stream.name));
    let mut sets = ParameterSets::new();
    let mut out = Vec::new();
    for nal in NalIter::new(&bytes) {
        let rbsp = nal.rbsp();
        match nal.nal_unit_type() {
            7 => sets.insert_sps(Sps::parse(&rbsp).expect("SPS parses")),
            8 => sets.insert_pps(Pps::parse(&rbsp).expect("PPS parses")),
            kind @ (1 | 5) => {
                let header = SliceHeader::parse(kind, nal.nal_ref_idc(), &rbsp, &sets)
                    .expect("slice header parses");
                let (_, sps) = sets.active_for(header.pic_parameter_set_id).expect("sets");
                out.push(SliceUnderTest {
                    width_mbs: sps.pic_width_in_mbs as usize,
                    height_mbs: sps.pic_height_in_mbs as usize,
                    header,
                    rbsp,
                });
            }
            _ => {}
        }
    }
    out
}

/// The levels of a traced block in decoding order (highest frequency first), from its codewords
/// (clause 9.2.2.1).
fn expected_levels(block: &TraceBlock) -> Vec<i32> {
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

fn max_num_coeff(kind: TraceBlockKind) -> u32 {
    match kind {
        TraceBlockKind::ChrDc => 4,
        TraceBlockKind::Lum16Ac | TraceBlockKind::ChrAc => 15,
        _ => 16,
    }
}

/// The residual of either macroblock kind, as the parsers return it.
struct Residual<'a> {
    intra16x16: bool,
    coded_block_pattern: u8,
    luma_dc: &'a ResidualBlock,
    luma: &'a [ResidualBlock; 16],
    chroma_dc: &'a [ResidualBlock; 2],
    chroma_ac: &'a [[ResidualBlock; 4]; 2],
}

/// The blocks the syntax carries, in syntax order, with the kind JM labels them.
fn coded_blocks<'a>(res: &Residual<'a>) -> Vec<(TraceBlockKind, &'a ResidualBlock)> {
    let mut blocks = Vec::new();
    if res.intra16x16 {
        blocks.push((TraceBlockKind::Lum16Dc, res.luma_dc));
    }
    for blk in 0..16 {
        if res.coded_block_pattern & (1 << (blk / 4)) != 0 {
            let kind = if res.intra16x16 {
                TraceBlockKind::Lum16Ac
            } else {
                TraceBlockKind::Luma
            };
            blocks.push((kind, &res.luma[blk]));
        }
    }
    let chroma = res.coded_block_pattern >> 4;
    if chroma != 0 {
        blocks.extend(res.chroma_dc.iter().map(|b| (TraceBlockKind::ChrDc, b)));
    }
    if chroma == 2 {
        blocks.extend(
            res.chroma_ac
                .iter()
                .flatten()
                .map(|b| (TraceBlockKind::ChrAc, b)),
        );
    }
    blocks
}

/// Differences in the residual blocks, from `coeff_token` down to the run lengths.
fn residual_differences(trace: &TraceMb, res: &Residual<'_>) -> Vec<String> {
    let mut diffs = Vec::new();
    let ours = coded_blocks(res);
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

fn intra_differences(trace: &TraceMb, mb: &IntraMacroblock) -> Vec<String> {
    let mut diffs = Vec::new();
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
    let res = Residual {
        intra16x16: mb.mb_type != 0,
        coded_block_pattern: mb.coded_block_pattern,
        luma_dc: &mb.luma_dc,
        luma: &mb.luma,
        chroma_dc: &mb.chroma_dc,
        chroma_ac: &mb.chroma_ac,
    };
    diffs.extend(residual_differences(trace, &res));
    diffs
}

/// Whether `num_ref_idx_active` makes the syntax carry `ref_idx_l0` for a macroblock of `mb_type`.
fn has_ref_idx(mb_type: u32, num_ref_idx_active: u32) -> bool {
    num_ref_idx_active > 1 && mb_type != 4
}

fn inter_differences(
    trace: &TraceMb,
    p: &PLines,
    mb: &InterMacroblock,
    num_ref_idx_active: u32,
) -> Vec<String> {
    let mut diffs = Vec::new();
    let eight = mb.mb_type >= 3;
    let sub: Vec<i64> = if eight {
        mb.sub_mb_type.iter().map(|&s| i64::from(s)).collect()
    } else {
        Vec::new()
    };
    if sub != p.sub_mb_types {
        diffs.push(format!("sub_mb_type {sub:?} vs trace {:?}", p.sub_mb_types));
    }
    let partitions = match mb.mb_type {
        0 => 1,
        1 | 2 => 2,
        _ => 4,
    };
    let refs: Vec<i64> = if has_ref_idx(mb.mb_type, num_ref_idx_active) {
        // JM prints the bit it read, not the value: with two reference frames te(v) is one inverted bit
        // (clause 9.1), so the traced 1 is `ref_idx_l0` 0. A traced value of 3 or more is a plain ue(v).
        mb.ref_idx[..partitions]
            .iter()
            .map(|&r| {
                if num_ref_idx_active == 2 {
                    1 - i64::from(r)
                } else {
                    i64::from(r)
                }
            })
            .collect()
    } else {
        assert!(
            mb.ref_idx.iter().all(|&r| r == 0),
            "an absent ref_idx_l0 is 0"
        );
        Vec::new()
    };
    if refs != p.ref_idx {
        diffs.push(format!("ref_idx_l0 {refs:?} vs trace {:?}", p.ref_idx));
    }
    let mvd: Vec<i64> = mb
        .mvds()
        .iter()
        .flat_map(|v| v.iter().map(|&c| i64::from(c)))
        .collect();
    if mvd != p.mvd {
        diffs.push(format!("mvd_l0 {mvd:?} vs trace {:?}", p.mvd));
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
    let res = Residual {
        intra16x16: false,
        coded_block_pattern: mb.coded_block_pattern,
        luma_dc: &ResidualBlock::EMPTY,
        luma: &mb.luma,
        chroma_dc: &mb.chroma_dc,
        chroma_ac: &mb.chroma_ac,
    };
    diffs.extend(residual_differences(trace, &res));
    diffs
}

/// What one pass over a stream compared.
#[derive(Default, Debug)]
struct Counts {
    p_slices: usize,
    inter_mbs: usize,
    skipped_mbs: usize,
    intra_mbs_in_p_slices: usize,
    p_8x8ref0: usize,
    ref_idx_present: usize,
    other_mbs: usize,
}

impl Counts {
    fn add(&mut self, o: &Counts) {
        self.p_slices += o.p_slices;
        self.inter_mbs += o.inter_mbs;
        self.skipped_mbs += o.skipped_mbs;
        self.intra_mbs_in_p_slices += o.intra_mbs_in_p_slices;
        self.p_8x8ref0 += o.p_8x8ref0;
        self.ref_idx_present += o.ref_idx_present;
        self.other_mbs += o.other_mbs;
    }
}

/// Parses every slice of `stream` and compares each macroblock with the trace.
fn check_stream(stream: &Stream) -> Counts {
    let trace = read_split_trace(stream);
    let slices = slices_of(stream);
    assert_eq!(
        slices.len(),
        trace.slices.len(),
        "{}: slice count",
        stream.name
    );
    let mut counts = Counts::default();
    let mut group = 0;
    for (n, (slice, traced)) in slices.iter().zip(&trace.slices).enumerate() {
        let ctx = format!("{} slice {n}", stream.name);
        assert_eq!(
            slice.header.slice_data_bit_offset, traced.header_bits,
            "{ctx}: slice header length"
        );
        let first = slice.header.first_mb_in_slice as usize;
        let mut r = BitReader::from_bit_offset(&slice.rbsp, slice.header.slice_data_bit_offset);
        let mut map = TotalCoeffMap::new(slice.width_mbs, slice.height_mbs);
        let groups = &trace.p_lines[group..group + traced.mbs.len()];
        group += traced.mbs.len();
        match slice.header.kind() {
            SliceKind::I => {
                for (i, t) in traced.mbs.iter().enumerate() {
                    let start = r.position();
                    let mb = parse_i_macroblock(&mut r, &mut map, first + i, 0)
                        .unwrap_or_else(|e| panic!("{ctx} mb {}: {e}", first + i));
                    let mut diffs = intra_differences(t, &mb);
                    if mb.mb_type != t.mb_type {
                        diffs.push(format!("mb_type {} vs trace {}", mb.mb_type, t.mb_type));
                    }
                    if r.position() - start != t.bits {
                        diffs.push(format!("{} bits vs trace {}", r.position() - start, t.bits));
                    }
                    assert!(
                        diffs.is_empty(),
                        "{ctx} mb {}: {}",
                        first + i,
                        diffs.join("\n  ")
                    );
                    counts.other_mbs += 1;
                }
            }
            SliceKind::P => {
                counts.p_slices += 1;
                let active = slice.header.num_ref_idx_l0_active;
                let parsed = parse_p_slice_data(&mut r, &mut map, first, 0, active)
                    .unwrap_or_else(|e| panic!("{ctx}: {e}"));
                assert_eq!(parsed.len(), traced.mbs.len(), "{ctx}: macroblock count");
                assert!(
                    !r.more_rbsp_data(),
                    "{ctx}: data left after the last macroblock"
                );
                for ((entry, t), p) in parsed.iter().zip(&traced.mbs).zip(groups) {
                    let at = format!("{ctx} mb {}", entry.mb_addr);
                    assert_eq!(entry.mb_addr, t.mb_addr, "{at}: address");
                    let mut diffs = Vec::new();
                    if entry.skip_run.map(i64::from) != p.skip_run {
                        diffs.push(format!(
                            "mb_skip_run {:?} vs trace {:?}",
                            entry.skip_run, p.skip_run
                        ));
                    }
                    if entry.bits != t.bits + p.bits {
                        diffs.push(format!("{} bits vs trace {}", entry.bits, t.bits + p.bits));
                    }
                    let coded = match &entry.kind {
                        PSliceMbKind::Skipped => None,
                        PSliceMbKind::Coded(mb) => Some(&**mb),
                    };
                    match coded {
                        None => {
                            if t.mb_type != u32::MAX || !t.blocks.is_empty() {
                                diffs.push("skipped, but the trace has syntax".to_string());
                            }
                            counts.skipped_mbs += 1;
                        }
                        Some(PMacroblock::Inter(mb)) => {
                            if mb.mb_type != t.mb_type {
                                diffs
                                    .push(format!("mb_type {} vs trace {}", mb.mb_type, t.mb_type));
                            }
                            diffs.extend(inter_differences(t, p, mb, active));
                            counts.inter_mbs += 1;
                            counts.p_8x8ref0 += usize::from(mb.mb_type == 4);
                            counts.ref_idx_present += usize::from(has_ref_idx(mb.mb_type, active));
                        }
                        Some(PMacroblock::Intra(mb)) => {
                            // An intra macroblock in a P slice is sent as mb_type 5 + its I-slice type.
                            if mb.mb_type + 5 != t.mb_type {
                                diffs.push(format!(
                                    "mb_type {} + 5 vs trace {}",
                                    mb.mb_type, t.mb_type
                                ));
                            }
                            diffs.extend(intra_differences(t, mb));
                            counts.intra_mbs_in_p_slices += 1;
                        }
                    }
                    assert!(diffs.is_empty(), "{at}: {}", diffs.join("\n  "));
                }
            }
        }
    }
    counts
}

#[test]
fn the_first_p_macroblock_of_ba_mw_d_has_the_skip_run_and_mvds_of_its_jm_trace() {
    let stream = stream("BA_MW_D");
    let slice = slices_of(&stream)
        .into_iter()
        .find(|s| s.header.kind() == SliceKind::P)
        .expect("a P slice");
    let mut r = BitReader::from_bit_offset(&slice.rbsp, slice.header.slice_data_bit_offset);
    let mut map = TotalCoeffMap::new(slice.width_mbs, slice.height_mbs);

    // .cache/h264-conformance/BA_MW_D/trace_dec.txt lines 7854-7905 (macroblock 0 of the first P slice;
    // JM prints a slice's macroblocks after the next slice's header, which is at line 7842).
    assert_eq!(r.read_ue().expect("mb_skip_run"), 0);
    let PMacroblock::Inter(mb) =
        parse_p_macroblock(&mut r, &mut map, 0, 0, slice.header.num_ref_idx_l0_active)
            .expect("the macroblock parses")
    else {
        panic!("not an inter macroblock");
    };
    assert_eq!(slice.header.num_ref_idx_l0_active, 1);
    assert_eq!(mb.mb_type, 4, "P_8x8ref0");
    assert_eq!(mb.sub_mb_type, [3, 0, 2, 0]);
    assert_eq!(mb.ref_idx, [0; 4]);
    let flat: Vec<i32> = mb.mvds().iter().flatten().copied().collect();
    assert_eq!(
        flat,
        [0, 0, 12, 10, -1, 13, 13, -1, -7, 5, 0, 0, 0, 12, 0, -2]
    );
    assert_eq!(mb.coded_block_pattern, 5);
    assert_eq!(mb.mb_qp_delta, 0);
    // The next macroblock's mb_skip_run is traced at @19184, this one's mb_type at @19007.
    assert_eq!(
        r.position() - slice.header.slice_data_bit_offset,
        19184 - 19006
    );
}

#[test]
fn every_p_slice_of_the_inter_set_matches_its_jm_trace() {
    let inter: Vec<Stream> = manifest()
        .into_iter()
        .filter(|s| s.set == "inter")
        .collect();
    assert!(inter.len() >= 13, "the inter set has at least 13 streams");
    let mut total = Counts::default();
    for s in &inter {
        total.add(&check_stream(s));
    }
    eprintln!("compared: {total:?}");
    assert!(total.p_slices >= 13 * 10, "{total:?}");
    // Every code path the gate names is exercised by the corpus, so a parser that skips one cannot pass.
    assert!(total.skipped_mbs > 1000, "{total:?}");
    assert!(total.p_8x8ref0 > 0, "{total:?}");
    assert!(total.ref_idx_present > 1000, "{total:?}");
    assert!(total.intra_mbs_in_p_slices > 100, "{total:?}");
}

fn parse_bits(
    num_ref_idx_active: u32,
    build: &dyn Fn(&mut common::BitWriter),
) -> Result<PMacroblock, MbError> {
    let mut w = common::BitWriter::new();
    build(&mut w);
    let data = w.finish();
    let mut r = BitReader::new(&data);
    parse_p_macroblock(
        &mut r,
        &mut TotalCoeffMap::new(1, 1),
        0,
        0,
        num_ref_idx_active,
    )
}

fn inter(mb: Result<PMacroblock, MbError>) -> InterMacroblock {
    match mb {
        Ok(PMacroblock::Inter(mb)) => mb,
        other => panic!("not an inter macroblock: {other:?}"),
    }
}

#[test]
fn ref_idx_is_one_inverted_bit_when_two_reference_frames_are_active() {
    // Clause 7.4.5.1: te(v) with a range of 1 is !read_bit(). P_L0_16x16, ref_idx bit 0 means 1.
    let mb = inter(parse_bits(2, &|w| {
        w.ue(0);
        w.bit(false);
        w.se(3);
        w.se(-2);
        w.ue(0); // coded_block_pattern codeNum 0 is 0 for an inter macroblock
    }));
    assert_eq!(mb.ref_idx[0], 1);
    assert_eq!(mb.mvds(), [[3, -2]]);
    assert_eq!(mb.coded_block_pattern, 0);
    // Bit 1 means 0.
    let mb = inter(parse_bits(2, &|w| {
        w.ue(0);
        w.bit(true);
        w.se(0);
        w.se(0);
        w.ue(0);
    }));
    assert_eq!(mb.ref_idx[0], 0);
}

#[test]
fn ref_idx_is_exp_golomb_when_more_than_two_reference_frames_are_active() {
    let mb = inter(parse_bits(3, &|w| {
        w.ue(0);
        w.ue(2);
        w.se(0);
        w.se(0);
        w.ue(0);
    }));
    assert_eq!(mb.ref_idx[0], 2);
}

#[test]
fn no_ref_idx_is_read_when_one_reference_frame_is_active() {
    let mb = inter(parse_bits(1, &|w| {
        w.ue(0);
        w.se(1);
        w.se(1);
        w.ue(0);
    }));
    assert_eq!((mb.ref_idx[0], mb.mvds()), (0, &[[1, 1]][..]));
}

#[test]
fn an_8x8_macroblock_reads_all_four_ref_idx_before_any_mvd() {
    // P_8x8, sub types 0, 1 (8x4), 2 (4x8), 3 (4x4): 1 + 2 + 2 + 4 motion vectors.
    let mb = inter(parse_bits(2, &|w| {
        w.ue(3);
        for s in 0..4 {
            w.ue(s);
        }
        for bit in [true, false, false, true] {
            w.bit(bit);
        }
        for i in 0..9 {
            w.se(i);
            w.se(-i);
        }
        w.ue(0);
    }));
    assert_eq!(mb.sub_mb_type, [0, 1, 2, 3]);
    assert_eq!(mb.ref_idx, [0, 1, 1, 0]);
    assert_eq!(mb.mvds().len(), 9);
    assert_eq!(mb.mvds()[8], [8, -8]);
}

#[test]
fn an_intra_macroblock_in_a_p_slice_is_mb_type_5_and_above() {
    // mb_type 5 is I_NxN; sixteen "predicted" flags, chroma mode 0, coded_block_pattern codeNum 3 (0).
    let mb = parse_bits(1, &|w| {
        w.ue(5);
        for _ in 0..16 {
            w.bit(true);
        }
        w.ue(0);
        w.ue(3);
    })
    .expect("parses");
    let PMacroblock::Intra(mb) = mb else {
        panic!("not intra");
    };
    assert_eq!((mb.mb_type, mb.coded_block_pattern), (0, 0));
}

#[test]
fn a_hostile_p_macroblock_is_an_error_not_a_panic() {
    assert_eq!(
        parse_bits(1, &|w| w.ue(31)).err(),
        Some(MbError::OutOfRange("mb_type"))
    );
    assert_eq!(
        parse_bits(3, &|w| {
            w.ue(0);
            w.ue(3);
        })
        .err(),
        Some(MbError::OutOfRange("ref_idx_l0"))
    );
    assert_eq!(
        parse_bits(1, &|w| {
            w.ue(3);
            w.ue(4);
        })
        .err(),
        Some(MbError::OutOfRange("sub_mb_type"))
    );
    assert_eq!(
        parse_bits(1, &|w| {
            w.ue(0);
            w.se(0);
            w.se(0);
            w.ue(48);
        })
        .err(),
        Some(MbError::OutOfRange("coded_block_pattern"))
    );
    assert_eq!(parse_bits(1, &|_| {}).err(), Some(MbError::Truncated));
}

#[test]
fn a_skip_run_past_the_end_of_the_picture_is_refused() {
    let mut w = common::BitWriter::new();
    w.ue(5);
    let data = w.finish();
    let mut r = BitReader::new(&data);
    let mut map = TotalCoeffMap::new(2, 1);
    assert_eq!(
        parse_p_slice_data(&mut r, &mut map, 0, 0, 1).err(),
        Some(MbError::AddressOutOfRange)
    );
}

#[test]
fn a_run_of_skipped_macroblocks_ending_the_slice_is_all_skipped() {
    let mut w = common::BitWriter::new();
    w.ue(2);
    let data = w.finish();
    let mut r = BitReader::new(&data);
    let mut map = TotalCoeffMap::new(2, 1);
    let parsed = parse_p_slice_data(&mut r, &mut map, 0, 0, 1).expect("parses");
    let shape: Vec<_> = parsed
        .iter()
        .map(|e| {
            (
                e.mb_addr,
                e.skip_run,
                matches!(e.kind, PSliceMbKind::Skipped),
            )
        })
        .collect();
    assert_eq!(shape, [(0, Some(2), true), (1, None, true)]);
}

//! Shared helpers for the conformance-corpus tests: the manifest, the cache layout and JM trace parsing.
#![allow(dead_code)]

pub mod oracle;
pub mod scene;

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

/// One `[[stream]]` block of `tests/conformance/streams.toml`.
#[derive(Debug, Clone)]
pub struct Stream {
    pub name: String,
    pub set: String,
    pub crc32: String,
    pub bitstream: String,
    pub reference: String,
}

impl Stream {
    pub fn dir(&self) -> PathBuf {
        cache_dir().join(&self.name)
    }
    pub fn bitstream_path(&self) -> PathBuf {
        self.dir().join(&self.bitstream)
    }
    pub fn reference_path(&self) -> PathBuf {
        self.dir().join(&self.reference)
    }
    pub fn trace_path(&self) -> PathBuf {
        self.dir().join("trace_dec.txt")
    }
}

pub fn cache_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.cache/h264-conformance")
}

/// Parses the fixed `key = "value"` line format of the manifest. Panics on anything it does not understand.
pub fn parse_manifest(text: &str) -> Vec<Stream> {
    let mut streams: Vec<Stream> = Vec::new();
    let mut current: Option<[Option<String>; 5]> = None;
    let finish = |current: &mut Option<[Option<String>; 5]>, streams: &mut Vec<Stream>| {
        if let Some(fields) = current.take() {
            let [name, set, crc32, bitstream, reference] =
                fields.map(|f| f.expect("manifest block misses a key"));
            streams.push(Stream {
                name,
                set,
                crc32,
                bitstream,
                reference,
            });
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[[stream]]" {
            finish(&mut current, &mut streams);
            current = Some(Default::default());
            continue;
        }
        let (key, value) = line
            .split_once(" = ")
            .unwrap_or_else(|| panic!("bad manifest line: {line}"));
        let value = value.trim_matches('"').to_string();
        let slot = match key {
            "name" => 0,
            "set" => 1,
            "crc32" => 2,
            "bitstream" => 3,
            "reference" => 4,
            other => panic!("unknown manifest key: {other}"),
        };
        current.as_mut().expect("key outside a [[stream]] block")[slot] = Some(value);
    }
    finish(&mut current, &mut streams);
    streams
}

pub fn manifest() -> Vec<Stream> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance/streams.toml");
    parse_manifest(
        &std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
}

/// The `(nal_unit_type, length)` of every NAL unit JM's trace reports, in order.
/// JM prints the length of the escaped NAL unit: header byte included, trailing zero bytes excluded.
pub fn read_trace_nals(path: &Path) -> Vec<(u8, usize)> {
    let file =
        File::open(path).unwrap_or_else(|e| panic!("missing JM trace {}: {e}", path.display()));
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut nals = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).expect("read trace") == 0 {
            break;
        }
        if let Some(rest) = line.strip_prefix(b"Annex B NALU w/ ") {
            let text = String::from_utf8_lossy(rest);
            // "long startcode, len 9, forbidden_bit 0, nal_reference_idc 3, nal_unit_type 7"
            let len = number_after(&text, "len ");
            let kind = number_after(&text, "nal_unit_type ");
            nals.push((kind as u8, len));
        }
    }
    nals
}

fn number_after(text: &str, key: &str) -> usize {
    let at = text
        .find(key)
        .unwrap_or_else(|| panic!("no `{key}` in trace line: {text}"))
        + key.len();
    let digits: String = text[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits
        .parse()
        .unwrap_or_else(|_| panic!("bad number after `{key}` in: {text}"))
}

/// Writes an RBSP bit by bit, for tests that construct headers.
#[derive(Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    used: u32,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn bit(&mut self, value: bool) {
        if self.used == 0 {
            self.bytes.push(0);
        }
        if value {
            *self.bytes.last_mut().expect("a byte was pushed") |= 0x80 >> self.used;
        }
        self.used = (self.used + 1) % 8;
    }

    pub fn is_aligned(&self) -> bool {
        self.used == 0
    }

    /// `u(n)`, the low `n` bits of `value`, MSB first.
    pub fn bits(&mut self, value: u32, n: u32) {
        for i in (0..n).rev() {
            self.bit((value >> i) & 1 == 1);
        }
    }

    pub fn flag(&mut self, value: bool) {
        self.bit(value);
    }

    pub fn ue(&mut self, value: u32) {
        let code = u64::from(value) + 1;
        let len = 64 - code.leading_zeros();
        for _ in 1..len {
            self.bit(false);
        }
        for i in (0..len).rev() {
            self.bit((code >> i) & 1 == 1);
        }
    }

    pub fn se(&mut self, value: i32) {
        let magnitude = value.unsigned_abs();
        self.ue(if value > 0 {
            2 * magnitude - 1
        } else {
            2 * magnitude
        });
    }

    /// Appends rbsp_trailing_bits and returns the bytes.
    pub fn finish(mut self) -> Vec<u8> {
        self.bit(true);
        while self.used != 0 {
            self.bit(false);
        }
        self.bytes
    }
}

/// One NAL unit of a JM trace with the header fields JM printed for it.
#[derive(Debug)]
pub struct TraceNal {
    pub kind: u8,
    /// `(name, value)` of every `SPS:`, `PPS:` and `SH:` line, in order. A `[i]` index suffix is dropped
    /// from the name.
    pub fields: Vec<(String, i64)>,
}

/// One decoded picture as JM's macroblock lines show it. JM prints a picture's macroblock lines only after
/// it has read the first slice header of the next picture, so they cannot be tied to a NAL unit; they are
/// in decoding order.
#[derive(Debug, PartialEq, Eq)]
pub struct TracePicture {
    /// `POC:` of the macroblock lines (`ThisPOC`).
    pub poc: i32,
    /// Slices that printed at least one macroblock line.
    pub slices: usize,
}

pub struct HeaderTrace {
    pub nals: Vec<TraceNal>,
    pub pictures: Vec<TracePicture>,
}

/// Reads the parameter-set and slice-header fields and the per-slice POC from a JM trace.
pub fn read_trace_headers(path: &Path) -> HeaderTrace {
    let file =
        File::open(path).unwrap_or_else(|e| panic!("missing JM trace {}: {e}", path.display()));
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut nals: Vec<TraceNal> = Vec::new();
    let mut pictures: Vec<TracePicture> = Vec::new();
    let mut last_mb_line: Option<(usize, usize)> = None; // (slice number, macroblock address)
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).expect("read trace") == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(rest) = text.strip_prefix("Annex B NALU w/ ") {
            nals.push(TraceNal {
                kind: number_after(rest, "nal_unit_type ") as u8,
                fields: Vec::new(),
            });
        } else if let Some(rest) = text.strip_prefix("*********** POC: ") {
            // "*********** POC: 0 (I/P) MB: 12 Slice: 0 Type 2 **********"
            let poc: i32 = rest[..rest.find(' ').expect("POC value")]
                .parse()
                .expect("POC value");
            let mb = number_after(rest, "MB: ");
            let slice = number_after(rest, "Slice: ");
            // A new picture starts when the slice number is 0 and the previous line was not in it.
            let new_picture = match last_mb_line {
                None => true,
                Some((prev_slice, prev_mb)) => slice == 0 && (prev_slice != 0 || mb <= prev_mb),
            };
            let new_slice = new_picture
                || last_mb_line
                    .is_some_and(|(prev_slice, prev_mb)| slice != prev_slice || mb <= prev_mb);
            if new_picture {
                pictures.push(TracePicture { poc, slices: 0 });
            }
            if new_slice {
                pictures.last_mut().expect("a picture was pushed").slices += 1;
            }
            last_mb_line = Some((slice, mb));
        } else if text.starts_with('@') {
            // "@90    SH: first_mb_in_slice      1 (  0) "
            let Some((_, after_pos)) = text.split_once(' ') else {
                continue;
            };
            let after_pos = after_pos.trim_start();
            let Some((tag, rest)) = after_pos.split_once(": ") else {
                continue;
            };
            if !matches!(tag, "SPS" | "PPS" | "SH") {
                continue;
            }
            let name_end = rest.find(char::is_whitespace).expect("field has a value");
            let name = rest[..name_end]
                .split('[')
                .next()
                .expect("split yields one part")
                .to_string();
            let open = rest.rfind('(').expect("value in parentheses");
            let close = rest.rfind(')').expect("value in parentheses");
            let value: i64 = rest[open + 1..close]
                .trim()
                .parse()
                .unwrap_or_else(|_| panic!("bad trace value in: {text}"));
            nals.last_mut()
                .expect("field line before any NAL unit")
                .fields
                .push((name, value));
        }
    }
    HeaderTrace { nals, pictures }
}

/// The block types JM's macroblock trace names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TraceBlockKind {
    Luma,
    Lum16Dc,
    Lum16Ac,
    ChrDc,
    ChrAc,
}

/// A level codeword as JM prints it. The trace prints the codeword, not the level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceLevelCode {
    /// `vlc=` of the line: the `suffixLength` in force when the level was read.
    pub suffix_length: u32,
    /// Codeword length in bits.
    pub len: u32,
    /// The codeword as an integer.
    pub bits: u32,
}

/// One residual block of a macroblock as JM's trace shows it.
#[derive(Debug, Clone)]
pub struct TraceBlock {
    pub kind: TraceBlockKind,
    /// `vlc=` of the coeff_token line (the `nC` table class 0 to 3); `None` for chroma DC.
    pub table: Option<u32>,
    pub total_coeff: u32,
    pub trailing_ones: u32,
    /// One entry per trailing one, in decoding order; true when the sign bit is 1 (the value is -1).
    pub trailing_one_negative: Vec<bool>,
    /// The non-trailing-one levels in decoding order.
    pub level_codes: Vec<TraceLevelCode>,
    /// `vlc=` of every `run` line in decoding order: `min(zerosLeft - 1, 6)` at that read.
    pub run_vlcs: Vec<u32>,
    /// Whether a `totalrun` line was printed.
    pub has_total_zeros: bool,
}

/// One macroblock of an I slice as JM's trace shows it.
#[derive(Debug, Clone)]
pub struct TraceMb {
    pub mb_addr: usize,
    pub mb_type: u32,
    /// `intra4x4_pred_mode` values: -1 when `prev_intra4x4_pred_mode_flag` was 1, else the remainder.
    pub pred_modes: Vec<i32>,
    pub chroma_pred_mode: Option<u32>,
    pub coded_block_pattern: Option<u32>,
    pub mb_qp_delta: Option<i32>,
    pub blocks: Vec<TraceBlock>,
    /// Bits the macroblock's syntax elements take, from the traced element lengths.
    pub bits: usize,
}

/// One slice NAL unit and the macroblocks JM printed for it.
#[derive(Debug)]
pub struct TraceSlice {
    pub nal_unit_type: u8,
    /// `slice_type` of the macroblock lines (JM's `Type`: 2 is I, 0 is P).
    pub slice_type: u32,
    /// Bits of the slice header, summed from the traced `SH:` element lengths.
    pub header_bits: usize,
    pub mbs: Vec<TraceMb>,
}

struct ElementLine<'a> {
    name: &'a str,
    /// The codeword or bit pattern printed before the parenthesised value.
    bits: &'a str,
    value: i64,
}

/// Splits `@pos   name        pattern (value)` into its parts.
fn element_line(text: &str) -> ElementLine<'_> {
    let open = text
        .rfind('(')
        .unwrap_or_else(|| panic!("no value in trace line: {text}"));
    let close = text
        .rfind(')')
        .unwrap_or_else(|| panic!("no value in trace line: {text}"));
    let value: i64 = text[open + 1..close]
        .trim()
        .parse()
        .unwrap_or_else(|_| panic!("bad value in trace line: {text}"));
    let before = text[..open].trim_end();
    let bits_start = before.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    let bits = &before[bits_start..];
    assert!(
        bits.bytes().all(|b| b == b'0' || b == b'1'),
        "no bit pattern in trace line: {text}"
    );
    let after_pos = text
        .find(char::is_whitespace)
        .unwrap_or_else(|| panic!("no name in trace line: {text}"));
    ElementLine {
        name: text[after_pos..bits_start].trim(),
        bits,
        value,
    }
}

fn block_kind(prefix: &str) -> TraceBlockKind {
    match prefix {
        "Luma" => TraceBlockKind::Luma,
        "Lum16DC" => TraceBlockKind::Lum16Dc,
        "Lum16AC" => TraceBlockKind::Lum16Ac,
        "ChrDC" => TraceBlockKind::ChrDc,
        "ChrAC" => TraceBlockKind::ChrAc,
        other => panic!("unknown block type `{other}` in the trace"),
    }
}

/// Reads the I-slice macroblock layer from a JM trace: for every slice NAL unit, its header length and
/// its macroblocks' syntax elements. Panics on a macroblock line it does not know, so a trace feature
/// this reader ignores cannot pass unnoticed.
///
/// JM prints a slice's macroblock lines after it has read the next slice header, so the macroblock lines
/// are cut into slices by the `Slice:` number and the macroblock address, and matched to the slice NAL
/// units in order. The `@` counter of the macroblock lines is not a position in the NAL unit, so only the
/// lengths of the printed patterns are used.
pub fn read_trace_slices(path: &Path) -> Vec<TraceSlice> {
    let file =
        File::open(path).unwrap_or_else(|e| panic!("missing JM trace {}: {e}", path.display()));
    let mut reader = BufReader::with_capacity(1 << 20, file);
    // (nal_unit_type, header_bits) of every slice NAL unit.
    let mut slice_nals: Vec<(u8, usize)> = Vec::new();
    let mut in_slice_nal = false;
    // (slice number, slice type, macroblock) of every macroblock group.
    let mut groups: Vec<(usize, u32, TraceMb)> = Vec::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line).expect("read trace") == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end();
        if let Some(rest) = text.strip_prefix("Annex B NALU w/ ") {
            let kind = number_after(rest, "nal_unit_type ") as u8;
            in_slice_nal = kind == 1 || kind == 5;
            if in_slice_nal {
                slice_nals.push((kind, 0));
            }
        } else if let Some(rest) = text.strip_prefix("*********** POC: ") {
            let slice_type = number_after(rest, "Type ") as u32;
            groups.push((
                number_after(rest, "Slice: "),
                slice_type,
                TraceMb {
                    mb_addr: number_after(rest, "MB: "),
                    mb_type: u32::MAX,
                    pred_modes: Vec::new(),
                    chroma_pred_mode: None,
                    coded_block_pattern: None,
                    mb_qp_delta: None,
                    blocks: Vec::new(),
                    bits: 0,
                },
            ));
        } else if let Some(after_at) = text.strip_prefix('@') {
            let body = after_at.trim_start_matches(|c: char| c.is_ascii_digit());
            let body = body.trim_start();
            if body.starts_with("SPS:") || body.starts_with("PPS:") {
                continue;
            }
            if body.starts_with("SH:") {
                if in_slice_nal {
                    let e = element_line(text);
                    slice_nals.last_mut().expect("a slice NAL unit").1 += e.bits.len();
                }
                continue;
            }
            let e = element_line(text);
            let mb = &mut groups
                .last_mut()
                .unwrap_or_else(|| panic!("macroblock line before any macroblock: {text}"))
                .2;
            mb.bits += e.bits.len();
            macroblock_element(mb, &e, text);
        }
    }
    // Cut the macroblock groups into slices.
    let mut slices: Vec<TraceSlice> = Vec::new();
    let mut previous: Option<(usize, usize)> = None; // (slice number, mb address)
    for (slice_no, slice_type, mb) in groups {
        let continues = previous.is_some_and(|(prev_slice, prev_addr)| {
            prev_slice == slice_no && mb.mb_addr == prev_addr + 1
        });
        previous = Some((slice_no, mb.mb_addr));
        if !continues {
            let (nal_unit_type, header_bits) = *slice_nals
                .get(slices.len())
                .expect("more macroblock slices than slice NAL units in the trace");
            slices.push(TraceSlice {
                nal_unit_type,
                slice_type,
                header_bits,
                mbs: Vec::new(),
            });
        }
        slices.last_mut().expect("a slice was pushed").mbs.push(mb);
    }
    assert_eq!(
        slices.len(),
        slice_nals.len(),
        "slice NAL units and macroblock slices differ in the trace"
    );
    slices
}

fn macroblock_element(mb: &mut TraceMb, e: &ElementLine<'_>, text: &str) {
    match e.name {
        "mb_type" => mb.mb_type = e.value as u32,
        "intra4x4_pred_mode" => mb.pred_modes.push(e.value as i32),
        "intra_chroma_pred_mode" => mb.chroma_pred_mode = Some(e.value as u32),
        "coded_block_pattern" => mb.coded_block_pattern = Some(e.value as u32),
        "mb_qp_delta" => mb.mb_qp_delta = Some(e.value as i32),
        name => {
            let (prefix, what) = name
                .split_once(' ')
                .unwrap_or_else(|| panic!("unknown macroblock element in the trace: {text}"));
            let kind = block_kind(prefix);
            if what.starts_with("# c & tr.1s") {
                mb.blocks.push(TraceBlock {
                    kind,
                    table: what
                        .contains("vlc=")
                        .then(|| number_after(what, "vlc=") as u32),
                    total_coeff: number_after(what, "#c=") as u32,
                    trailing_ones: number_after(what, "#t1=") as u32,
                    trailing_one_negative: Vec::new(),
                    level_codes: Vec::new(),
                    run_vlcs: Vec::new(),
                    has_total_zeros: false,
                });
                return;
            }
            let block = mb
                .blocks
                .last_mut()
                .unwrap_or_else(|| panic!("residual line before its coeff_token: {text}"));
            assert_eq!(block.kind, kind, "block type changed mid-block: {text}");
            if what.starts_with("trailing ones sign") {
                block
                    .trailing_one_negative
                    .extend(e.bits.bytes().map(|b| b == b'1'));
            } else if what.starts_with("lev ") {
                block.level_codes.push(TraceLevelCode {
                    suffix_length: number_after(what, "vlc=") as u32,
                    len: e.bits.len() as u32,
                    bits: u32::from_str_radix(e.bits, 2).expect("level codeword fits 32 bits"),
                });
            } else if what.starts_with("totalrun") {
                block.has_total_zeros = true;
            } else if what.starts_with("run ") {
                block.run_vlcs.push(number_after(what, "vlc=") as u32);
            } else {
                panic!("unknown macroblock element in the trace: {text}");
            }
        }
    }
}

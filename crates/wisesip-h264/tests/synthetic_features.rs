//! AC-13: every synthetic stream shows its target feature in the JM decoder trace, and JM and ffmpeg decode it to
//! byte-identical YUV. The streams come from `scripts/h264/make-synthetic.sh` (JM encoder, same JM 19.1 source);
//! this test reads the generated files from `.cache/h264-conformance/<name>/`.
//!
//! The feature check reads only JM's decoder trace, never our own parser, so a JM encoder option that is silently
//! ignored (a stream without its feature) turns the test red instead of passing for nothing.

mod common;

use common::{Stream, manifest};
use std::path::Path;
use std::process::Command;

/// One line of `trace_dec.txt` that matters here.
#[derive(Debug)]
enum Entry {
    /// `Annex B NALU w/ long startcode, len 9, forbidden_bit 0, nal_reference_idc 3, nal_unit_type 7`
    Nal { ref_idc: i64, kind: i64 },
    /// `@83    SH: frame_num      0000 (  0)`: name without its `SH:`/`SPS:`/`PPS:` prefix, and the decoded value.
    Syntax { name: String, value: i64 },
}

fn read_trace(stream: &Stream) -> Vec<Entry> {
    let path = stream.trace_path();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run scripts/h264/make-synthetic.sh first",
            path.display()
        )
    });
    let mut entries = Vec::new();
    for line in text.lines() {
        if line.starts_with("Annex B NALU") {
            entries.push(Entry::Nal {
                ref_idc: number_after(line, "nal_reference_idc "),
                kind: number_after(line, "nal_unit_type "),
            });
        } else if let Some(rest) = line.strip_prefix('@') {
            let Some(open) = rest.rfind('(') else {
                continue;
            };
            let Some(value) = rest[open + 1..]
                .split(')')
                .next()
                .and_then(|v| v.trim().parse::<i64>().ok())
            else {
                continue;
            };
            let mut words = rest.split_whitespace();
            words.next(); // the bit position
            let mut name = words.next().unwrap_or("");
            if name.ends_with(':') {
                name = words.next().unwrap_or("");
            }
            entries.push(Entry::Syntax {
                name: name.to_string(),
                value,
            });
        }
    }
    assert!(!entries.is_empty(), "{} holds no entries", path.display());
    entries
}

fn number_after(line: &str, key: &str) -> i64 {
    let at = line
        .find(key)
        .unwrap_or_else(|| panic!("no `{key}` in: {line}"))
        + key.len();
    line[at..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .expect("a number")
}

/// Every value the trace printed for the syntax element `name`, in stream order.
fn values<'a>(trace: &'a [Entry], name: &'a str) -> impl Iterator<Item = i64> + 'a {
    trace.iter().filter_map(move |e| match e {
        Entry::Syntax { name: n, value } if n == name => Some(*value),
        _ => None,
    })
}

fn has(trace: &[Entry], name: &str, wanted: i64) -> bool {
    values(trace, name).any(|v| v == wanted)
}

/// True when some non-IDR picture's `frame_num` is neither the previous reference picture's value nor that value
/// plus one (modulo MaxFrameNum): the gap of 8.2.5.2. IDR pictures and MMCO 5 restart the reference counter at 0.
fn has_frame_num_gap(trace: &[Entry]) -> bool {
    let max_frame_num = 1i64
        << (values(trace, "log2_max_frame_num_minus4")
            .next()
            .unwrap_or(0)
            + 4);
    let (mut ref_idc, mut kind) = (0, 0);
    let (mut prev_ref, mut reset_after_picture) = (0i64, false);
    let mut gap = false;
    for entry in trace {
        match entry {
            Entry::Nal {
                ref_idc: r,
                kind: k,
            } => (ref_idc, kind) = (*r, *k),
            Entry::Syntax { name, value } if name == "frame_num" && (kind == 1 || kind == 5) => {
                if reset_after_picture {
                    prev_ref = 0;
                    reset_after_picture = false;
                }
                if kind != 5 && *value != prev_ref && *value != (prev_ref + 1) % max_frame_num {
                    gap = true;
                }
                if ref_idc != 0 {
                    prev_ref = *value;
                }
            }
            Entry::Syntax { name, value }
                if name == "memory_management_control_operation" && *value == 5 =>
            {
                reset_after_picture = true;
            }
            Entry::Syntax { .. } => {}
        }
    }
    gap
}

/// True when the trace has a non-reference P picture (a slice NAL with nal_reference_idc 0).
fn has_non_reference_picture(trace: &[Entry]) -> bool {
    trace.iter().any(|e| {
        matches!(
            e,
            Entry::Nal {
                ref_idc: 0,
                kind: 1
            }
        )
    })
}

fn stream(name: &str) -> Stream {
    manifest()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the manifest"))
}

#[test]
fn the_mmco5_stream_contains_memory_management_control_operation_5() {
    let trace = read_trace(&stream("synth_mmco5"));
    assert!(
        has(&trace, "memory_management_control_operation", 5),
        "synth_mmco5 has no MMCO 5: the JM encoder option was ignored"
    );
}

#[test]
fn the_mmco6_stream_contains_mmco_4_and_6() {
    let trace = read_trace(&stream("synth_mmco6_longterm"));
    for op in [4, 6] {
        assert!(
            has(&trace, "memory_management_control_operation", op),
            "synth_mmco6_longterm has no MMCO {op}: the JM encoder option was ignored"
        );
    }
}

#[test]
fn the_long_term_idr_stream_sets_long_term_reference_flag() {
    let trace = read_trace(&stream("synth_longterm_idr"));
    assert!(
        has(&trace, "long_term_reference_flag", 1),
        "synth_longterm_idr has no IDR with long_term_reference_flag 1"
    );
}

#[test]
fn the_gap_stream_allows_gaps_and_skips_a_frame_num() {
    let trace = read_trace(&stream("synth_frame_num_gap"));
    assert!(has(&trace, "gaps_in_frame_num_value_allowed_flag", 1));
    assert!(
        has_frame_num_gap(&trace),
        "synth_frame_num_gap never skips a frame_num value"
    );
}

#[test]
fn a_stream_without_a_frame_num_gap_is_not_reported_as_one() {
    // The gap check must not fire on a stream that has none (it would make the test above vacuous).
    for name in ["synth_mmco5", "synth_poc2_nonref", "synth_640x480"] {
        assert!(!has_frame_num_gap(&read_trace(&stream(name))), "{name}");
    }
}

#[test]
fn the_crop_stream_has_non_zero_crop_offsets() {
    let trace = read_trace(&stream("synth_crop"));
    assert!(has(&trace, "frame_cropping_flag", 1));
    let offsets: i64 = [
        "frame_crop_left_offset",
        "frame_crop_right_offset",
        "frame_crop_top_offset",
        "frame_crop_bottom_offset",
    ]
    .iter()
    .flat_map(|name| values(&trace, name))
    .sum();
    assert!(offsets > 0, "synth_crop has no non-zero crop offset");
}

#[test]
fn the_pcm_stream_contains_i_pcm_macroblocks() {
    let trace = read_trace(&stream("synth_pcm"));
    assert!(
        values(&trace, "pcm_sample_luma").next().is_some(),
        "synth_pcm has no I_PCM macroblock"
    );
}

#[test]
fn the_deblock_stream_uses_idc_2_with_several_slices_per_picture() {
    let trace = read_trace(&stream("synth_deblock_idc2"));
    assert!(has(&trace, "disable_deblocking_filter_idc", 2));
    assert!(
        values(&trace, "first_mb_in_slice").any(|v| v > 0),
        "synth_deblock_idc2 has one slice per picture"
    );
}

#[test]
fn the_poc_streams_have_the_poc_type_and_non_reference_pictures() {
    for (name, poc_type) in [("synth_poc1_nonref", 1), ("synth_poc2_nonref", 2)] {
        let trace = read_trace(&stream(name));
        assert!(has(&trace, "pic_order_cnt_type", poc_type), "{name}");
        assert!(
            has_non_reference_picture(&trace),
            "{name} has no non-reference picture"
        );
    }
}

#[test]
fn the_speed_stream_is_640x480() {
    let trace = read_trace(&stream("synth_640x480"));
    assert!(has(&trace, "pic_width_in_mbs_minus1", 39));
    assert!(has(&trace, "pic_height_in_map_units_minus1", 29));
}

/// Name, cropped width, cropped height, frames output.
const EXPECTED: [(&str, usize, usize, usize); 10] = [
    ("synth_mmco5", 176, 144, 12),
    ("synth_mmco6_longterm", 176, 144, 12),
    ("synth_longterm_idr", 176, 144, 12),
    ("synth_frame_num_gap", 176, 144, 10),
    ("synth_crop", 170, 140, 8),
    ("synth_pcm", 176, 144, 6),
    ("synth_deblock_idc2", 176, 144, 12),
    ("synth_poc1_nonref", 176, 144, 12),
    ("synth_poc2_nonref", 176, 144, 12),
    ("synth_640x480", 640, 480, 30),
];

#[test]
fn the_manifest_holds_exactly_the_synthetic_streams_and_each_bitstream_matches_its_crc32() {
    let synthetic: Vec<Stream> = manifest()
        .into_iter()
        .filter(|s| s.set == "synthetic")
        .collect();
    let mut names: Vec<&str> = synthetic.iter().map(|s| s.name.as_str()).collect();
    names.sort_unstable();
    let mut expected: Vec<&str> = EXPECTED.iter().map(|e| e.0).collect();
    expected.sort_unstable();
    assert_eq!(names, expected);
    for stream in &synthetic {
        let bytes = std::fs::read(stream.bitstream_path())
            .unwrap_or_else(|e| panic!("{}: {e}; run scripts/h264/make-synthetic.sh", stream.name));
        assert_eq!(
            format!("{:08X}", crc32(&bytes)),
            stream.crc32,
            "{}: the generated bitstream is not the one the manifest froze",
            stream.name
        );
    }
}

#[test]
fn jm_and_ffmpeg_decode_every_synthetic_stream_to_the_same_bytes() {
    for (name, width, height, frames) in EXPECTED {
        let stream = stream(name);
        let jm = std::fs::read(stream.reference_path())
            .unwrap_or_else(|e| panic!("{name}: {e}; run scripts/h264/make-synthetic.sh"));
        assert_eq!(
            jm.len(),
            width * height * 3 / 2 * frames,
            "{name}: JM output is not {frames} frames of {width}x{height}"
        );
        let ffmpeg = ffmpeg_decode(&stream.bitstream_path());
        assert!(jm == ffmpeg, "{name}: ffmpeg and JM decode differently");
    }
}

/// CRC-32 (IEEE, reflected), the checksum `zlib.crc32` computes.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// ffmpeg is a dev-only oracle, used through its command line only.
fn ffmpeg_decode(bitstream: &Path) -> Vec<u8> {
    let out = std::env::temp_dir().join(format!(
        "wisesip-h264-ffmpeg-{}-{}.yuv",
        std::process::id(),
        bitstream
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("stream")
    ));
    let status = Command::new(ffmpeg())
        .args(["-v", "error", "-y", "-i"])
        .arg(bitstream)
        .args(["-f", "rawvideo", "-pix_fmt", "yuv420p"])
        .arg(&out)
        .status()
        .unwrap_or_else(|e| panic!("cannot run ffmpeg (needed as the second oracle): {e}"));
    assert!(status.success(), "ffmpeg failed on {}", bitstream.display());
    let bytes = std::fs::read(&out).expect("ffmpeg output");
    let _ = std::fs::remove_file(&out);
    bytes
}

fn ffmpeg() -> &'static str {
    if Path::new("/opt/homebrew/bin/ffmpeg").exists() {
        "/opt/homebrew/bin/ffmpeg"
    } else {
        "ffmpeg"
    }
}

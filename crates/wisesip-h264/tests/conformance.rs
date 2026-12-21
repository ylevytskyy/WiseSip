//! The conformance test: every manifest stream must decode bit-exactly against its reference YUV.
//!
//! `WISESIP_H264_SETS=intra,inter` limits the run to those sets (default: all). It feeds each stream NAL by
//! NAL to `wisesip_h264::Decoder` and compares the whole output with the reference YUV: byte length and
//! frame count included, so a decoder that emits too few frames cannot pass on a common prefix.

mod common;

use common::{Stream, manifest};
use wisesip_h264::Decoder;
use wisesip_h264::nal::NalIter;

/// Frozen manifest size (H1: 30 corpus streams, H11: 10 synthetic). The test asserts it so that a shrinking manifest cannot go green.
const FROZEN_STREAMS: usize = 40;

/// Floors per set from the plan's gates AC-6 to AC-9 (the frozen manifest may hold more).
const SET_FLOORS: [(&str, usize); 5] = [
    ("intra", 6),
    ("inter", 13),
    ("multislice", 7),
    ("refs", 3),
    ("synthetic", 10),
];

const KNOWN_SETS: [&str; 5] = ["intra", "inter", "multislice", "refs", "synthetic"];

/// Decodes a whole Annex B stream to cropped I420 frames in output order.
fn decode(_stream: &Stream, annexb: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = Decoder::new();
    let mut out = Vec::new();
    for nal in NalIter::new(annexb) {
        decoder
            .decode_nal(nal.as_bytes())
            .map_err(|e| format!("NAL type {}: {e}", nal.nal_unit_type()))?;
        drain(&mut decoder, &mut out);
    }
    decoder.flush();
    drain(&mut decoder, &mut out);
    Ok(out)
}

fn drain(decoder: &mut Decoder, out: &mut Vec<u8>) {
    while let Some(frame) = decoder.next_frame() {
        out.extend_from_slice(&frame.y);
        out.extend_from_slice(&frame.u);
        out.extend_from_slice(&frame.v);
    }
}

fn selected_sets() -> Option<Vec<String>> {
    let wanted = std::env::var("WISESIP_H264_SETS").ok()?;
    let sets: Vec<String> = wanted
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    for set in &sets {
        assert!(
            KNOWN_SETS.contains(&set.as_str()),
            "WISESIP_H264_SETS names an unknown set: {set}"
        );
    }
    Some(sets)
}

#[test]
fn every_selected_stream_decodes_bit_exactly() {
    let all = manifest();
    assert_eq!(
        all.len(),
        FROZEN_STREAMS,
        "the manifest no longer holds the frozen stream count"
    );
    for (set, floor) in SET_FLOORS {
        let n = all.iter().filter(|s| s.set == set).count();
        assert!(
            n >= floor,
            "set {set} holds {n} streams, the plan needs at least {floor}"
        );
    }
    let sets = selected_sets();
    let streams: Vec<&Stream> = all
        .iter()
        .filter(|s| sets.as_ref().is_none_or(|sets| sets.contains(&s.set)))
        .collect();
    assert!(!streams.is_empty(), "WISESIP_H264_SETS selects no stream");

    let mut exact = 0;
    let mut failures = Vec::new();
    for stream in &streams {
        let bitstream = std::fs::read(stream.bitstream_path())
            .unwrap_or_else(|e| panic!("{}: {e}", stream.bitstream_path().display()));
        let reference = std::fs::read(stream.reference_path())
            .unwrap_or_else(|e| panic!("{}: {e}", stream.reference_path().display()));
        match decode(stream, &bitstream) {
            Ok(frames) if frames == reference => exact += 1,
            Ok(frames) => failures.push(format!(
                "{}: decoded {} bytes, reference {} bytes, not byte-identical",
                stream.name,
                frames.len(),
                reference.len()
            )),
            Err(why) => failures.push(format!("{}: {why}", stream.name)),
        }
    }
    println!("{exact}/{} bit-exact", streams.len());
    assert_eq!(
        exact,
        streams.len(),
        "{exact}/{} bit-exact\n{}",
        streams.len(),
        failures.join("\n")
    );
}

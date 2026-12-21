//! AC-2: `NalIter` splits every manifest stream exactly as JM does.

mod common;

use common::{Stream, manifest, read_trace_nals};
use wisesip_h264::nal::NalIter;

fn split(stream: &Stream) -> Vec<(u8, usize)> {
    let bytes = std::fs::read(stream.bitstream_path())
        .unwrap_or_else(|e| panic!("{}: {e}", stream.bitstream_path().display()));
    NalIter::new(&bytes)
        .map(|nal| (nal.nal_unit_type(), nal.escaped_len()))
        .collect()
}

fn counts(nals: &[(u8, usize)]) -> std::collections::BTreeMap<u8, usize> {
    let mut counts = std::collections::BTreeMap::new();
    for (kind, _) in nals {
        *counts.entry(*kind).or_insert(0) += 1;
    }
    counts
}

#[test]
fn splitting_nl1_sony_d_yields_the_nal_type_counts_of_its_jm_trace() {
    let stream = manifest()
        .into_iter()
        .find(|s| s.name == "NL1_Sony_D")
        .expect("NL1_Sony_D is in the manifest");
    let expected = counts(&read_trace_nals(&stream.trace_path()));
    assert!(!expected.is_empty(), "the JM trace lists no NAL units");
    assert_eq!(counts(&split(&stream)), expected);
}

#[test]
fn every_manifest_stream_splits_into_the_nal_units_of_its_jm_trace() {
    let streams = manifest();
    assert!(
        streams.len() >= 29,
        "the frozen manifest shrank to {} streams",
        streams.len()
    );
    let mut failures = Vec::new();
    for stream in &streams {
        // A missing trace panics inside read_trace_nals: it fails the test and never skips the stream.
        let expected = read_trace_nals(&stream.trace_path());
        if expected.is_empty() {
            failures.push(format!("{}: the JM trace lists no NAL units", stream.name));
            continue;
        }
        let got = split(stream);
        if got != expected {
            let at = got
                .iter()
                .zip(&expected)
                .position(|(a, b)| a != b)
                .unwrap_or(got.len().min(expected.len()));
            failures.push(format!(
                "{}: {} NAL units, JM traced {}; first difference at index {at}: ours {:?}, JM {:?}",
                stream.name,
                got.len(),
                expected.len(),
                got.get(at),
                expected.get(at)
            ));
        }
    }
    assert!(
        failures.is_empty(),
        "NAL layer disagrees with JM:\n{}",
        failures.join("\n")
    );
}

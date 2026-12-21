//! AC-5: before deblocking, every reconstructed sample of every `intra` picture equals the dump of a JM
//! decoder patched to write each frame before its deblocking filter runs (`scripts/h264/build-jm.sh
//! --predeblock`, `scripts/h264/ldecod-predeblock.patch`).
//!
//! The dump holds the uncropped frames in decoding order, 8-bit I420.

mod common;

use common::{Stream, manifest};
use wisesip_h264::headers::{ParameterSets, Pps, SliceHeader, Sps};
use wisesip_h264::nal::NalIter;
use wisesip_h264::recon::{CodedSlice, Picture, ReconError, reconstruct_picture};

/// The intra set is frozen at 6 streams (plan, in-scope corpus table).
const INTRA_STREAMS: usize = 6;

fn stream(name: &str) -> Stream {
    manifest()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the manifest"))
}

/// A slice with what was needed to parse it.
struct OwnedSlice {
    header: SliceHeader,
    rbsp: Vec<u8>,
}

/// One coded picture with the parameter sets in force when it began.
struct CodedPicture {
    sps: Sps,
    pps: Pps,
    slices: Vec<OwnedSlice>,
}

/// Splits the stream into pictures. A slice with `first_mb_in_slice` 0 starts a new picture, which holds
/// for the `intra` set (no arbitrary slice order, no redundant slices).
fn coded_pictures(stream: &Stream) -> Vec<CodedPicture> {
    let bytes = std::fs::read(stream.bitstream_path())
        .unwrap_or_else(|e| panic!("{} bitstream: {e}", stream.name));
    let mut sets = ParameterSets::new();
    let mut pictures: Vec<CodedPicture> = Vec::new();
    for nal in NalIter::new(&bytes) {
        let rbsp = nal.rbsp();
        match nal.nal_unit_type() {
            7 => sets.insert_sps(Sps::parse(&rbsp).expect("SPS parses")),
            8 => sets.insert_pps(Pps::parse(&rbsp).expect("PPS parses")),
            kind @ (1 | 5) => {
                let header = SliceHeader::parse(kind, nal.nal_ref_idc(), &rbsp, &sets)
                    .expect("slice header parses");
                if header.first_mb_in_slice == 0 {
                    let (pps, sps) = sets
                        .active_for(header.pic_parameter_set_id)
                        .expect("parameter sets");
                    pictures.push(CodedPicture {
                        sps: sps.clone(),
                        pps: pps.clone(),
                        slices: Vec::new(),
                    });
                }
                pictures
                    .last_mut()
                    .expect("a picture starts with first_mb_in_slice 0")
                    .slices
                    .push(OwnedSlice { header, rbsp });
            }
            _ => {}
        }
    }
    pictures
}

fn reconstruct(picture: &CodedPicture) -> Result<Picture, ReconError> {
    let slices: Vec<CodedSlice> = picture
        .slices
        .iter()
        .map(|s| CodedSlice {
            header: &s.header,
            rbsp: &s.rbsp,
        })
        .collect();
    reconstruct_picture(&picture.sps, &picture.pps, &slices)
}

fn dump(stream: &Stream) -> Vec<u8> {
    let path = stream.dir().join("predeblock.yuv");
    std::fs::read(&path).unwrap_or_else(|e| {
        panic!(
            "{}: {e}; run scripts/h264/build-jm.sh --predeblock",
            path.display()
        )
    })
}

fn frame_bytes(p: &Picture) -> Vec<u8> {
    [p.y.as_slice(), &p.cb, &p.cr].concat()
}

/// The first byte that differs, as (plane, x, y, ours, JM's), or `None` when the frames are equal.
fn first_difference(ours: &Picture, theirs: &[u8]) -> Option<String> {
    let mine = frame_bytes(ours);
    assert_eq!(mine.len(), theirs.len(), "frame size");
    let at = mine.iter().zip(theirs).position(|(a, b)| a != b)?;
    let luma = ours.width * ours.height;
    let chroma = luma / 4;
    let (plane, offset, w) = if at < luma {
        ("Y", at, ours.width)
    } else if at < luma + chroma {
        ("Cb", at - luma, ours.width / 2)
    } else {
        ("Cr", at - luma - chroma, ours.width / 2)
    };
    Some(format!(
        "{plane} x {} y {}: ours {} vs JM {}",
        offset % w,
        offset / w,
        mine[at],
        theirs[at]
    ))
}

/// Compares every picture of the stream with the dump; returns how many were compared.
fn check_stream(stream: &Stream) -> usize {
    let pictures = coded_pictures(stream);
    let dump = dump(stream);
    let frame_len = pictures[0].sps.width() as usize * pictures[0].sps.height() as usize * 3 / 2;
    assert_eq!(
        dump.len(),
        pictures.len() * frame_len,
        "{}: pictures in the stream against frames in the dump",
        stream.name
    );
    for (n, picture) in pictures.iter().enumerate() {
        let ours =
            reconstruct(picture).unwrap_or_else(|e| panic!("{} picture {n}: {e}", stream.name));
        let theirs = &dump[n * frame_len..(n + 1) * frame_len];
        if let Some(diff) = first_difference(&ours, theirs) {
            panic!("{} picture {n}: {diff}", stream.name);
        }
    }
    pictures.len()
}

#[test]
fn the_first_idr_of_nl1_sony_d_equals_the_pre_deblocking_dump_of_jm() {
    let s = stream("NL1_Sony_D");
    let pictures = coded_pictures(&s);
    let first = &pictures[0];
    assert!(first.slices[0].header.is_idr(), "first picture is an IDR");
    let frame_len = first.sps.width() as usize * first.sps.height() as usize * 3 / 2;
    let ours = reconstruct(first).expect("reconstructs");
    if let Some(diff) = first_difference(&ours, &dump(&s)[..frame_len]) {
        panic!("{diff}");
    }
}

#[test]
fn every_picture_of_the_intra_set_equals_the_pre_deblocking_dump_of_jm() {
    let streams: Vec<Stream> = manifest()
        .into_iter()
        .filter(|s| s.set == "intra")
        .collect();
    assert_eq!(streams.len(), INTRA_STREAMS, "the intra set shrank");
    let mut pictures = 0;
    for s in &streams {
        pictures += check_stream(s);
    }
    assert!(pictures >= 6 * 10, "only {pictures} pictures were compared");
}

#[test]
fn the_dump_is_taken_before_deblocking() {
    // A dump taken after the filter would equal the reference YUV. Where a stream has deblocking on, the
    // dump must differ from the reference; at least one intra stream must have deblocking on.
    let mut deblocked_streams = 0;
    for s in manifest().into_iter().filter(|s| s.set == "intra") {
        let on = coded_pictures(&s).iter().any(|p| {
            p.slices.iter().any(|sl| {
                sl.header
                    .deblocking
                    .is_none_or(|d| d.disable_deblocking_filter_idc != 1)
            })
        });
        let reference = std::fs::read(s.reference_path()).expect("reference YUV");
        let differs = dump(&s) != reference;
        if on {
            deblocked_streams += 1;
            assert!(
                differs,
                "{}: deblocking is on but the dump equals the reference",
                s.name
            );
        } else {
            assert!(
                !differs,
                "{}: deblocking is off but the dump differs",
                s.name
            );
        }
    }
    assert!(deblocked_streams > 0, "no intra stream has deblocking on");
}

#[test]
fn a_p_slice_is_refused_instead_of_reconstructed() {
    let s = stream("BA_MW_D");
    let pictures = coded_pictures(&s);
    let p_picture = pictures
        .iter()
        .find(|p| p.slices[0].header.kind() == wisesip_h264::headers::SliceKind::P)
        .expect("BA_MW_D has a P picture");
    assert!(matches!(
        reconstruct(p_picture),
        Err(ReconError::Unsupported(_))
    ));
}

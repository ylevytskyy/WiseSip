//! The public `Decoder` contract that the conformance test does not reach: what happens with NAL units it
//! cannot decode. Streams come from the conformance cache.

mod common;

use common::{Stream, manifest};
use wisesip_h264::nal::NalIter;
use wisesip_h264::{DecodeError, Decoder, Frame};

fn stream(name: &str) -> Stream {
    manifest()
        .into_iter()
        .find(|s| s.name == name)
        .unwrap_or_else(|| panic!("{name} is not in the manifest"))
}

fn bitstream(s: &Stream) -> Vec<u8> {
    std::fs::read(s.bitstream_path()).unwrap_or_else(|e| panic!("{}: {e}", s.name))
}

fn take_frames(decoder: &mut Decoder) -> Vec<Frame> {
    std::iter::from_fn(|| decoder.next_frame()).collect()
}

#[test]
fn the_first_p_picture_of_ba_mw_d_is_bit_exact() {
    let s = stream("BA_MW_D");
    let bytes = bitstream(&s);
    let mut decoder = Decoder::new();
    let mut slices = 0;
    for nal in NalIter::new(&bytes) {
        decoder
            .decode_nal(nal.as_bytes())
            .expect("NAL unit decodes");
        if matches!(nal.nal_unit_type(), 1 | 5) {
            slices += 1;
            if slices == 2 {
                break;
            }
        }
    }
    decoder.flush();
    let frames = take_frames(&mut decoder);
    assert_eq!(frames.len(), 2, "the IDR and the first P picture");
    assert_eq!(frames[1].poc, 2);
    let frame_bytes = [frames[1].y.as_slice(), &frames[1].u, &frames[1].v].concat();
    let reference = std::fs::read(s.reference_path()).expect("reference YUV");
    let len = frame_bytes.len();
    assert_eq!(&frame_bytes[..], &reference[len..2 * len]);
}

#[test]
fn a_corrupt_slice_between_idrs_resynchronises_at_the_next_idr() {
    // BA_MW_D: IDR pictures, each followed by P pictures. Corrupting every non-IDR slice header so it fails to
    // parse makes the decoder drop slices until the next IDR picture; every IDR picture must still come out.
    let s = stream("BA_MW_D");
    let bytes = bitstream(&s);
    let mut decoder = Decoder::new();
    let mut refused = 0;
    let mut frames = Vec::new();
    for nal in NalIter::new(&bytes) {
        let mut raw = nal.as_bytes().to_vec();
        if nal.nal_unit_type() == 1 {
            raw.truncate(1);
        }
        match decoder.decode_nal(&raw) {
            Ok(()) => {}
            Err(_) => {
                refused += 1;
            }
        }
        frames.extend(take_frames(&mut decoder));
    }
    decoder.flush();
    frames.extend(take_frames(&mut decoder));

    assert!(refused > 0, "the corrupted slices were not refused");
    let idr_pictures = NalIter::new(&bytes)
        .filter(|n| n.nal_unit_type() == 5)
        .count();
    assert_eq!(frames.len(), idr_pictures, "one frame per IDR picture");
    let reference = std::fs::read(s.reference_path()).expect("reference YUV");
    for frame in &frames {
        let bytes = [frame.y.as_slice(), &frame.u, &frame.v].concat();
        assert!(
            reference.chunks(bytes.len()).any(|c| c == bytes),
            "a frame matches no reference frame"
        );
    }
}

#[test]
fn a_slice_before_any_parameter_set_is_an_error_not_a_panic() {
    let s = stream("NL1_Sony_D");
    let bytes = bitstream(&s);
    let slice = NalIter::new(&bytes)
        .find(|n| n.nal_unit_type() == 5)
        .expect("an IDR slice");
    let mut decoder = Decoder::new();
    assert!(decoder.decode_nal(slice.as_bytes()).is_err());
    decoder.flush();
    assert!(decoder.next_frame().is_none());
}

#[test]
fn an_empty_nal_unit_is_an_error() {
    let mut decoder = Decoder::new();
    assert_eq!(
        decoder.decode_nal(&[]),
        Err(DecodeError::InvalidNal("empty"))
    );
}

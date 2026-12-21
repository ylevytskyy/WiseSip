//! M5, decoder ready for live pictures: a picture comes out before the next is fed when the stream cannot
//! reorder, and an SPS above the caller's size limit is refused. Streams come from the encoder; the
//! expected pictures are the encoder's own reconstruction.

mod common;

use wisesip_h264::headers::{PocType, Sps};
use wisesip_h264::nal::{NalIter, remove_emulation_prevention};
use wisesip_h264::{DecodeError, Decoder, EncodedFrame, Encoder, EncoderConfig, Frame};

fn config(width: u32, height: u32, keyframe_interval: u32) -> EncoderConfig {
    EncoderConfig {
        width,
        height,
        fps: 15,
        bitrate_bps: 0,
        fixed_qp: Some(28),
        keyframe_interval,
        max_keyframe_bytes: 0,
    }
}

/// The encoded pictures of `source` with the encoder's reconstruction of each.
fn encode(config: EncoderConfig, source: &[Frame]) -> Vec<(EncodedFrame, Frame)> {
    let mut encoder = Encoder::new(config).expect("the config is valid");
    source
        .iter()
        .map(|frame| {
            let encoded = encoder.encode(frame).expect("the picture encodes");
            let reconstruction = encoder.reconstruction().expect("a reconstruction").clone();
            (encoded, reconstruction)
        })
        .collect()
}

fn same_picture(a: &Frame, b: &Frame) -> bool {
    (a.width, a.height, &a.y, &a.u, &a.v) == (b.width, b.height, &b.y, &b.u, &b.v)
}

#[test]
fn a_picture_fed_with_an_end_of_picture_call_comes_out_at_once() {
    let source = common::scene::moving(64, 48, 1);
    let pictures = encode(config(64, 48, 0), &source);
    let (encoded, reconstruction) = &pictures[0];
    let mut decoder = Decoder::new();
    for nal in &encoded.nals {
        decoder.decode_nal(nal).expect("NAL unit decodes");
    }
    decoder.end_picture().expect("the picture decodes");
    let frame = decoder.next_frame().expect("the picture is out");
    assert!(same_picture(&frame, reconstruction));
    assert!(decoder.next_frame().is_none());
}

#[test]
fn each_of_60_pictures_is_out_before_the_next_is_fed_and_equals_the_reconstruction() {
    let source = common::scene::moving(64, 48, 60);
    // A keyframe every 25 pictures: the stream holds three IDR pictures and P pictures between them.
    let pictures = encode(config(64, 48, 25), &source);
    let mut decoder = Decoder::new();
    for (i, (encoded, reconstruction)) in pictures.iter().enumerate() {
        for nal in &encoded.nals {
            decoder.decode_nal(nal).expect("NAL unit decodes");
        }
        decoder.end_picture().expect("the picture decodes");
        let frame = decoder
            .next_frame()
            .unwrap_or_else(|| panic!("picture {i} is not out before picture {} is fed", i + 1));
        assert!(same_picture(&frame, reconstruction), "picture {i}");
        assert!(decoder.next_frame().is_none(), "picture {i} came out twice");
    }
}

#[test]
fn an_sps_above_the_size_limit_is_refused_and_no_picture_of_it_is_decoded() {
    let source = common::scene::moving(64, 48, 2);
    let pictures = encode(config(64, 48, 0), &source);
    let mut decoder = Decoder::with_max_picture_size(48, 48);
    let nals = &pictures[0].0.nals;
    assert_eq!(
        decoder.decode_nal(&nals[0]),
        Err(DecodeError::PictureTooLarge {
            width: 64,
            height: 48
        })
    );
    // The PPS names an SPS the decoder does not hold, so the IDR slice has nothing to allocate a picture by.
    let _ = decoder.decode_nal(&nals[1]);
    assert!(decoder.decode_nal(&nals[2]).is_err());
    assert!(decoder.end_picture().is_ok());
    decoder.flush();
    assert!(decoder.next_frame().is_none());
}

#[test]
fn a_picture_of_picture_order_count_type_0_is_held_for_reordering() {
    // Streams of type 0 may output pictures out of decoding order, so an end-of-picture call decodes the
    // picture but the buffer keeps it until it is safe to output (or until flush), Baseline or not.
    let (stream, bytes) = common::manifest()
        .into_iter()
        .find_map(|s| {
            let bytes = std::fs::read(s.bitstream_path()).ok()?;
            let sps = NalIter::new(&bytes)
                .find(|nal| nal.nal_unit_type() == 7)
                .and_then(|nal| {
                    Sps::parse(&remove_emulation_prevention(&nal.as_bytes()[1..])).ok()
                })?;
            matches!(sps.poc_type, PocType::Lsb { .. }).then_some((s, bytes))
        })
        .expect("the corpus holds a picture order count type 0 stream");
    let mut decoder = Decoder::new();
    for nal in NalIter::new(&bytes) {
        decoder
            .decode_nal(nal.as_bytes())
            .unwrap_or_else(|e| panic!("{}: {e}", stream.name));
        if nal.nal_unit_type() == 5 {
            break;
        }
    }
    decoder.end_picture().expect("the picture decodes");
    assert!(
        decoder.next_frame().is_none(),
        "{} was released",
        stream.name
    );
    decoder.flush();
    assert!(decoder.next_frame().is_some(), "{} was lost", stream.name);
}

#[test]
fn an_sps_exactly_at_the_size_limit_is_accepted() {
    let source = common::scene::moving(64, 48, 3);
    let pictures = encode(config(64, 48, 0), &source);
    let mut decoder = Decoder::with_max_picture_size(64, 48);
    for (encoded, reconstruction) in &pictures {
        for nal in &encoded.nals {
            decoder.decode_nal(nal).expect("NAL unit decodes");
        }
        decoder.end_picture().expect("the picture decodes");
        let frame = decoder.next_frame().expect("the picture is out");
        assert!(same_picture(&frame, reconstruction));
    }
}

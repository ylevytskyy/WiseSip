//! M7, their video decoded by us: a stream captured from `sip_cli` (baresip with the Apple VideoToolbox
//! H.264 encoder), received by `wisesip` in a call through the PBX and written as Annex B by the capture
//! hook (`WISESIP_VIDEO_DUMP`). The fixture is that encoder's output, not ours. The expected pictures are
//! the MD5 of each picture as ffmpeg decodes it (`ffmpeg -f framemd5`), kept beside the stream.

mod common;

use wisesip_crypto::md5;
use wisesip_h264::bits::BitReader;
use wisesip_h264::headers::{PocType, Sps};
use wisesip_h264::nal::{NalIter, remove_emulation_prevention};
use wisesip_h264::{Decoder, Frame};

const STREAM: &[u8] = include_bytes!("vectors/sip_cli-640x480.h264");
const MD5S: &str = include_str!("vectors/sip_cli-640x480.md5");
const PICTURES: usize = 155;
/// The captured pictures are I (IDR) every 30 pictures and P between; the capture holds no B picture.
const KEYFRAME_SPACING: usize = 30;

/// The access units of an Annex B stream: the NAL units up to and including each slice (one slice per
/// picture), the way the RTP receiver hands them to the decoder.
fn pictures(stream: &[u8]) -> Vec<Vec<&[u8]>> {
    let mut out = Vec::new();
    let mut current: Vec<&[u8]> = Vec::new();
    for nal in NalIter::new(stream) {
        current.push(nal.as_bytes());
        if matches!(nal.nal_unit_type(), 1 | 5) {
            out.push(std::mem::take(&mut current));
        }
    }
    assert!(current.is_empty(), "NAL units after the last slice");
    out
}

fn md5_hex(frame: &Frame) -> String {
    let mut bytes = frame.y.clone();
    bytes.extend_from_slice(&frame.u);
    bytes.extend_from_slice(&frame.v);
    md5(&bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Feeds every picture as the live receiver does (its NAL units, then `end_picture`) and returns the
/// frames out after each picture, the decode errors, and the frames still held at the end.
fn decode_live(stream: &[u8]) -> (Vec<Vec<Frame>>, usize, usize) {
    // The decoder of the live receiver: a Baseline stream without a reorder signal is released as decoded.
    let mut decoder = Decoder::new().releasing_baseline_at_once();
    let mut out = Vec::new();
    let mut errors = 0;
    for picture in pictures(stream) {
        for nal in picture {
            errors += usize::from(decoder.decode_nal(nal).is_err());
        }
        errors += usize::from(decoder.end_picture().is_err());
        let mut frames = Vec::new();
        while let Some(frame) = decoder.next_frame() {
            frames.push(frame);
        }
        out.push(frames);
    }
    let mut held = 0;
    decoder.flush();
    while decoder.next_frame().is_some() {
        held += 1;
    }
    (out, errors, held)
}

#[test]
fn the_captured_stream_holds_155_pictures_with_parameter_sets_and_an_idr_picture_every_30() {
    let pictures = pictures(STREAM);
    assert_eq!(pictures.len(), PICTURES);
    let types = |p: &Vec<&[u8]>| p.iter().map(|n| n[0] & 0x1f).collect::<Vec<_>>();
    assert_eq!(
        types(&pictures[0]),
        [7, 8, 6, 5],
        "SPS, PPS, SEI, IDR slice"
    );
    let keyframes: Vec<usize> = (0..PICTURES)
        .filter(|&i| pictures[i].last().is_some_and(|n| n[0] & 0x1f == 5))
        .collect();
    let expected: Vec<usize> = (0..PICTURES).step_by(KEYFRAME_SPACING).collect();
    assert_eq!(keyframes, expected);
    let sps = NalIter::new(STREAM)
        .find(|n| n.nal_unit_type() == 7)
        .and_then(|n| Sps::parse(&remove_emulation_prevention(&n.as_bytes()[1..])).ok())
        .expect("an SPS");
    assert_eq!((sps.profile_idc, sps.level_idc), (66, 30));
    assert!(matches!(sps.poc_type, PocType::Lsb { .. }));
}

#[test]
fn every_picture_of_the_captured_stream_is_decoded_with_no_error_and_equals_the_reference_decode() {
    let reference: Vec<&str> = MD5S.lines().collect();
    assert_eq!(reference.len(), PICTURES);
    let (out, errors, _) = decode_live(STREAM);
    assert_eq!(errors, 0, "decode errors");
    let decoded: Vec<&Frame> = out.iter().flatten().collect();
    assert_eq!(decoded.len(), PICTURES, "pictures out before the end");
    for (i, frame) in decoded.iter().enumerate() {
        assert_eq!((frame.width, frame.height), (640, 480));
        assert_eq!(md5_hex(frame), reference[i], "picture {i}");
    }
}

#[test]
fn each_picture_of_the_captured_stream_is_out_before_the_next_is_fed_and_none_is_held_at_the_end() {
    let (out, _, held) = decode_live(STREAM);
    for (i, frames) in out.iter().enumerate() {
        assert_eq!(frames.len(), 1, "frames out after picture {i}");
    }
    assert_eq!(held, 0, "frames held back at the end of the stream");
}

/// Every frame the default decoder gives for `stream`, fed as the live receiver does, in the order they come
/// out: those out after each picture, then those delivered by `flush`. Also how many were out before flush.
fn all_frames(stream: &[u8]) -> (Vec<Frame>, usize) {
    let mut decoder = Decoder::new();
    let mut frames = Vec::new();
    for picture in pictures(stream) {
        for nal in picture {
            decoder.decode_nal(nal).expect("NAL unit decodes");
        }
        decoder.end_picture().expect("the picture decodes");
        frames.extend(std::iter::from_fn(|| decoder.next_frame()));
    }
    let early = frames.len();
    decoder.flush();
    frames.extend(std::iter::from_fn(|| decoder.next_frame()));
    (frames, early)
}

#[test]
fn the_default_decoder_holds_the_captured_pictures_as_the_buffer_rules_say_and_delivers_all_by_flush()
 {
    let reference: Vec<&str> = MD5S.lines().collect();
    let (frames, early) = all_frames(STREAM);
    assert!(early < PICTURES, "no picture was held for reordering");
    assert_eq!(frames.len(), PICTURES);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(md5_hex(frame), reference[i], "picture {i}");
    }
}

/// The stream with `pic_order_cnt_lsb` of the pictures 1 and 2 exchanged, which keeps it legal (both are P
/// pictures that refer back only). Made here from the fixture: each of the two slice headers is read up to
/// the field, the field's bits are rewritten in the unescaped payload, and the payload is escaped again.
fn with_order_counts_of_pictures_1_and_2_exchanged(stream: &[u8]) -> Vec<u8> {
    let sps = NalIter::new(stream)
        .find(|n| n.nal_unit_type() == 7)
        .and_then(|n| Sps::parse(&remove_emulation_prevention(&n.as_bytes()[1..])).ok())
        .expect("an SPS");
    let PocType::Lsb {
        log2_max_pic_order_cnt_lsb: poc_bits,
    } = sps.poc_type
    else {
        panic!("picture order count type 0 expected");
    };
    // The unescaped payload, the bit position of the field and its value.
    let locate = |nal: &[u8]| {
        let rbsp = remove_emulation_prevention(&nal[1..]);
        let mut r = BitReader::new(&rbsp);
        for _ in 0..3 {
            r.read_ue().unwrap(); // first_mb_in_slice, slice_type, pic_parameter_set_id
        }
        r.read_bits(sps.log2_max_frame_num).unwrap();
        if nal[0] & 0x1f == 5 {
            r.read_ue().unwrap(); // idr_pic_id
        }
        let at = r.position();
        let value = r.read_bits(poc_bits).unwrap();
        (rbsp, at, value)
    };
    let nals: Vec<&[u8]> = NalIter::new(stream).map(|n| n.as_bytes()).collect();
    let slices: Vec<usize> = (0..nals.len())
        .filter(|&i| matches!(nals[i][0] & 0x1f, 1 | 5))
        .collect();
    let (first, second) = (locate(nals[slices[1]]).2, locate(nals[slices[2]]).2);
    assert!(first < second, "pictures 1 and 2 have increasing counts");
    let mut out = Vec::new();
    for (i, nal) in nals.iter().enumerate() {
        let mut unit = nal.to_vec();
        if let Some(k) = slices
            .iter()
            .position(|&s| s == i)
            .filter(|k| *k == 1 || *k == 2)
        {
            let (mut rbsp, at, _) = locate(nal);
            let new = if k == 1 { second } else { first };
            for b in 0..poc_bits as usize {
                let bit = ((new >> (poc_bits as usize - 1 - b)) & 1) as u8;
                let (byte, shift) = ((at + b) / 8, 7 - (at + b) % 8);
                rbsp[byte] = (rbsp[byte] & !(1 << shift)) | (bit << shift);
            }
            unit = vec![nal[0]];
            let mut zeros = 0;
            for &b in &rbsp {
                if zeros >= 2 && b <= 3 {
                    unit.push(3);
                    zeros = 0;
                }
                unit.push(b);
                zeros = if b == 0 { zeros + 1 } else { 0 };
            }
        }
        out.extend_from_slice(&[0, 0, 0, 1]);
        out.extend_from_slice(&unit);
    }
    out
}

#[test]
fn a_stream_shown_out_of_decoding_order_comes_out_in_picture_order_count_order() {
    let reference: Vec<&str> = MD5S.lines().collect();
    let swapped = with_order_counts_of_pictures_1_and_2_exchanged(STREAM);
    let (frames, early) = all_frames(&swapped);
    assert!(early < PICTURES, "no picture was held for reordering");
    assert_eq!(frames.len(), PICTURES);
    let mut order: Vec<usize> = (0..PICTURES).collect();
    order.swap(1, 2);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(md5_hex(frame), reference[order[i]], "output {i}");
    }
}

/// The stream with its SPS written again, from the fields of the captured one, with a VUI whose
/// `bitstream_restriction` says `max_num_reorder_frames`.
fn with_a_reorder_limit_in_the_sps(stream: &[u8], max_num_reorder_frames: u32) -> Vec<u8> {
    let sps = NalIter::new(stream)
        .find(|n| n.nal_unit_type() == 7)
        .and_then(|n| Sps::parse(&remove_emulation_prevention(&n.as_bytes()[1..])).ok())
        .expect("an SPS");
    let PocType::Lsb {
        log2_max_pic_order_cnt_lsb,
    } = sps.poc_type
    else {
        panic!("picture order count type 0 expected");
    };
    assert!(sps.frame_crop.is_none() && !sps.vui_parameters_present);
    let mut w = common::BitWriter::new();
    w.bits(sps.profile_idc, 8);
    for flag in sps.constraint_set_flags {
        w.flag(flag);
    }
    w.bits(sps.reserved_zero_2bits, 2);
    w.bits(sps.level_idc, 8);
    w.ue(sps.seq_parameter_set_id);
    w.ue(sps.log2_max_frame_num - 4);
    w.ue(0);
    w.ue(log2_max_pic_order_cnt_lsb - 4);
    w.ue(sps.num_ref_frames);
    w.flag(sps.gaps_in_frame_num_value_allowed);
    w.ue(sps.pic_width_in_mbs - 1);
    w.ue(sps.pic_height_in_mbs - 1);
    w.flag(true); // frame_mbs_only_flag
    w.flag(sps.direct_8x8_inference);
    w.flag(false); // frame_cropping_flag
    w.flag(true); // vui_parameters_present_flag
    for _ in 0..8 {
        w.flag(false); // aspect ratio .. pic_struct_present_flag: none present
    }
    w.flag(true); // bitstream_restriction_flag
    w.flag(true);
    for _ in 0..4 {
        w.ue(0);
    }
    w.ue(max_num_reorder_frames);
    w.ue(max_num_reorder_frames.max(sps.num_ref_frames));
    let rbsp = w.finish();
    let mut unit = vec![0x67];
    let mut zeros = 0;
    for &b in &rbsp {
        if zeros >= 2 && b <= 3 {
            unit.push(3);
            zeros = 0;
        }
        unit.push(b);
        zeros = if b == 0 { zeros + 1 } else { 0 };
    }
    let mut out = Vec::new();
    for nal in NalIter::new(stream) {
        out.extend_from_slice(&[0, 0, 0, 1]);
        if nal.nal_unit_type() == 7 {
            out.extend_from_slice(&unit);
        } else {
            out.extend_from_slice(nal.as_bytes());
        }
    }
    out
}

#[test]
fn an_sps_that_says_no_picture_is_reordered_has_each_picture_out_as_decoded() {
    let reference: Vec<&str> = MD5S.lines().collect();
    let stream = with_a_reorder_limit_in_the_sps(STREAM, 0);
    let (frames, early) = all_frames(&stream);
    assert_eq!(early, PICTURES, "pictures out before flush");
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(md5_hex(frame), reference[i], "picture {i}");
    }
}

#[test]
fn an_sps_that_allows_reordering_has_the_pictures_held_as_the_buffer_rules_say() {
    let stream = with_a_reorder_limit_in_the_sps(STREAM, 2);
    let (frames, early) = all_frames(&stream);
    assert!(early < PICTURES, "no picture was held for reordering");
    assert_eq!(frames.len(), PICTURES);
}

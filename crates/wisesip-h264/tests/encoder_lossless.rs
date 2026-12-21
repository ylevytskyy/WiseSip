//! M4, the lossless tracer: an I_PCM stream through the encoder's public API, the header and NAL writers,
//! config validation, and the oracle harness every later encoder slice uses. Since the encoder gained
//! other macroblock tools, the I_PCM stream comes from the test-only constructor `Encoder::with_tools`.

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use wisesip_h264::bits::BitReader;
use wisesip_h264::enc::Tools;
use wisesip_h264::enc::bitwriter::{BitWriter, nal_unit};
use wisesip_h264::headers::{
    Deblocking, DecRefPicMarking, ParameterSets, PocType, Pps, SliceHeader, Sps,
};
use wisesip_h264::nal::{NalIter, remove_emulation_prevention};
use wisesip_h264::{EncodeError, EncodedFrame, Encoder, EncoderConfig, Frame};

use common::oracle;

/// Writes `rbsp` as a NAL unit behind a start code, splits the stream again and unescapes the payload.
fn nal_round_trip(rbsp: &[u8]) -> Vec<u8> {
    let nal = nal_unit(3, 5, rbsp);
    assert_eq!(nal[0], 0x65, "header byte: nal_ref_idc 3, nal_unit_type 5");
    for window in nal[1..].windows(3) {
        assert!(
            window[0] != 0 || window[1] != 0 || window[2] >= 3,
            "the escaped payload {nal:02x?} contains {window:02x?}"
        );
    }
    let mut stream = vec![0, 0, 1];
    stream.extend_from_slice(&nal);
    // A following NAL unit, so that zero bytes at the end of the first would be taken for padding.
    stream.extend_from_slice(&[0, 0, 1, 0x68, 0x80]);
    let mut nals = NalIter::new(&stream);
    let first = nals.next().expect("the NAL unit is found");
    assert_eq!(first.as_bytes(), nal);
    assert_eq!(nals.count(), 1, "the payload did not emulate a start code");
    first.rbsp()
}

#[test]
fn payloads_that_emulate_start_codes_round_trip_through_the_nal_writer() {
    let payloads: [&[u8]; 9] = [
        &[0x11, 0x00, 0x00, 0x00, 0x22],
        &[0x11, 0x00, 0x00, 0x01, 0x22],
        &[0x11, 0x00, 0x00, 0x02, 0x22],
        &[0x11, 0x00, 0x00, 0x03, 0x22],
        &[0x11, 0x00, 0x00],
        &[0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01],
        &[0x00, 0x00, 0x03, 0x00, 0x00, 0x03, 0x00, 0x00],
        &[0x00, 0x00, 0x04, 0x00, 0x03, 0x00, 0x01, 0x80],
        &[],
    ];
    for payload in payloads {
        assert_eq!(nal_round_trip(payload), payload, "payload {payload:02x?}");
    }
    // The escaped forms, by hand (clause 7.4.1): 03 goes before a byte of 0 to 3 that follows two zeros,
    // and after two zeros that end the payload.
    assert_eq!(
        nal_unit(3, 5, &[0x11, 0, 0, 1, 0x22]),
        [0x65, 0x11, 0, 0, 3, 1, 0x22]
    );
    assert_eq!(nal_unit(3, 5, &[0x11, 0, 0]), [0x65, 0x11, 0, 0, 3]);
    assert_eq!(
        nal_unit(0, 1, &[0, 0, 0, 0, 0]),
        [0x01, 0, 0, 3, 0, 0, 3, 0]
    );
    assert_eq!(nal_unit(3, 7, &[0, 0, 4, 0, 3]), [0x67, 0, 0, 4, 0, 3]);
}

#[test]
fn bits_and_exp_golomb_codes_are_read_back_by_the_decoders_bit_reader() {
    let unsigned = [0u32, 1, 2, 3, 7, 8, 254, 255, 65535, 1 << 20, u32::MAX - 1];
    let signed = [
        0i32,
        1,
        -1,
        2,
        -2,
        26,
        -26,
        32767,
        -32768,
        i32::MAX,
        -i32::MAX,
    ];
    let mut w = BitWriter::new();
    let mut helper = common::BitWriter::new();
    w.put_bits(0b101, 3);
    helper.bits(0b101, 3);
    for &v in &unsigned {
        w.put_ue(v);
        helper.ue(v);
    }
    w.put_bit(true);
    helper.bit(true);
    for &v in &signed {
        w.put_se(v);
        helper.se(v);
    }
    w.put_bits(0xDEAD_BEEF, 32);
    helper.bits(0xDEAD_BEEF, 32);
    assert!(!w.is_aligned());
    let rbsp = w.finish_rbsp();
    assert_eq!(
        rbsp,
        helper.finish(),
        "the shipped writer and the test helper agree"
    );

    let mut r = BitReader::new(&rbsp);
    assert_eq!(r.read_bits(3).unwrap(), 0b101);
    for &v in &unsigned {
        assert_eq!(r.read_ue().unwrap(), v);
    }
    assert!(r.read_bit().unwrap());
    for &v in &signed {
        assert_eq!(r.read_se().unwrap(), v);
    }
    assert_eq!(r.read_bits(32).unwrap(), 0xDEAD_BEEF);
    assert!(!r.more_rbsp_data(), "only the trailing bits remain");
}

#[test]
fn aligned_bytes_follow_the_alignment_zero_bits() {
    let mut w = BitWriter::new();
    w.put_bits(0b11, 2);
    w.align_with_zeros();
    assert!(w.is_aligned());
    w.put_bytes(&[0xAB, 0xCD]);
    w.put_bit(false);
    assert_eq!(w.finish_rbsp(), [0xC0, 0xAB, 0xCD, 0x40]);
    // An aligned writer still gets a whole byte of trailing bits.
    let mut w = BitWriter::new();
    w.put_bytes(&[0x01]);
    assert_eq!(w.finish_rbsp(), [0x01, 0x80]);
}

fn config(width: u32, height: u32) -> EncoderConfig {
    EncoderConfig {
        width,
        height,
        fps: 15,
        bitrate_bps: 900_000,
        fixed_qp: None,
        keyframe_interval: 0,
        max_keyframe_bytes: 0,
    }
}

/// An encoder limited to I_PCM macroblocks: what it writes is lossless.
fn lossless(config: EncoderConfig) -> Encoder {
    Encoder::with_tools(config, Tools::PcmOnly).expect("a valid config")
}

#[test]
fn the_parameter_sets_carry_the_fixed_stream_shape_before_any_picture_is_encoded() {
    let encoder = Encoder::new(config(640, 480)).expect("a valid config");
    let (sps_nal, pps_nal) = encoder.parameter_sets();
    assert_eq!(sps_nal[0], 0x67, "SPS: nal_ref_idc 3, nal_unit_type 7");
    assert_eq!(pps_nal[0], 0x68, "PPS: nal_ref_idc 3, nal_unit_type 8");
    // The SPS starts with profile_idc, the constraint flags and level_idc: the profile-level-id.
    assert_eq!(sps_nal[1..4], [0x42, 0xC0, 0x1E]);
    assert_eq!(encoder.profile_level_id(), [0x42, 0xC0, 0x1E]);

    let sps = Sps::parse(&remove_emulation_prevention(&sps_nal[1..])).expect("the SPS parses");
    assert_eq!(
        sps,
        Sps {
            profile_idc: 66,
            constraint_set_flags: [true, true, false, false, false, false],
            reserved_zero_2bits: 0,
            level_idc: 30,
            seq_parameter_set_id: 0,
            log2_max_frame_num: 8,
            poc_type: PocType::FrameNum,
            num_ref_frames: 1,
            gaps_in_frame_num_value_allowed: false,
            pic_width_in_mbs: 40,
            pic_height_in_mbs: 30,
            direct_8x8_inference: true,
            frame_crop: None,
            vui_parameters_present: false,
            max_num_reorder_frames: None,
        }
    );
    let pps = Pps::parse(&remove_emulation_prevention(&pps_nal[1..])).expect("the PPS parses");
    assert_eq!(
        pps,
        Pps {
            pic_parameter_set_id: 0,
            seq_parameter_set_id: 0,
            entropy_coding_mode_flag: false,
            bottom_field_pic_order_in_frame_present: false,
            num_ref_idx_l0_default_active: 1,
            num_ref_idx_l1_default_active: 1,
            weighted_pred_flag: false,
            weighted_bipred_idc: 0,
            pic_init_qp: 26,
            pic_init_qs: 26,
            chroma_qp_index_offset: 0,
            deblocking_filter_control_present: true,
            constrained_intra_pred: false,
            redundant_pic_cnt_present: false,
        }
    );
    // Both written out by hand from clause 7.3.2.
    assert_eq!(
        sps_nal,
        [0x67, 0x42, 0xC0, 0x1E, 0x95, 0xA0, 0x28, 0x0F, 0x64]
    );
    assert_eq!(pps_nal, [0x68, 0xCE, 0x3C, 0x80]);
}

#[test]
fn an_invalid_config_is_refused_with_the_matching_error() {
    let unsupported = |width, height| {
        assert_eq!(
            Encoder::new(config(width, height)).err(),
            Some(EncodeError::UnsupportedSize { width, height }),
            "{width}x{height}"
        );
    };
    unsupported(100, 75); // not multiples of 16
    unsupported(64, 40);
    unsupported(0, 48);
    unsupported(64, 0);
    unsupported(1824, 16); // 114 macroblocks wide: over level 3's 113
    unsupported(16, 1824);
    unsupported(1808, 240); // 113 x 15 = 1695 macroblocks: over level 3's 1620
    assert!(
        Encoder::new(config(1808, 16)).is_ok(),
        "113 macroblocks wide is within level 3"
    );
    assert!(
        Encoder::new(config(720, 576)).is_ok(),
        "1620 macroblocks is within level 3"
    );

    let invalid = |what: &str, change: &dyn Fn(&mut EncoderConfig)| {
        let mut c = config(640, 480);
        change(&mut c);
        assert!(
            matches!(Encoder::new(c).err(), Some(EncodeError::InvalidConfig(_))),
            "{what}"
        );
    };
    invalid("fps 0", &|c| c.fps = 0);
    invalid("1200 macroblocks at 34 fps: over 40500 per second", &|c| {
        c.fps = 34
    });
    assert!(
        Encoder::new(EncoderConfig {
            fps: 25,
            ..config(720, 576)
        })
        .is_ok(),
        "1620 macroblocks at 25 fps are exactly level 3's 40500 per second"
    );
    assert!(
        matches!(
            Encoder::new(EncoderConfig {
                fps: 26,
                ..config(720, 576)
            })
            .err(),
            Some(EncodeError::InvalidConfig(_))
        ),
        "1620 macroblocks at 26 fps: over 40500 per second"
    );
    invalid("bitrate 0 without a fixed QP", &|c| c.bitrate_bps = 0);
    invalid("bitrate over level 3's 10 Mbit/s", &|c| {
        c.bitrate_bps = 10_000_001
    });
    invalid("fixed QP 9", &|c| c.fixed_qp = Some(9));
    invalid("fixed QP 52", &|c| c.fixed_qp = Some(52));
    invalid("fixed QP 9 with a valid bitrate", &|c| {
        c.fixed_qp = Some(9);
        c.bitrate_bps = 0;
    });

    let valid = |what: &str, change: &dyn Fn(&mut EncoderConfig)| {
        let mut c = config(640, 480);
        change(&mut c);
        assert!(Encoder::new(c).is_ok(), "{what}");
    };
    valid("1200 macroblocks at 33 fps", &|c| c.fps = 33);
    valid("bitrate 0 with a fixed QP", &|c| {
        c.bitrate_bps = 0;
        c.fixed_qp = Some(10);
    });
    valid("fixed QP 51", &|c| c.fixed_qp = Some(51));
    valid("10 Mbit/s", &|c| c.bitrate_bps = 10_000_000);
}

/// A frame whose samples are a function of plane, position and `seed`.
fn patterned_frame(width: u32, height: u32, seed: u32) -> Frame {
    let plane = |w: u32, h: u32, salt: u32| -> Vec<u8> {
        (0..w * h)
            .map(|i| (i.wrapping_mul(2_654_435_761).wrapping_add(seed * 97 + salt) >> 13) as u8)
            .collect()
    };
    Frame {
        width,
        height,
        poc: 0,
        y: plane(width, height, 1),
        u: plane(width / 2, height / 2, 2),
        v: plane(width / 2, height / 2, 3),
    }
}

/// Parses the slice header of `nal` against the parameter sets in `sps_nal` and `pps_nal`.
fn parse_slice_header(sps_nal: &[u8], pps_nal: &[u8], nal: &[u8]) -> SliceHeader {
    let mut sets = ParameterSets::new();
    sets.insert_sps(Sps::parse(&remove_emulation_prevention(&sps_nal[1..])).expect("SPS"));
    sets.insert_pps(Pps::parse(&remove_emulation_prevention(&pps_nal[1..])).expect("PPS"));
    let rbsp = remove_emulation_prevention(&nal[1..]);
    SliceHeader::parse(nal[0] & 0x1f, (nal[0] >> 5) & 3, &rbsp, &sets).expect("slice header")
}

#[test]
fn every_picture_is_an_idr_slice_with_the_fixed_header_behind_the_parameter_sets() {
    let first = lossless(config(64, 48))
        .encode(&patterned_frame(64, 48, 0))
        .expect("the frame encodes");
    assert_eq!(
        first.qp, 30,
        "without a fixed QP the first picture uses QP 30"
    );
    // Later pictures follow the rate; a fixed QP keeps the header the same for all three.
    let mut encoder = lossless(EncoderConfig {
        fixed_qp: Some(30),
        ..config(64, 48)
    });
    let (sps_nal, pps_nal) = encoder.parameter_sets();
    assert!(encoder.reconstruction().is_none(), "nothing is encoded yet");
    for picture in 0..3u32 {
        let encoded = encoder
            .encode(&patterned_frame(64, 48, picture))
            .expect("the frame encodes");
        assert!(encoded.keyframe);
        assert_eq!(encoded.qp, 30);
        assert_eq!(encoded.nals.len(), 3, "SPS, PPS and one slice");
        assert_eq!(encoded.nals[0], sps_nal);
        assert_eq!(encoded.nals[1], pps_nal);
        assert_eq!(
            parse_slice_header(&sps_nal, &pps_nal, &encoded.nals[2]),
            SliceHeader {
                nal_unit_type: 5,
                nal_ref_idc: 3,
                first_mb_in_slice: 0,
                slice_type_code: 7,
                pic_parameter_set_id: 0,
                frame_num: 0,
                idr_pic_id: Some(picture),
                pic_order_cnt_lsb: None,
                delta_pic_order_cnt_bottom: None,
                delta_pic_order_cnt: Vec::new(),
                redundant_pic_cnt: None,
                num_ref_idx_active_override: None,
                num_ref_idx_l0_active: 0,
                ref_pic_list_modification_l0: None,
                dec_ref_pic_marking: Some(DecRefPicMarking::Idr {
                    no_output_of_prior_pics: false,
                    long_term_reference: false,
                }),
                slice_qp_delta: 4,
                deblocking: Some(Deblocking {
                    disable_deblocking_filter_idc: 0,
                    slice_alpha_c0_offset_div2: 0,
                    slice_beta_offset_div2: 0,
                }),
                // Counted by hand: 1 + 7 + 1 + 8 bits to frame_num, idr_pic_id (1 bit for 0, 3 for 1 and
                // 2), 2 marking bits, 7 bits of slice_qp_delta, 3 bits of deblocking control.
                slice_data_bit_offset: if picture == 0 { 30 } else { 32 },
            }
        );
    }
}

#[test]
fn a_fixed_qp_is_the_slice_qp_and_is_reported() {
    let mut c = config(16, 16);
    c.fixed_qp = Some(21);
    let mut encoder = lossless(c);
    let (sps_nal, pps_nal) = encoder.parameter_sets();
    let encoded = encoder
        .encode(&patterned_frame(16, 16, 0))
        .expect("encodes");
    assert_eq!(encoded.qp, 21);
    let header = parse_slice_header(&sps_nal, &pps_nal, &encoded.nals[2]);
    assert_eq!(header.slice_qp_delta, 21 - 26);
}

#[test]
fn idr_pic_id_counts_up_and_wraps_at_65536() {
    let mut encoder = lossless(config(16, 16));
    let (sps_nal, pps_nal) = encoder.parameter_sets();
    let frame = patterned_frame(16, 16, 0);
    let mut ids = Vec::new();
    for picture in 0..65538u32 {
        let encoded = encoder.encode(&frame).expect("encodes");
        if !(2..65534).contains(&picture) {
            ids.push(parse_slice_header(&sps_nal, &pps_nal, &encoded.nals[2]).idr_pic_id);
        }
    }
    assert_eq!(
        ids,
        [Some(0), Some(1), Some(65534), Some(65535), Some(0), Some(1)]
    );
}

#[test]
fn a_frame_that_does_not_match_the_config_is_refused_and_the_next_good_frame_encodes() {
    let mut encoder = lossless(config(64, 48));
    let good = patterned_frame(64, 48, 5);
    type Damage<'a> = (&'a str, &'a dyn Fn(&mut Frame));
    let broken: [Damage; 9] = [
        ("short Cb plane", &|f| {
            f.u.pop();
        }),
        ("short Cr plane", &|f| {
            f.v.pop();
        }),
        ("long Cr plane", &|f| f.v.push(0)),
        ("long Cb plane", &|f| f.u.push(0)),
        ("long luma plane", &|f| f.y.push(0)),
        ("short luma plane", &|f| {
            f.y.pop();
        }),
        ("empty planes", &|f| {
            f.y.clear();
            f.u.clear();
            f.v.clear();
        }),
        ("another width", &|f| f.width = 48),
        ("another size with matching planes", &|f| {
            *f = patterned_frame(48, 64, 5);
        }),
    ];
    for (what, damage) in broken {
        let mut frame = good.clone();
        damage(&mut frame);
        assert_eq!(
            encoder.encode(&frame).err(),
            Some(EncodeError::FrameSizeMismatch),
            "{what}"
        );
    }
    assert!(
        encoder.reconstruction().is_none(),
        "no refused frame was encoded"
    );
    let encoded = encoder.encode(&good).expect("the good frame encodes");
    let (sps_nal, pps_nal) = encoder.parameter_sets();
    let header = parse_slice_header(&sps_nal, &pps_nal, &encoded.nals[2]);
    assert_eq!(
        header.idr_pic_id,
        Some(0),
        "the refused frames used no idr_pic_id"
    );
    let reconstruction = encoder.reconstruction().expect("a picture was encoded");
    let raised = |plane: &[u8]| plane.iter().map(|&s| s.max(1)).collect::<Vec<u8>>();
    assert_eq!(
        (&reconstruction.y, &reconstruction.u, &reconstruction.v),
        (&raised(&good.y), &raised(&good.u), &raised(&good.v)),
        "I_PCM is lossless but for a sample of 0, which is written as 1"
    );
    assert_eq!((reconstruction.width, reconstruction.height), (64, 48));
}

/// Runs `scripts/h264/synthetic-source.py`, the source of the JM feasibility measurement, with its default
/// noise mask 7 and returns the bytes it writes.
fn python_scene(width: u32, height: u32, frames: usize) -> Vec<u8> {
    let scratch = common::oracle::Scratch::new("python-scene");
    let out = scratch.path().join("scene.yuv");
    let script =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/h264/synthetic-source.py");
    let output = Command::new("python3")
        .arg("-I")
        .arg(&script)
        .args([width.to_string(), height.to_string(), frames.to_string()])
        .arg(&out)
        .output()
        .unwrap_or_else(|e| {
            panic!("cannot run python3 (needed to check the scene generator): {e}")
        });
    assert!(
        output.status.success(),
        "synthetic-source.py failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::read(&out).expect("the script's output")
}

#[test]
fn the_moving_scene_equals_the_script_the_jm_measurement_used() {
    // 64x48 is the size of the lossless test; 640x480 is the size of the measurement (the moving blocks
    // wrap differently at each size). 12 pictures at 64x48 take both blocks through a wrap.
    for (width, height, frames) in [(64, 48, 12), (640, 480, 2)] {
        let scene = common::scene::moving(width, height, frames);
        assert_eq!(scene.len(), frames);
        let mut bytes = Vec::new();
        for frame in &scene {
            assert_eq!((frame.width, frame.height), (width, height));
            bytes.extend_from_slice(&frame.y);
            bytes.extend_from_slice(&frame.u);
            bytes.extend_from_slice(&frame.v);
        }
        let expected = python_scene(width, height, frames);
        assert_eq!(bytes.len(), expected.len(), "{width}x{height}");
        assert!(
            bytes == expected,
            "{width}x{height}: the scene differs from the script"
        );
    }
}

#[test]
fn five_i_pcm_pictures_are_decoded_to_the_source_by_all_four_decodes() {
    let source = common::scene::moving(64, 48, 5);
    let run = oracle::encode_and_decode_with(lossless(config(64, 48)), &source);
    // `encode_and_decode` already holds the four decodes equal to each other; lossless means they equal
    // the source too.
    for (name, decode) in [
        ("the encoder's reconstruction", &run.reconstruction),
        ("Decoder", &run.decoder),
        ("ffmpeg", &run.ffmpeg),
        ("JM", &run.jm),
    ] {
        assert_eq!(decode.len(), 5, "{name}: frames");
        assert_eq!(oracle::first_difference(&source, decode), None, "{name}");
    }
    assert_eq!(oracle::psnr(&source, &run.decoder), [f64::INFINITY; 3]);

    let histogram = &run.histogram;
    assert_eq!(
        histogram.nal_unit_types,
        BTreeMap::from([(5, 5), (7, 5), (8, 5)])
    );
    assert_eq!(histogram.idr_pictures, 5);
    assert_eq!(
        histogram.i_mb_types,
        BTreeMap::from([(25, 5 * 12)]),
        "every macroblock is I_PCM"
    );
    // 12 macroblocks of 384 samples and one mb_type byte each, behind a slice header of 4 or 5 bytes.
    for encoded in &run.encoded {
        let slice = &encoded.nals[2];
        assert!(
            (12 * 385 + 5..=12 * 385 + 7 + 12 * 385 / 3).contains(&slice.len()),
            "slice of {} bytes",
            slice.len()
        );
    }
}

#[test]
fn the_compare_fails_when_an_oracle_is_missing_or_complains_or_frame_counts_differ() {
    let source = common::scene::moving(16, 16, 2);
    let mut encoder = lossless(config(16, 16));
    let encoded: Vec<EncodedFrame> = source
        .iter()
        .map(|f| encoder.encode(f).expect("encodes"))
        .collect();
    let stream = oracle::annex_b(&encoded);
    let nowhere = Path::new("/nonexistent/oracle");

    // A missing oracle.
    let e = oracle::decode_with_ffmpeg(nowhere, &stream, 16, 16).unwrap_err();
    assert!(e.contains("cannot run ffmpeg"), "{e}");
    let e = oracle::decode_with_jm(nowhere, &stream, 16, 16).unwrap_err();
    assert!(e.contains("cannot run JM"), "{e}");

    // The intact stream decodes in both.
    let ffmpeg =
        oracle::decode_with_ffmpeg(&oracle::ffmpeg_path(), &stream, 16, 16).expect("ffmpeg");
    let jm = oracle::decode_with_jm(&oracle::jm_path(), &stream, 16, 16).expect("JM");
    assert_eq!(oracle::first_difference(&source, &ffmpeg), None);
    assert_eq!(oracle::first_difference(&source, &jm), None);

    // A damaged stream: the second picture's slice loses its second half. ffmpeg still exits 0 and
    // writes frames; only its stderr tells.
    let cut = stream.len() - encoded[1].nals[2].len() / 2;
    let e = oracle::decode_with_ffmpeg(&oracle::ffmpeg_path(), &stream[..cut], 16, 16).unwrap_err();
    assert!(e.contains("ffmpeg complained"), "{e}");

    // Frame counts and contents.
    let named = |frames: &[Frame]| [("first", frames.to_vec()), ("second", source.clone())];
    assert_eq!(oracle::compare(2, &named(&source)), Ok(()));
    let e = oracle::compare(3, &named(&source)).unwrap_err();
    assert!(e.contains("2 frames") && e.contains("expected 3"), "{e}");
    let e = oracle::compare(2, &named(&source[..1])).unwrap_err();
    assert!(e.contains("first") && e.contains("1 frames"), "{e}");
    let mut changed = source.clone();
    changed[1].v[63] ^= 1;
    let e = oracle::compare(2, &named(&changed)).unwrap_err();
    assert!(
        e.contains("frame 1") && e.contains("Cr") && e.contains("63"),
        "{e}"
    );
    // The picture order count is not part of the comparison: the oracles do not report it.
    let mut renumbered = source.clone();
    renumbered[1].poc = 2;
    assert_eq!(oracle::compare(2, &named(&renumbered)), Ok(()));
}

#[test]
fn jm_decodes_the_first_60_pictures_of_a_longer_stream() {
    let source = common::scene::moving(16, 16, 61);
    let run = oracle::encode_and_decode_with(lossless(config(16, 16)), &source);
    assert_eq!(
        (
            run.reconstruction.len(),
            run.decoder.len(),
            run.ffmpeg.len(),
            run.jm.len()
        ),
        (61, 61, 61, 60)
    );
    assert_eq!(oracle::first_difference(&source[..60], &run.jm), None);
}

#[test]
fn psnr_is_computed_per_plane_from_the_mean_squared_error() {
    let frame = |y: u8, u: u8, v: u8| Frame {
        width: 16,
        height: 16,
        poc: 0,
        y: vec![y; 256],
        u: vec![u; 64],
        v: vec![v; 64],
    };
    let [y, u, v] = oracle::psnr(
        &[frame(100, 100, 100), frame(100, 100, 100)],
        &[frame(100, 110, 100), frame(102, 110, 100)],
    );
    // Luma: errors 0 and 2 over two frames, MSE 2; 10 log10(255^2 / 2) = 45.12. Cb: MSE 100, 28.13.
    assert!((y - 45.12).abs() < 0.01, "{y}");
    assert!((u - 28.13).abs() < 0.01, "{u}");
    assert_eq!(v, f64::INFINITY);
}

#[test]
fn a_sample_of_0_is_written_as_1_in_an_i_pcm_macroblock() {
    // The Baseline profile forbids a PCM sample of 0 (Annex A; JM's encoder raises it to 1 for the
    // profiles before the high ones), and no decoder objects to one, so the stream is read here.
    // Samples 00 00 00, 00 00 01, 00 00 02 and 00 00 03 in every plane, and an all-zero picture.
    let plane = |len: usize, phase: usize| -> Vec<u8> {
        (0..len)
            .map(|i| {
                if (i + phase) % 3 == 2 {
                    ((i + phase) / 3 % 4) as u8
                } else {
                    0
                }
            })
            .collect()
    };
    let look_alikes = |phase: usize| Frame {
        width: 32,
        height: 32,
        poc: 0,
        y: plane(1024, phase),
        u: plane(256, phase + 1),
        v: plane(256, phase + 2),
    };
    let zeros = Frame {
        width: 32,
        height: 32,
        poc: 0,
        y: vec![0; 1024],
        u: vec![0; 256],
        v: vec![0; 256],
    };
    let source = [look_alikes(0), zeros, look_alikes(1)];
    let raised: Vec<Frame> = source
        .iter()
        .map(|frame| {
            let raise = |plane: &[u8]| plane.iter().map(|&s| s.max(1)).collect::<Vec<u8>>();
            Frame {
                y: raise(&frame.y),
                u: raise(&frame.u),
                v: raise(&frame.v),
                ..frame.clone()
            }
        })
        .collect();
    let run = oracle::encode_and_decode_with(lossless(config(32, 32)), &source);
    assert_eq!(oracle::first_difference(&raised, &run.decoder), None);
    assert_eq!(oracle::first_difference(&raised, &run.jm), None);
    // A picture of I_PCM macroblocks is its samples behind a few header bytes: with no sample of 0, no
    // two zero bytes follow each other in the slice, and nothing is escaped.
    for (picture, encoded) in run.encoded.iter().enumerate() {
        let slice = encoded.nals.last().expect("a slice");
        let zero_pairs = slice[8..].windows(2).filter(|w| w == &[0, 0]).count();
        assert_eq!(zero_pairs, 0, "picture {picture} holds samples of 0");
    }
}

#[test]
fn a_difference_in_any_one_of_the_four_decodes_is_reported_by_name() {
    let source = common::scene::moving(16, 16, 61);
    let jm = &source[..oracle::JM_MAX_PICTURES];
    assert_eq!(oracle::compare_four(&source, &source, &source, jm), Ok(()));
    let damaged = |frames: &[Frame], picture: usize| {
        let mut frames = frames.to_vec();
        frames[picture].y[7] ^= 0x80;
        frames
    };
    // Picture 59 is the last one JM sees; picture 60 only the other three.
    for picture in [0, 59] {
        let cases = [
            (
                "the encoder's reconstruction",
                oracle::compare_four(&damaged(&source, picture), &source, &source, jm),
            ),
            (
                "Decoder",
                oracle::compare_four(&source, &damaged(&source, picture), &source, jm),
            ),
            (
                "ffmpeg",
                oracle::compare_four(&source, &source, &damaged(&source, picture), jm),
            ),
            (
                "JM",
                oracle::compare_four(&source, &source, &source, &damaged(jm, picture)),
            ),
        ];
        for (name, result) in cases {
            let e = result.expect_err(name);
            assert!(
                e.contains(name) && e.contains(&format!("frame {picture}")),
                "{name}: {e}"
            );
        }
    }
    let e = oracle::compare_four(&source, &source, &damaged(&source, 60), jm).unwrap_err();
    assert!(e.contains("ffmpeg") && e.contains("frame 60"), "{e}");
    // A decode with a frame missing, each in turn.
    let e = oracle::compare_four(&source, &source[..60], &source, jm).unwrap_err();
    assert!(e.contains("Decoder has 60 frames"), "{e}");
    let e = oracle::compare_four(&source, &source, &source[..60], jm).unwrap_err();
    assert!(e.contains("ffmpeg has 60 frames"), "{e}");
    let e = oracle::compare_four(&source, &source, &source, &jm[..59]).unwrap_err();
    assert!(e.contains("JM has 59 frames"), "{e}");
    // JM must have seen every picture of a short stream.
    let e =
        oracle::compare_four(&source[..5], &source[..5], &source[..5], &source[..4]).unwrap_err();
    assert!(e.contains("JM has 4 frames"), "{e}");
    // The third of three decodes is compared too.
    let three = [
        ("a", source.clone()),
        ("b", source.clone()),
        ("c", damaged(&source, 3)),
    ];
    let e = oracle::compare(61, &three).unwrap_err();
    assert!(e.contains("a and c differ"), "{e}");
}

#[test]
fn an_oracle_that_exits_with_an_error_or_writes_a_partial_frame_is_an_error() {
    let source = common::scene::moving(16, 16, 1);
    let mut encoder = lossless(config(16, 16));
    let stream = oracle::annex_b(&[encoder.encode(&source[0]).expect("encodes")]);
    // A program that exits 1 without output stands in for a decoder that fails.
    let e = oracle::decode_with_jm(Path::new("/usr/bin/false"), &stream, 16, 16).unwrap_err();
    assert!(e.contains("JM failed"), "{e}");
    let e = oracle::decode_with_ffmpeg(Path::new("/usr/bin/false"), &stream, 16, 16).unwrap_err();
    assert!(e.contains("ffmpeg wrote no output"), "{e}");

    assert_eq!(
        oracle::split_i420(&[0; 768], 16, 16).map(|f| f.len()),
        Ok(2)
    );
    assert_eq!(oracle::split_i420(&[], 16, 16).map(|f| f.len()), Ok(0));
    let e = oracle::split_i420(&[0; 767], 16, 16).unwrap_err();
    assert!(e.contains("not whole"), "{e}");
}

#[test]
#[should_panic(expected = "the slice ends after its last macroblock")]
fn the_histogram_refuses_a_slice_with_data_after_its_last_macroblock() {
    // A two-macroblock slice behind the parameter sets of a one-macroblock picture.
    let mut wide = lossless(config(32, 16));
    let narrow = lossless(config(16, 16));
    let mut encoded = wide.encode(&patterned_frame(32, 16, 0)).expect("encodes");
    let (sps, pps) = narrow.parameter_sets();
    encoded.nals[0] = sps;
    encoded.nals[1] = pps;
    oracle::histogram(&[encoded]);
}

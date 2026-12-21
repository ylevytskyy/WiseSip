//! AC-11: hostile and corrupted input returns errors instead of panicking or hanging, and a mid-stream
//! IDR activating a new SPS with different dimensions re-initialises the decoder cleanly.

mod common;

use common::{BitWriter, manifest};
use wisesip_h264::headers::{HeaderError, Sps};
use wisesip_h264::nal::NalIter;
use wisesip_h264::{DecodeError, Decoder};

fn build_sps_nal(width_mbs: u32, height_mbs: u32) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.bits(66, 8);
    w.bits(0b01_0000, 6);
    w.bits(0, 2);
    w.bits(30, 8);
    w.ue(0);
    w.ue(0); // log2_max_frame_num_minus4
    w.ue(2); // pic_order_cnt_type 2
    w.ue(1); // num_ref_frames
    w.flag(false); // gaps_in_frame_num_value_allowed_flag
    w.ue(width_mbs - 1);
    w.ue(height_mbs - 1);
    w.flag(true); // frame_mbs_only_flag
    w.flag(true); // direct_8x8_inference_flag
    w.flag(false); // frame_cropping_flag
    w.flag(false); // vui_parameters_present_flag
    let mut nal = vec![0x67];
    nal.extend(w.finish());
    nal
}

#[test]
fn hostile_sps_with_huge_dimensions_is_rejected_without_allocating_gigabytes() {
    // 1024 x 1024 macroblocks = 16384 x 16384 pixels (~400 MB per YUV frame).
    let huge_dim = build_sps_nal(1024, 1024);
    assert_eq!(
        Sps::parse(&huge_dim[1..]),
        Err(HeaderError::OutOfRange("pic_width_in_mbs_minus1"))
    );
    let mut decoder = Decoder::new();
    assert_eq!(
        decoder.decode_nal(&huge_dim),
        Err(DecodeError::Header(HeaderError::OutOfRange(
            "pic_width_in_mbs_minus1"
        )))
    );

    // 256 x 256 macroblocks = 65,536 macroblocks, exceeding Level 5.2 MaxFS (36,864 macroblocks).
    let huge_area = build_sps_nal(256, 256);
    assert_eq!(
        Sps::parse(&huge_area[1..]),
        Err(HeaderError::OutOfRange("frame macroblock count"))
    );
    assert_eq!(
        decoder.decode_nal(&huge_area),
        Err(DecodeError::Header(HeaderError::OutOfRange(
            "frame macroblock count"
        )))
    );
}

#[test]
fn truncated_idr_slice_returns_truncated_error_and_never_panics() {
    let stream = manifest()
        .into_iter()
        .find(|s| s.name == "NL1_Sony_D")
        .expect("NL1_Sony_D in manifest");
    let bytes = std::fs::read(stream.bitstream_path()).expect("NL1_Sony_D bitstream");
    let nals: Vec<_> = NalIter::new(&bytes)
        .map(|n| n.as_bytes().to_vec())
        .collect();

    let mut decoder = Decoder::new();
    for nal in &nals {
        let nut = nal[0] & 0x1f;
        if nut == 7 || nut == 8 {
            decoder.decode_nal(nal).expect("SPS/PPS parses");
        } else if nut == 5 {
            // Truncate the IDR slice to just its NAL header byte (1 byte), so the slice header is truncated.
            let err = decoder
                .decode_nal(&nal[..1])
                .expect_err("truncated IDR header must fail");
            assert_eq!(err, DecodeError::Truncated);

            // Also truncate mid-macroblock data and trigger picture completion with an AUD (type 9).
            let half = nal.len() / 2;
            let res_slice = decoder.decode_nal(&nal[..half]);
            let res_aud = decoder.decode_nal(&[0x09, 0x10]);
            assert!(
                res_slice.is_err() || res_aud.is_err(),
                "truncated IDR slice data must return Err"
            );
            break;
        }
    }
}

#[test]
fn mid_stream_idr_with_new_sps_reinitialises_decoder_while_non_idr_dimension_mismatch_errors() {
    let qcif_stream = manifest()
        .into_iter()
        .find(|s| s.name == "BA_MW_D")
        .expect("BA_MW_D in manifest");
    let vga_stream = manifest()
        .into_iter()
        .find(|s| s.name == "synth_640x480")
        .expect("synth_640x480 in manifest");

    let qcif_bytes = std::fs::read(qcif_stream.bitstream_path()).expect("BA_MW_D bitstream");
    let vga_bytes = std::fs::read(vga_stream.bitstream_path()).expect("synth_640x480 bitstream");

    let qcif_nals: Vec<_> = NalIter::new(&qcif_bytes)
        .map(|n| n.as_bytes().to_vec())
        .collect();
    let vga_nals: Vec<_> = NalIter::new(&vga_bytes)
        .map(|n| n.as_bytes().to_vec())
        .collect();

    // 1. Mid-stream IDR with a new SPS of a different size (176x144 -> 640x480) re-initialises the decoder.
    let mut decoder = Decoder::new();
    let mut widths = Vec::new();
    for nal in qcif_nals.iter().take(6) {
        decoder.decode_nal(nal).expect("QCIF NAL decodes");
        while let Some(f) = decoder.next_frame() {
            widths.push((f.width, f.height));
        }
    }
    for nal in vga_nals.iter().take(5) {
        decoder.decode_nal(nal).expect("VGA NAL decodes");
        while let Some(f) = decoder.next_frame() {
            widths.push((f.width, f.height));
        }
    }
    decoder.flush();
    while let Some(f) = decoder.next_frame() {
        widths.push((f.width, f.height));
    }
    assert!(
        widths.contains(&(176, 144)),
        "decoded QCIF frames before resolution switch: {widths:?}"
    );
    assert!(
        widths.contains(&(640, 480)),
        "decoded VGA frames after mid-stream IDR resolution switch: {widths:?}"
    );

    // 2. Hostile non-IDR P slice after an SPS dimension change (without an IDR) must return Err, not panic!
    let mut hostile = Decoder::new();
    // Feed QCIF SPS, PPS, and IDR slice (first 3 NALs of BA_MW_D).
    for nal in qcif_nals.iter().take(3) {
        hostile.decode_nal(nal).expect("QCIF setup");
    }
    // Overwrite SPS 0 with VGA SPS (640x480), then feed a non-IDR P slice from VGA stream and finish picture.
    let vga_sps = vga_nals
        .iter()
        .find(|n| (n[0] & 0x1f) == 7)
        .expect("VGA SPS");
    let vga_p = vga_nals
        .iter()
        .find(|n| (n[0] & 0x1f) == 1)
        .expect("VGA P slice");
    hostile.decode_nal(vga_sps).expect("VGA SPS");
    let r1 = hostile.decode_nal(vga_p);
    let r2 = hostile.decode_nal(&[0x09, 0x10]); // AUD to finish picture
    assert!(
        r1.is_err() || r2.is_err(),
        "non-IDR P slice referencing incompatible DPB dimensions must return Err"
    );
}

#[test]
fn hostile_poc_cycle_and_huge_frame_num_gap_do_not_overflow_or_hang() {
    use std::time::Instant;
    use wisesip_h264::dpb::Dpb;
    use wisesip_h264::headers::{DecRefPicMarking, PocType, SliceHeader};
    use wisesip_h264::poc::PocState;
    use wisesip_h264::recon::Picture;

    // 1. Extreme POC cycle offsets (i32::MAX / i32::MIN) with large frame_num must not panic on i64 overflow.
    let sps_poc = Sps {
        profile_idc: 66,
        constraint_set_flags: [false, true, false, false, false, false],
        reserved_zero_2bits: 0,
        level_idc: 52,
        seq_parameter_set_id: 0,
        log2_max_frame_num: 16,
        poc_type: PocType::Cycle {
            delta_pic_order_always_zero: false,
            offset_for_non_ref_pic: i32::MAX,
            offset_for_top_to_bottom_field: i32::MAX,
            offset_for_ref_frame: vec![i32::MAX; 255],
        },
        num_ref_frames: 1,
        gaps_in_frame_num_value_allowed: true,
        pic_width_in_mbs: 160,
        pic_height_in_mbs: 90,
        direct_8x8_inference: true,
        frame_crop: None,
        vui_parameters_present: false,
        max_num_reorder_frames: None,
    };
    let mut poc_state = PocState::new();
    for step in 0..20u32 {
        let header = SliceHeader {
            nal_unit_type: if step == 0 { 5 } else { 1 },
            nal_ref_idc: 1,
            first_mb_in_slice: 0,
            slice_type_code: if step == 0 { 2 } else { 0 },
            pic_parameter_set_id: 0,
            frame_num: if step % 2 == 1 { 65535 } else { 0 },
            idr_pic_id: (step == 0).then_some(0),
            pic_order_cnt_lsb: None,
            delta_pic_order_cnt_bottom: Some(i32::MAX),
            delta_pic_order_cnt: vec![i32::MAX, i32::MAX],
            redundant_pic_cnt: None,
            num_ref_idx_active_override: None,
            num_ref_idx_l0_active: 1,
            ref_pic_list_modification_l0: None,
            dec_ref_pic_marking: Some(DecRefPicMarking::SlidingWindow),
            slice_qp_delta: 0,
            deblocking: None,
            slice_data_bit_offset: 0,
        };
        let _ = poc_state.picture_order_count(&sps_poc, &header);
    }

    // 2. A frame_num gap of 65,535 on a 160x90 MB frame (2560x1440 = 5.5 MB per frame) must complete in
    // well under 50 ms by fast-forwarding to the last num_ref_frames steps instead of allocating 65,535 frames (~360 GB).
    let mut dpb = Dpb::new();
    let mut ready = std::collections::VecDeque::new();
    let idr_header = SliceHeader {
        nal_unit_type: 5,
        nal_ref_idc: 1,
        first_mb_in_slice: 0,
        slice_type_code: 2,
        pic_parameter_set_id: 0,
        frame_num: 0,
        idr_pic_id: Some(0),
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
        slice_qp_delta: 0,
        deblocking: None,
        slice_data_bit_offset: 0,
    };
    let (w, h) = (sps_poc.width() as usize, sps_poc.height() as usize);
    let pic = Picture {
        width: w,
        height: h,
        y: vec![0; w * h],
        cb: vec![0; (w / 2) * (h / 2)],
        cr: vec![0; (w / 2) * (h / 2)],
    };
    let frame = wisesip_h264::Frame {
        width: w as u32,
        height: h as u32,
        poc: 0,
        y: vec![0; w * h],
        u: vec![0; (w / 2) * (h / 2)],
        v: vec![0; (w / 2) * (h / 2)],
    };
    dpb.store_picture(&sps_poc, &idr_header, frame, pic, &mut ready)
        .expect("stored");
    let start = Instant::now();
    dpb.fill_frame_num_gap(&sps_poc, 65535, &mut ready)
        .expect("gaps are allowed");
    let elapsed = start.elapsed();
    assert!(
        elapsed.as_millis() < 200,
        "fill_frame_num_gap took {elapsed:?} on a 65535 frame_num gap"
    );
    assert_eq!(dpb.prev_ref_frame_num(), Some(65534));
}

#[test]
fn extreme_motion_vector_differences_do_not_overflow_in_deblocking() {
    use wisesip_h264::deblock::{MbEdgeInfo, boundary_strength};

    let mut p = MbEdgeInfo::intra(0, 26);
    p.intra = false;
    p.ref_id = [0; 16];
    p.mv[0] = [i32::MAX, i32::MIN];
    let mut q = MbEdgeInfo::intra(0, 26);
    q.intra = false;
    q.ref_id = [0; 16];
    q.mv[0] = [i32::MIN, i32::MAX];
    assert_eq!(boundary_strength(&p, 0, &q, 0, true), 1);
}

struct XorShift64(u64);

impl XorShift64 {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn range(&mut self, upper: usize) -> usize {
        (self.next() as usize) % upper.max(1)
    }
}

#[test]
fn one_thousand_seeded_mutations_of_conformance_streams_never_panic_or_hang() {
    use std::time::{Duration, Instant};

    let streams = manifest();
    assert_eq!(streams.len(), 40);
    let loaded: Vec<Vec<Vec<u8>>> = streams
        .iter()
        .map(|s| {
            let bytes = std::fs::read(s.bitstream_path()).expect("bitstream");
            NalIter::new(&bytes)
                .map(|n| n.as_bytes().to_vec())
                .collect()
        })
        .collect();

    let mut rng = XorShift64(0x6432_3634_c0de_f00d);
    let max_per_nal = Duration::from_secs(1);

    for mutation in 0..1000usize {
        let stream_nals = &loaded[mutation % loaded.len()];
        let mut mutated: Vec<Vec<u8>> = stream_nals.iter().take(6).cloned().collect();
        if mutated.is_empty() {
            continue;
        }
        match mutation % 3 {
            // Bit flips in 1..=3 NAL units.
            0 => {
                let flips = 1 + rng.range(3);
                for _ in 0..flips {
                    let idx = rng.range(mutated.len());
                    if !mutated[idx].is_empty() {
                        let byte = rng.range(mutated[idx].len());
                        let bit = 1u8 << (rng.range(8) as u8);
                        mutated[idx][byte] ^= bit;
                    }
                }
            }
            // Truncation of a NAL unit.
            1 => {
                let idx = rng.range(mutated.len());
                let new_len = rng.range(mutated[idx].len());
                mutated[idx].truncate(new_len);
            }
            // Dropped NAL unit (including dropping SPS/PPS, IDR, or reference P slice).
            _ => {
                if mutated.len() > 1 {
                    let idx = rng.range(mutated.len());
                    mutated.remove(idx);
                } else {
                    mutated[0].truncate(1);
                }
            }
        }

        let mut decoder = Decoder::new();
        for nal in &mutated {
            let t0 = Instant::now();
            let _ = decoder.decode_nal(nal);
            let elapsed = t0.elapsed();
            assert!(
                elapsed <= max_per_nal,
                "mutation {mutation}: decode_nal took {elapsed:?} (> 1s)"
            );
            while decoder.next_frame().is_some() {}
        }
        let t0 = Instant::now();
        decoder.flush();
        let elapsed = t0.elapsed();
        assert!(
            elapsed <= max_per_nal,
            "mutation {mutation}: flush took {elapsed:?} (> 1s)"
        );
        while decoder.next_frame().is_some() {}
    }
}

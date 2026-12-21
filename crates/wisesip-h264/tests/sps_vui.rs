//! The VUI of an SPS: only `bitstream_restriction` matters to the decoder, for the number of pictures that
//! may precede another in output order (clause E.1.1).

mod common;

use common::BitWriter;
use wisesip_h264::headers::Sps;

/// What the VUI of the test SPS says.
enum Vui {
    None,
    /// A VUI with every optional part before `bitstream_restriction` present, and no restriction.
    WithoutRestriction,
    /// The same VUI with `bitstream_restriction`: this `max_num_reorder_frames`.
    Reorder(u32),
}

fn sps_with(vui: &Vui) -> Vec<u8> {
    let mut w = BitWriter::new();
    w.bits(66, 8);
    w.bits(0b01_0000, 6);
    w.bits(0, 2);
    w.bits(30, 8);
    w.ue(0); // seq_parameter_set_id
    w.ue(4); // log2_max_frame_num_minus4
    w.ue(0); // pic_order_cnt_type
    w.ue(4); // log2_max_pic_order_cnt_lsb_minus4
    w.ue(1); // max_num_ref_frames
    w.flag(false);
    w.ue(39);
    w.ue(29);
    w.flag(true);
    w.flag(true);
    w.flag(false); // frame_cropping_flag
    if matches!(vui, Vui::None) {
        w.flag(false);
        return w.finish();
    }
    w.flag(true); // vui_parameters_present_flag
    w.flag(true); // aspect_ratio_info_present_flag
    w.bits(255, 8); // Extended_SAR
    w.bits(4, 16);
    w.bits(3, 16);
    w.flag(true); // overscan_info_present_flag
    w.flag(false);
    w.flag(true); // video_signal_type_present_flag
    w.bits(5, 3);
    w.flag(false);
    w.flag(true); // colour_description_present_flag
    w.bits(1, 8);
    w.bits(1, 8);
    w.bits(1, 8);
    w.flag(true); // chroma_loc_info_present_flag
    w.ue(1);
    w.ue(2);
    w.flag(true); // timing_info_present_flag
    w.bits(1001, 32);
    w.bits(60000, 32);
    w.flag(true);
    w.flag(true); // nal_hrd_parameters_present_flag
    w.ue(1); // cpb_cnt_minus1: two CPBs
    w.bits(3, 4);
    w.bits(5, 4);
    for _ in 0..2 {
        w.ue(1000);
        w.ue(2000);
        w.flag(true);
    }
    w.bits(23, 5);
    w.bits(23, 5);
    w.bits(23, 5);
    w.bits(24, 5);
    w.flag(false); // vcl_hrd_parameters_present_flag
    w.flag(false); // low_delay_hrd_flag
    w.flag(true); // pic_struct_present_flag
    match vui {
        Vui::Reorder(n) => {
            w.flag(true); // bitstream_restriction_flag
            w.flag(true);
            w.ue(2);
            w.ue(1);
            w.ue(15);
            w.ue(15);
            w.ue(*n); // max_num_reorder_frames
            w.ue(*n + 1); // max_dec_frame_buffering
        }
        _ => w.flag(false),
    }
    w.finish()
}

#[test]
fn an_sps_without_a_vui_or_a_restriction_does_not_limit_reordering() {
    for vui in [Vui::None, Vui::WithoutRestriction] {
        let sps = Sps::parse(&sps_with(&vui)).expect("the SPS parses");
        assert_eq!(sps.max_num_reorder_frames, None);
    }
}

#[test]
fn the_bitstream_restriction_after_every_other_vui_part_gives_max_num_reorder_frames() {
    for n in [0, 2] {
        let sps = Sps::parse(&sps_with(&Vui::Reorder(n))).expect("the SPS parses");
        assert!(sps.vui_parameters_present);
        assert_eq!(sps.max_num_reorder_frames, Some(n));
    }
}

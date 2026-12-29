//! The Rust structs and constants of `types.rs` agree with what a C compiler makes of the header.

use std::{
    collections::BTreeSet,
    mem::{offset_of, size_of},
    process::Command,
};
use wisesip::types::*;

macro_rules! lines {
    ($out:ident; $( $ty:ident { $($field:ident),* } )* ; $($constant:ident),* $(,)?) => {
        $(
            $out.push(format!("{}.size={}", stringify!($ty), size_of::<$ty>()));
            $( $out.push(format!("{}.{}={}", stringify!($ty), stringify!($field), offset_of!($ty, $field))); )*
        )*
        $( $out.push(format!("{}={}", stringify!($constant), $constant)); )*
    };
}

fn expected() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    lines! { out;
        WsRegistration { struct_size, state, sip_status, expires_s, reason }
        WsCallInfo { struct_size, direction, id, state, video, held, remote_held, answered, end,
            sip_status, reserved, remote, reason, report, sip_call_id }
        WsEvent { struct_size, kind, change, reserved, registration, call, message_id, from,
            display_name, content_type, body, body_len, date, message_status, message_reserved,
            message_reason, safety_number, ice_stream, ice_reserved }
        WsCallbacks { struct_size, reserved, context, on_event, on_audio, on_video }
        WsPhoneConfig { struct_size, transport, user, password, domain, port, reserved,
            playback_rate, outbound_proxy, ca_file, bridge, tone_hz, message_types, e2e_key, e2e_state,
            e2e_state_len, media_encryption, key_exchange, ice, ice_reserved, ice_servers,
            ice_server_count, network_changes, network_reserved }
        WsIceServer { struct_size, kind, host, port, reserved, username, password }
        WsBridgeConfig { struct_size, playback_rate, tone_hz }
        WsBridgeCallbacks { struct_size, reserved, context, on_audio, on_mode }
        WsPicture { struct_size, format, width, height, rotation, reserved, planes, strides }
        WsStats { struct_size, has_video, duration_ms, audio_rtp_sent, audio_rtp_received,
            audio_rtp_lost, video_rtp_sent, video_rtp_received, video_frames_encoded,
            video_frames_decoded, video_keyframes_sent, video_pli_sent, video_pli_received,
            video_bytes_sent }
        ;
        WS_ABI_VERSION,
        WS_OK, WS_ERR_INVALID_ARGUMENT, WS_ERR_STOPPED, WS_ERR_NOT_REGISTERED, WS_ERR_BUSY,
        WS_ERR_NO_SUCH_CALL, WS_ERR_WRONG_STATE, WS_ERR_UNSUPPORTED, WS_ERR_IN_CALLBACK,
        WS_ERR_MERGED, WS_ERR_NOT_MERGED,
        WS_LEG_IDLE, WS_LEG_HELD, WS_LEG_PRIVATE, WS_LEG_MERGED,
        WS_TRANSPORT_UDP, WS_TRANSPORT_TCP, WS_TRANSPORT_TLS,
        WS_MEDIA_ENCRYPTION_OFF, WS_MEDIA_ENCRYPTION_OPTIONAL, WS_MEDIA_ENCRYPTION_REQUIRED,
        WS_KEY_EXCHANGE_SDES, WS_KEY_EXCHANGE_DTLS,
        WS_NETWORK_CHANGES_OFF, WS_NETWORK_CHANGES_ON, WS_ICE_OFF, WS_ICE_ON, WS_ICE_RELAY_ONLY,
        WS_ICE_SERVER_STUN, WS_ICE_SERVER_TURN_UDP, WS_ICE_SERVER_TURN_TCP, WS_ICE_SERVER_TURN_TLS,
        WS_STREAM_AUDIO, WS_STREAM_VIDEO,
        WS_REG_REGISTERING, WS_REG_REGISTERED, WS_REG_FAILED, WS_REG_LOST, WS_REG_STOPPED,
        WS_OUTGOING, WS_INCOMING,
        WS_CALL_CALLING, WS_CALL_RINGING, WS_CALL_INCOMING, WS_CALL_ACTIVE, WS_CALL_ENDED,
        WS_END_LOCAL_HANGUP, WS_END_REMOTE_HANGUP, WS_END_DECLINED, WS_END_BUSY, WS_END_NOT_FOUND,
        WS_END_REJECTED, WS_END_NO_ANSWER, WS_END_CANCELLED, WS_END_MISSED, WS_END_LOCAL_DECLINED,
        WS_END_NETWORK, WS_END_MEDIA, WS_END_INVALID_TARGET, WS_END_MEDIA_TIMEOUT,
        WS_END_SESSION_EXPIRED, WS_END_NO_ACK, WS_END_REGISTRATION_LOST, WS_END_PHONE_STOPPED,
        WS_EVENT_REGISTRATION, WS_EVENT_CALL, WS_EVENT_STOPPED, WS_EVENT_MESSAGE_SENT,
        WS_EVENT_MESSAGE_FAILED, WS_EVENT_MESSAGE_RECEIVED,
        WS_EVENT_E2E_TEXT, WS_EVENT_E2E_SENT, WS_EVENT_E2E_DELIVERED, WS_EVENT_E2E_FAILED,
        WS_EVENT_E2E_TRUSTED, WS_EVENT_E2E_KEY_CHANGED, WS_EVENT_E2E_UNDECRYPTABLE,
        WS_EVENT_E2E_STATE_CHANGED,
        WS_CHANGE_CREATED, WS_CHANGE_RINGING, WS_CHANGE_ANSWERED, WS_CHANGE_HELD,
        WS_CHANGE_RESUMED, WS_CHANGE_REMOTE_HELD, WS_CHANGE_REMOTE_RESUMED,
        WS_CHANGE_HOLD_FAILED, WS_CHANGE_ENDED, WS_CHANGE_ICE_INTERRUPTED, WS_CHANGE_ICE_FAILED,
        WS_CHANGE_ICE_RESTORED,
        WS_PIXEL_I420, WS_PIXEL_NV12, WS_PIXEL_NV21, WS_PIXEL_BGRA, WS_PIXEL_RGBA,
    }
    out
}

#[test]
fn every_struct_field_and_constant_of_the_header_matches_the_rust_types() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    // On Windows a .sh file cannot be started as a program: the workflow makes target/abi-layout.txt with the
    // runner's C compiler (MSVC) before the tests, and this test reads it.
    if cfg!(windows) {
        assert!(
            std::path::Path::new(&format!("{root}/target/abi-layout.txt")).is_file(),
            "target/abi-layout.txt is made by the workflow before this test"
        );
    } else {
        let status = Command::new(format!("{root}/scripts/abi-layout.sh"))
            .current_dir(root)
            .status()
            .expect("scripts/abi-layout.sh runs");
        assert!(status.success(), "scripts/abi-layout.sh failed: {status}");
    }

    let text = std::fs::read_to_string(format!("{root}/target/abi-layout.txt")).unwrap();
    let from_c: Vec<&str> = text.lines().collect();
    let mut sorted = from_c.clone();
    sorted.sort_unstable();
    assert_eq!(
        from_c, sorted,
        "the C program prints its lines sorted by name"
    );

    let rust = expected();
    let c_set: BTreeSet<&str> = from_c.iter().copied().collect();
    let rust_set: BTreeSet<&str> = rust.iter().map(String::as_str).collect();
    assert_eq!(c_set.len(), from_c.len(), "no line is printed twice by C");
    assert_eq!(
        rust_set.len(),
        rust.len(),
        "no line is listed twice by Rust"
    );
    let only_c: Vec<_> = c_set.difference(&rust_set).collect();
    let only_rust: Vec<_> = rust_set.difference(&c_set).collect();
    assert!(
        only_c.is_empty() && only_rust.is_empty(),
        "only in C: {only_c:?}; only in Rust: {only_rust:?}"
    );
}

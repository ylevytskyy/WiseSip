//! The structs and constants of `include/wisesip.h`, field for field. `tests/layout.rs` compares them
//! with what a C compiler makes of the header.

use std::ffi::{c_char, c_void};

pub const WS_ABI_VERSION: u32 = 2;

pub type WsCallId = u64;
pub type WsStatus = i32;

pub use crate::phone::WsPhone;

pub use crate::frame::WsFrame;

/// The audio hub of several phones (the functions are in bridge.rs).
pub enum WsBridge {}

pub const WS_OK: i32 = 0;
pub const WS_ERR_INVALID_ARGUMENT: i32 = 1;
pub const WS_ERR_STOPPED: i32 = 2;
pub const WS_ERR_NOT_REGISTERED: i32 = 3;
pub const WS_ERR_BUSY: i32 = 4;
pub const WS_ERR_NO_SUCH_CALL: i32 = 5;
pub const WS_ERR_WRONG_STATE: i32 = 6;
pub const WS_ERR_UNSUPPORTED: i32 = 7;
pub const WS_ERR_IN_CALLBACK: i32 = 8;
pub const WS_ERR_MERGED: i32 = 9;
pub const WS_ERR_NOT_MERGED: i32 = 10;
pub const WS_LEG_IDLE: i32 = 0;
pub const WS_LEG_HELD: i32 = 1;
pub const WS_LEG_PRIVATE: i32 = 2;
pub const WS_LEG_MERGED: i32 = 3;
pub const WS_TRANSPORT_UDP: i32 = 0;
pub const WS_TRANSPORT_TCP: i32 = 1;
pub const WS_TRANSPORT_TLS: i32 = 2;
pub const WS_MEDIA_ENCRYPTION_OFF: i32 = 0;
pub const WS_MEDIA_ENCRYPTION_OPTIONAL: i32 = 1;
pub const WS_MEDIA_ENCRYPTION_REQUIRED: i32 = 2;
pub const WS_KEY_EXCHANGE_SDES: i32 = 0;
pub const WS_KEY_EXCHANGE_DTLS: i32 = 1;
pub const WS_NETWORK_CHANGES_OFF: i32 = 0;
pub const WS_NETWORK_CHANGES_ON: i32 = 1;

pub const WS_ICE_OFF: i32 = 0;
pub const WS_ICE_ON: i32 = 1;
pub const WS_ICE_RELAY_ONLY: i32 = 2;
pub const WS_ICE_SERVER_STUN: i32 = 1;
pub const WS_ICE_SERVER_TURN_UDP: i32 = 2;
pub const WS_ICE_SERVER_TURN_TCP: i32 = 3;
pub const WS_ICE_SERVER_TURN_TLS: i32 = 4;
pub const WS_REG_REGISTERING: i32 = 1;
pub const WS_REG_REGISTERED: i32 = 2;
pub const WS_REG_FAILED: i32 = 3;
pub const WS_REG_LOST: i32 = 4;
pub const WS_REG_STOPPED: i32 = 5;
pub const WS_OUTGOING: i32 = 1;
pub const WS_INCOMING: i32 = 2;
pub const WS_CALL_CALLING: i32 = 1;
pub const WS_CALL_RINGING: i32 = 2;
pub const WS_CALL_INCOMING: i32 = 3;
pub const WS_CALL_ACTIVE: i32 = 4;
pub const WS_CALL_ENDED: i32 = 5;
pub const WS_END_LOCAL_HANGUP: i32 = 1;
pub const WS_END_REMOTE_HANGUP: i32 = 2;
pub const WS_END_DECLINED: i32 = 3;
pub const WS_END_BUSY: i32 = 4;
pub const WS_END_NOT_FOUND: i32 = 5;
pub const WS_END_REJECTED: i32 = 6;
pub const WS_END_NO_ANSWER: i32 = 7;
pub const WS_END_CANCELLED: i32 = 8;
pub const WS_END_MISSED: i32 = 9;
pub const WS_END_LOCAL_DECLINED: i32 = 10;
pub const WS_END_NETWORK: i32 = 11;
pub const WS_END_MEDIA: i32 = 12;
pub const WS_END_INVALID_TARGET: i32 = 13;
pub const WS_END_MEDIA_TIMEOUT: i32 = 14;
pub const WS_END_SESSION_EXPIRED: i32 = 15;
pub const WS_END_NO_ACK: i32 = 16;
pub const WS_END_REGISTRATION_LOST: i32 = 17;
pub const WS_END_PHONE_STOPPED: i32 = 18;
pub const WS_EVENT_REGISTRATION: i32 = 1;
pub const WS_EVENT_CALL: i32 = 2;
pub const WS_EVENT_STOPPED: i32 = 3;
pub const WS_EVENT_MESSAGE_SENT: i32 = 4;
pub const WS_EVENT_MESSAGE_FAILED: i32 = 5;
pub const WS_EVENT_MESSAGE_RECEIVED: i32 = 6;
pub const WS_EVENT_E2E_TEXT: i32 = 7;
pub const WS_EVENT_E2E_SENT: i32 = 8;
pub const WS_EVENT_E2E_DELIVERED: i32 = 9;
pub const WS_EVENT_E2E_FAILED: i32 = 10;
pub const WS_EVENT_E2E_TRUSTED: i32 = 11;
pub const WS_EVENT_E2E_KEY_CHANGED: i32 = 12;
pub const WS_EVENT_E2E_UNDECRYPTABLE: i32 = 13;
pub const WS_EVENT_E2E_STATE_CHANGED: i32 = 14;
pub const WS_CHANGE_CREATED: i32 = 1;
pub const WS_CHANGE_RINGING: i32 = 2;
pub const WS_CHANGE_ANSWERED: i32 = 3;
pub const WS_CHANGE_HELD: i32 = 4;
pub const WS_CHANGE_RESUMED: i32 = 5;
pub const WS_CHANGE_REMOTE_HELD: i32 = 6;
pub const WS_CHANGE_REMOTE_RESUMED: i32 = 7;
pub const WS_CHANGE_HOLD_FAILED: i32 = 8;
pub const WS_CHANGE_ENDED: i32 = 9;
pub const WS_CHANGE_ICE_INTERRUPTED: i32 = 10;
pub const WS_CHANGE_ICE_FAILED: i32 = 11;
pub const WS_CHANGE_ICE_RESTORED: i32 = 12;
pub const WS_STREAM_AUDIO: i32 = 1;
pub const WS_STREAM_VIDEO: i32 = 2;
pub const WS_PIXEL_I420: i32 = 1;
pub const WS_PIXEL_NV12: i32 = 2;
pub const WS_PIXEL_NV21: i32 = 3;
pub const WS_PIXEL_BGRA: i32 = 4;
pub const WS_PIXEL_RGBA: i32 = 5;

#[repr(C)]
pub struct WsRegistration {
    pub struct_size: u32,
    pub state: i32,
    pub sip_status: i32,
    pub expires_s: u32,
    pub reason: *const c_char,
}

#[repr(C)]
pub struct WsCallInfo {
    pub struct_size: u32,
    pub direction: i32,
    pub id: WsCallId,
    pub state: i32,
    pub video: i32,
    pub held: i32,
    pub remote_held: i32,
    pub answered: i32,
    pub end: i32,
    pub sip_status: i32,
    pub reserved: i32,
    pub remote: *const c_char,
    pub reason: *const c_char,
    pub report: *const c_char,
    pub sip_call_id: *const c_char,
}

#[repr(C)]
pub struct WsEvent {
    pub struct_size: u32,
    pub kind: i32,
    pub change: i32,
    pub reserved: i32,
    pub registration: *const WsRegistration,
    pub call: *const WsCallInfo,
    // Appended for messages; zero or NULL for the other kinds. The pointers are valid for the
    // duration of the callback only.
    pub message_id: u64,
    pub from: *const c_char,
    pub display_name: *const c_char,
    pub content_type: *const c_char,
    pub body: *const u8,
    pub body_len: usize,
    pub date: *const c_char,
    pub message_status: i32,
    pub message_reserved: i32,
    pub message_reason: *const c_char,
    // Appended for end-to-end text: the safety number of E2E_TRUSTED and E2E_KEY_CHANGED.
    pub safety_number: *const c_char,
    // Appended for ICE: the stream of the WS_CHANGE_ICE_* changes; 0 for the others.
    pub ice_stream: i32,
    pub ice_reserved: i32,
}

#[repr(C)]
pub struct WsCallbacks {
    pub struct_size: u32,
    pub reserved: u32,
    pub context: *mut c_void,
    pub on_event: Option<unsafe extern "C" fn(context: *mut c_void, event: *const WsEvent)>,
    pub on_audio: Option<
        unsafe extern "C" fn(
            context: *mut c_void,
            call: WsCallId,
            samples: *const i16,
            count: usize,
            sample_rate: u32,
        ),
    >,
    pub on_video:
        Option<unsafe extern "C" fn(context: *mut c_void, call: WsCallId, frame: *const WsFrame)>,
}

#[repr(C)]
pub struct WsIceServer {
    pub struct_size: u32,
    pub kind: i32,
    pub host: *const c_char,
    pub port: u16,
    pub reserved: u16,
    pub username: *const c_char,
    pub password: *const c_char,
}

#[repr(C)]
pub struct WsPhoneConfig {
    pub struct_size: u32,
    pub transport: i32,
    pub user: *const c_char,
    pub password: *const c_char,
    pub domain: *const c_char,
    pub port: u16,
    pub reserved: u16,
    pub playback_rate: u32,
    pub outbound_proxy: *const c_char,
    pub ca_file: *const c_char,
    pub bridge: *mut WsBridge,
    pub tone_hz: u32,
    pub message_types: *const c_char,
    // Appended for end-to-end text: a NULL key is no E2E.
    pub e2e_key: *const u8,
    pub e2e_state: *const u8,
    pub e2e_state_len: usize,
    pub media_encryption: i32,
    pub key_exchange: i32,
    // Appended for ICE: off, with no servers.
    pub ice: i32,
    pub ice_reserved: i32,
    pub ice_servers: *const *const WsIceServer,
    pub ice_server_count: usize,
    // Appended for a device that changes its network: off.
    pub network_changes: i32,
    pub network_reserved: i32,
}

#[repr(C)]
pub struct WsBridgeConfig {
    pub struct_size: u32,
    pub playback_rate: u32,
    pub tone_hz: u32,
}

#[repr(C)]
pub struct WsBridgeCallbacks {
    pub struct_size: u32,
    pub reserved: u32,
    pub context: *mut c_void,
    pub on_audio: Option<
        unsafe extern "C" fn(
            context: *mut c_void,
            samples: *const i16,
            count: usize,
            sample_rate: u32,
        ),
    >,
    pub on_mode: Option<unsafe extern "C" fn(context: *mut c_void, phone: *mut WsPhone, mode: i32)>,
}

#[repr(C)]
pub struct WsPicture {
    pub struct_size: u32,
    pub format: i32,
    pub width: u32,
    pub height: u32,
    pub rotation: i32,
    pub reserved: i32,
    pub planes: [*const u8; 3],
    pub strides: [usize; 3],
}

#[repr(C)]
pub struct WsStats {
    pub struct_size: u32,
    pub has_video: i32,
    pub duration_ms: u64,
    pub audio_rtp_sent: u64,
    pub audio_rtp_received: u64,
    pub audio_rtp_lost: u64,
    pub video_rtp_sent: u64,
    pub video_rtp_received: u64,
    pub video_frames_encoded: u64,
    pub video_frames_decoded: u64,
    pub video_keyframes_sent: u64,
    pub video_pli_sent: u64,
    pub video_pli_received: u64,
    pub video_bytes_sent: u64,
}

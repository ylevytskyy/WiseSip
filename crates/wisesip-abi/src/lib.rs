//! The C ABI version 2 of the WiseSip Core, declared in `include/wisesip.h`.
#![allow(clippy::missing_safety_doc)]

mod bridge;
mod callbacks;
mod e2e;
mod encryption;
mod event;
mod frame;
mod ice;
mod media;
mod phone;
pub mod types;

#[doc(hidden)]
pub use bridge::microphone_queued;
pub use bridge::{
    ws_bridge_focus, ws_bridge_focus_call, ws_bridge_hold, ws_bridge_hold_call, ws_bridge_merge,
    ws_bridge_merge_calls, ws_bridge_push_audio, ws_bridge_split, ws_bridge_split_call,
    ws_bridge_start, ws_bridge_stop,
};
pub use callbacks::ws_callbacks_close;
pub use e2e::{
    ws_e2e_accept_identity, ws_e2e_export, ws_e2e_reject_identity, ws_e2e_safety_number,
    ws_e2e_send_text,
};
pub use frame::{
    ws_frame_copy, ws_frame_height, ws_frame_plane, ws_frame_release, ws_frame_retain,
    ws_frame_width,
};
pub use media::{ws_call_stats, ws_phone_push_audio, ws_phone_push_video};
pub use phone::{
    ws_call_answer, ws_call_decline, ws_call_hang_up, ws_call_hold, ws_call_resume,
    ws_call_send_dtmf, ws_phone_dial, ws_phone_network_changed, ws_phone_send_message,
    ws_phone_set_camera_enabled, ws_phone_set_ice_servers, ws_phone_set_inputs, ws_phone_set_muted,
    ws_phone_start, ws_phone_stop,
};

use callbacks::GATE;
use std::{cell::Cell, ffi::c_char};

thread_local! {
    /// Whether this thread is inside a callback of the caller's.
    static IN_CALLBACK: Cell<bool> = const { Cell::new(false) };
}

/// Whether the calling thread is inside a callback of the caller's.
pub(crate) fn in_callback() -> bool {
    IN_CALLBACK.with(Cell::get)
}

/// Run a callback of the caller's: the one place that marks the thread as inside one, and the
/// one place the gate of `ws_callbacks_close` is in front of.
pub(crate) fn callback(call: impl FnOnce()) {
    GATE.run(|| {
        IN_CALLBACK.with(|flag| flag.set(true));
        call();
        IN_CALLBACK.with(|flag| flag.set(false));
    });
}

/// The version of the header this library was built from: `WS_ABI_VERSION`.
const ABI_VERSION: u32 = 2;

/// The sentence of each status, indexed by its number (`WS_OK` to `WS_ERR_NOT_MERGED`).
const STATUS_TEXT: [&[u8]; 11] = [
    b"ok\0",
    b"an argument is NULL, not UTF-8, too small or out of range\0",
    b"the phone has stopped\0",
    b"the phone is not registered yet\0",
    b"the phone already has a call\0",
    b"no live call has this id\0",
    b"the call is not in a state that allows this\0",
    b"the format, rate or size is not supported\0",
    b"not allowed inside a callback\0",
    b"the phone is merged: split it first\0",
    b"the phone is not merged, or fewer than two phones have a call\0",
];
const UNKNOWN_STATUS: &[u8] = b"unknown status\0";

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_abi_version() -> u32 {
    ABI_VERSION
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_status_text(status: i32) -> *const c_char {
    let text = usize::try_from(status)
        .ok()
        .and_then(|index| STATUS_TEXT.get(index))
        .copied()
        .unwrap_or(UNKNOWN_STATUS);
    text.as_ptr().cast()
}

//! End-to-end text behind the C functions of `include/wisesip.h`: the engine's events as
//! `WsEvent`s, and the functions `ws_e2e_*` on a phone that was started with a key.

use crate::{
    event::RegistrationReason,
    in_callback,
    phone::{WsPhone, locked},
    types::*,
};
use std::{
    ffi::{CString, c_char},
    ptr,
    sync::{Arc, Mutex, mpsc},
};
use wisesip_core::{
    E2E_PENDING_MAX, E2eError, E2eEvent, IdentityKey, PhoneState, RegistrationState, SecureEvent,
    SecurePhone, peer::registrar_peer,
};

/// What the phone's events thread is handed: an event, or the engine's state with the channel
/// the engine waits on until the callback that tells the state has returned.
pub(crate) enum Delivery {
    Event(SecureEvent),
    State {
        blob: Vec<u8>,
        done: mpsc::Sender<()>,
    },
}

/// The engine's `save` asking for its state to be told to the app.
pub(crate) struct SaveRequest {
    pub(crate) blob: Vec<u8>,
    pub(crate) done: mpsc::Sender<()>,
}

/// What a phone started with a key keeps for the `ws_e2e_*` functions.
pub(crate) struct E2eShared {
    /// The app's key of the start: the exported state is sealed with it.
    pub(crate) key: [u8; 32],
    /// The account's domain, which a bare user gets.
    pub(crate) domain: String,
    /// The running engine's phone; `None` before the phone is up and after it has stopped.
    pub(crate) secure: Mutex<Option<Arc<SecurePhone>>>,
    /// The identities that await a decision, by (peer, safety number without spaces): told by a
    /// `KeyChanged` event before the app is.
    /// At most the Core's `E2E_PENDING_MAX` for a peer, the oldest first; one more drops the oldest.
    pending: Mutex<Vec<(String, String, IdentityKey)>>,
}

fn digits(safety_number: &str) -> String {
    safety_number.split_whitespace().collect()
}

impl E2eShared {
    pub(crate) fn new(key: [u8; 32], domain: String) -> Self {
        Self {
            key,
            domain,
            secure: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
        }
    }

    /// Note what an event of the engine tells, before the app is told.
    pub(crate) fn note(&self, event: &E2eEvent) {
        if let E2eEvent::KeyChanged {
            peer,
            identity,
            safety_number,
        } = event
        {
            let digits = digits(safety_number);
            let mut pending = locked(&self.pending);
            pending.retain(|(p, d, _)| !(p == peer && *d == digits));
            pending.push((peer.clone(), digits, *identity));
            let mut of_peer = pending.iter().filter(|(p, ..)| p == peer).count();
            while of_peer > E2E_PENDING_MAX {
                if let Some(oldest) = pending.iter().position(|(p, ..)| p == peer) {
                    pending.remove(oldest);
                }
                of_peer -= 1;
            }
        }
    }

    /// The identity `safety_number` names among those of `peer` that await a decision.
    fn pending_identity(&self, peer: &str, safety_number: &str) -> Option<IdentityKey> {
        let digits = digits(safety_number);
        locked(&self.pending)
            .iter()
            .find(|(p, d, _)| p == peer && *d == digits)
            .map(|(.., identity)| *identity)
    }

    fn spend_pending(&self, peer: &str, safety_number: &str) {
        let digits = digits(safety_number);
        locked(&self.pending).retain(|(p, d, _)| !(p == peer && *d == digits));
    }
}

/// A C string that cannot end early: a NUL in text from the wire becomes `?`.
fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "?")).unwrap_or_default()
}

/// Turn an event of the engine into the `WsEvent` it makes and hand it to `send`, which is the
/// only place the strings it points to are alive. `state_blob` is the body of `StateChanged`.
pub(crate) fn deliver(
    state: &PhoneState,
    event: &E2eEvent,
    state_blob: &[u8],
    send: impl FnOnce(&WsEvent),
) {
    let (mut kind, mut message_id, mut message_status) = (WS_EVENT_E2E_STATE_CHANGED, 0, 0);
    let (mut from, mut reason, mut safety_number) = (None, None, None);
    let mut body: &[u8] = &[];
    match event {
        E2eEvent::TextReceived {
            from: peer,
            message,
            text,
        } => {
            kind = WS_EVENT_E2E_TEXT;
            message_id = message.0;
            from = Some(c_string(peer));
            body = text.as_bytes();
        }
        E2eEvent::Sent { message, status } => {
            kind = WS_EVENT_E2E_SENT;
            message_id = message.0;
            message_status = i32::from(*status);
        }
        E2eEvent::Delivered { message } => {
            kind = WS_EVENT_E2E_DELIVERED;
            message_id = message.0;
        }
        E2eEvent::Failed {
            message,
            reason: why,
        } => {
            kind = WS_EVENT_E2E_FAILED;
            message_id = message.0;
            reason = Some(c_string(why));
        }
        E2eEvent::PeerTrusted {
            peer,
            safety_number: number,
            ..
        } => {
            kind = WS_EVENT_E2E_TRUSTED;
            from = Some(c_string(peer));
            safety_number = Some(c_string(number));
        }
        E2eEvent::KeyChanged {
            peer,
            safety_number: number,
            ..
        } => {
            kind = WS_EVENT_E2E_KEY_CHANGED;
            from = Some(c_string(peer));
            safety_number = Some(c_string(number));
        }
        E2eEvent::Undecryptable { from: peer } => {
            kind = WS_EVENT_E2E_UNDECRYPTABLE;
            from = Some(c_string(peer));
        }
        E2eEvent::StateChanged => body = state_blob,
    }
    let registration_reason = RegistrationReason::of(state);
    let registration = registration_reason.registration();
    let pointer = |text: &Option<CString>| text.as_ref().map_or(ptr::null(), |t| t.as_ptr());
    send(&WsEvent {
        struct_size: size_of::<WsEvent>() as u32,
        kind,
        change: 0,
        reserved: 0,
        registration: &registration,
        call: ptr::null(),
        message_id,
        from: pointer(&from),
        display_name: ptr::null(),
        content_type: ptr::null(),
        body: if body.is_empty() {
            ptr::null()
        } else {
            body.as_ptr()
        },
        body_len: body.len(),
        date: ptr::null(),
        message_status,
        message_reserved: 0,
        message_reason: pointer(&reason),
        safety_number: pointer(&safety_number),
        ice_stream: 0,
        ice_reserved: 0,
    });
}

/// Where the phone's registration stands, for the E2E functions.
enum Registration {
    /// It has not succeeded (yet): registering, or refused.
    Never,
    /// The phone has stopped.
    Gone,
    /// It has succeeded (and may have been lost since: the texts then fail with their own reason).
    Done,
}

fn registration(phone: &WsPhone) -> Registration {
    let Some(handle) = phone.running() else {
        return if phone.is_starting() {
            Registration::Never
        } else {
            Registration::Gone
        };
    };
    match handle.state().registration {
        RegistrationState::Registered { .. } | RegistrationState::Lost { .. } => Registration::Done,
        RegistrationState::Registering | RegistrationState::Failed { .. } => Registration::Never,
        RegistrationState::Stopped => Registration::Gone,
    }
}

/// The phone's E2E, and its running engine, for `work`; else the status that says why not.
unsafe fn with_secure(
    phone_ptr: *mut WsPhone,
    work: impl FnOnce(&E2eShared, &SecurePhone) -> WsStatus,
) -> WsStatus {
    // The engine may be waiting for this thread's callback (a StateChanged event): a function
    // that needs the engine would wait for it for ever.
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    let Some(phone) = (unsafe { phone_ptr.as_ref() }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    let Some(shared) = phone.e2e() else {
        return WS_ERR_WRONG_STATE;
    };
    let secure = locked(&shared.secure).clone();
    match secure {
        Some(secure) => match registration(phone) {
            Registration::Never => WS_ERR_NOT_REGISTERED,
            Registration::Gone => WS_ERR_STOPPED,
            Registration::Done => work(shared, &secure),
        },
        None if phone.is_starting() => WS_ERR_NOT_REGISTERED,
        None => WS_ERR_STOPPED,
    }
}

unsafe fn text(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    unsafe { std::ffi::CStr::from_ptr(pointer) }
        .to_str()
        .ok()
        .map(str::to_string)
}

fn status_of(error: E2eError) -> WsStatus {
    match error {
        E2eError::KeyChangePending => WS_ERR_WRONG_STATE,
        _ => WS_ERR_INVALID_ARGUMENT,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_e2e_send_text(
    phone: *mut WsPhone,
    to: *const c_char,
    utf8: *const c_char,
    out_id: *mut u64,
) -> WsStatus {
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    if out_id.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    unsafe { *out_id = 0 };
    let (Some(to), Some(utf8)) = (unsafe { (text(to), text(utf8)) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    unsafe {
        with_secure(phone, |_, secure| match secure.send_text(&to, &utf8) {
            Ok(id) => {
                *out_id = id.0;
                WS_OK
            }
            Err(error) => status_of(error),
        })
    }
}

/// Accept or reject the identity `safety_number` names among those that await a decision.
unsafe fn decide(
    phone: *mut WsPhone,
    peer: *const c_char,
    safety_number: *const c_char,
    accept: bool,
) -> WsStatus {
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    let (Some(peer), Some(number)) = (unsafe { (text(peer), text(safety_number)) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    unsafe {
        with_secure(phone, |shared, secure| {
            let Ok(peer) = registrar_peer(&peer, &shared.domain) else {
                return WS_ERR_INVALID_ARGUMENT;
            };
            let Some(identity) = shared.pending_identity(&peer, &number) else {
                return WS_ERR_INVALID_ARGUMENT;
            };
            let result = if accept {
                secure.accept_identity(&peer, &identity)
            } else {
                secure.reject_identity(&peer, &identity)
            };
            // Decided, or no longer waiting: either way the note is spent.
            shared.spend_pending(&peer, &number);
            result.map_or_else(status_of, |()| WS_OK)
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_e2e_accept_identity(
    phone: *mut WsPhone,
    peer: *const c_char,
    safety_number: *const c_char,
) -> WsStatus {
    unsafe { decide(phone, peer, safety_number, true) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_e2e_reject_identity(
    phone: *mut WsPhone,
    peer: *const c_char,
    safety_number: *const c_char,
) -> WsStatus {
    unsafe { decide(phone, peer, safety_number, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_e2e_safety_number(
    phone: *mut WsPhone,
    peer: *const c_char,
    out: *mut c_char,
    out_len: usize,
) -> WsStatus {
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    let Some(peer) = (unsafe { text(peer) }) else {
        return WS_ERR_INVALID_ARGUMENT;
    };
    if out.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    unsafe {
        with_secure(phone, |_, secure| {
            let Some(number) = secure.safety_number(&peer) else {
                return WS_ERR_INVALID_ARGUMENT;
            };
            if number.len() + 1 > out_len {
                return WS_ERR_INVALID_ARGUMENT;
            }
            ptr::copy_nonoverlapping(number.as_ptr().cast::<c_char>(), out, number.len());
            *out.add(number.len()) = 0;
            WS_OK
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ws_e2e_export(
    phone: *mut WsPhone,
    out: *mut u8,
    inout_len: *mut usize,
) -> WsStatus {
    if in_callback() {
        return WS_ERR_IN_CALLBACK;
    }
    if inout_len.is_null() {
        return WS_ERR_INVALID_ARGUMENT;
    }
    unsafe {
        with_secure(phone, |shared, secure| {
            let blob = secure.export(&shared.key);
            let room = *inout_len;
            *inout_len = blob.len();
            if out.is_null() || room < blob.len() {
                return WS_ERR_INVALID_ARGUMENT;
            }
            ptr::copy_nonoverlapping(blob.as_ptr(), out, blob.len());
            WS_OK
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key_changed(peer: &str, n: u8) -> E2eEvent {
        E2eEvent::KeyChanged {
            peer: peer.to_string(),
            identity: IdentityKey([n; 32]),
            safety_number: format!("{n:05} {n:05}"),
        }
    }

    fn waiting(shared: &E2eShared, peer: &str) -> Vec<u8> {
        (0..40)
            .filter(|n| {
                shared
                    .pending_identity(peer, &format!("{n:05} {n:05}"))
                    .is_some()
            })
            .collect()
    }

    #[test]
    fn the_identities_that_await_a_decision_are_at_most_the_cores_cap_a_peer_and_the_oldest_goes() {
        let cap = E2E_PENDING_MAX as u8;
        let shared = E2eShared::new([0; 32], "example.org".into());
        for n in 0..cap + 4 {
            shared.note(&key_changed("a@example.org", n));
        }
        shared.note(&key_changed("b@example.org", 30));

        assert_eq!(
            waiting(&shared, "a@example.org"),
            (4..cap + 4).collect::<Vec<u8>>()
        );
        assert_eq!(
            waiting(&shared, "b@example.org"),
            [30],
            "another peer's list is its own"
        );
    }

    #[test]
    fn the_same_identity_told_again_is_kept_once_and_counts_as_the_newest() {
        let cap = E2E_PENDING_MAX as u8;
        let shared = E2eShared::new([0; 32], "example.org".into());
        for n in 0..cap {
            shared.note(&key_changed("a@example.org", n));
        }
        shared.note(&key_changed("a@example.org", 0));
        shared.note(&key_changed("a@example.org", cap));

        let mut want: Vec<u8> = vec![0];
        want.extend(2..=cap);
        assert_eq!(waiting(&shared, "a@example.org"), want);
    }
}

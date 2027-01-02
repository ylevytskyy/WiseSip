//! From an event of the Core's phone to the `WsEvent` of the header.
//!
//! The events thread keeps a [`PhoneState`] of its own. For each event it reads the call the
//! event names as it was before, applies the event, and reads the call as it is after: an ended
//! call is gone from the state afterwards, so its direction, remote and `answered` come from
//! before.

use crate::types::*;
use std::{ffi::CString, ptr};
use wisesip_core::{
    CallDirection, CallEnd, CallId, CallInfo, CallState, IceStream, PhoneEvent, PhoneState,
    RegistrationState,
};

/// A C string that cannot end early: a NUL in text from the wire becomes `?`.
fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "?")).unwrap_or_default()
}

fn call_of(event: &PhoneEvent) -> Option<CallId> {
    match event {
        PhoneEvent::Calling { call, .. }
        | PhoneEvent::Ringing { call }
        | PhoneEvent::Incoming { call, .. }
        | PhoneEvent::Answered { call, .. }
        | PhoneEvent::Held { call }
        | PhoneEvent::Resumed { call }
        | PhoneEvent::RemoteHold { call }
        | PhoneEvent::RemoteResume { call }
        | PhoneEvent::HoldFailed { call, .. }
        | PhoneEvent::IceInterrupted { call, .. }
        | PhoneEvent::IceFailed { call, .. }
        | PhoneEvent::IceRestored { call, .. }
        | PhoneEvent::Ended { call, .. } => Some(*call),
        PhoneEvent::Registered { .. }
        | PhoneEvent::RegistrationFailed { .. }
        | PhoneEvent::RegistrationLost { .. }
        | PhoneEvent::MessageReceived { .. }
        | PhoneEvent::MessageSent { .. }
        | PhoneEvent::MessageFailed { .. }
        | PhoneEvent::Stopped => None,
    }
}

fn end_number(end: CallEnd) -> i32 {
    match end {
        CallEnd::LocalHangup => WS_END_LOCAL_HANGUP,
        CallEnd::RemoteHangup => WS_END_REMOTE_HANGUP,
        CallEnd::Declined => WS_END_DECLINED,
        CallEnd::Busy => WS_END_BUSY,
        CallEnd::NotFound => WS_END_NOT_FOUND,
        CallEnd::Rejected => WS_END_REJECTED,
        CallEnd::NoAnswer => WS_END_NO_ANSWER,
        CallEnd::Cancelled => WS_END_CANCELLED,
        CallEnd::Missed => WS_END_MISSED,
        CallEnd::LocalDeclined => WS_END_LOCAL_DECLINED,
        CallEnd::Network => WS_END_NETWORK,
        CallEnd::Media => WS_END_MEDIA,
        CallEnd::InvalidTarget => WS_END_INVALID_TARGET,
        CallEnd::MediaTimeout => WS_END_MEDIA_TIMEOUT,
        CallEnd::SessionExpired => WS_END_SESSION_EXPIRED,
        CallEnd::NoAck => WS_END_NO_ACK,
        CallEnd::RegistrationLost => WS_END_REGISTRATION_LOST,
        CallEnd::PhoneStopped => WS_END_PHONE_STOPPED,
    }
}

fn state_number(state: CallState) -> i32 {
    match state {
        CallState::Calling => WS_CALL_CALLING,
        CallState::Ringing => WS_CALL_RINGING,
        CallState::Incoming => WS_CALL_INCOMING,
        CallState::Active => WS_CALL_ACTIVE,
    }
}

/// Planted fault: the Core does not report that the far end rings.
fn call_state_is_told() -> bool {
    false
}

/// What a call event adds to the call as the state has it.
struct Detail {
    state: i32,
    end: i32,
    sip_status: i32,
    reason: String,
    report: String,
}

/// The change an event reports, and the call it reports it on, or `None` when the event tells
/// nothing the caller does not know (a repeat, or a call that was never told).
fn call_change(
    event: &PhoneEvent,
    before: Option<&CallInfo>,
    after: Option<&CallInfo>,
) -> Option<(i32, CallInfo, Detail)> {
    let live = |change: i32| {
        let call = after?;
        let detail = Detail {
            state: state_number(call.state),
            end: 0,
            sip_status: 0,
            reason: String::new(),
            report: String::new(),
        };
        Some((change, call.clone(), detail))
    };
    match event {
        PhoneEvent::Calling { .. } | PhoneEvent::Incoming { .. } => match before {
            None => live(WS_CHANGE_CREATED),
            Some(_) => None,
        },
        _ if before.is_none() => None,
        PhoneEvent::Ringing { .. } => {
            let ringing = after.is_some_and(|c| c.state == CallState::Ringing);
            let was_calling = before.is_some_and(|c| c.state == CallState::Calling);
            if ringing && was_calling && call_state_is_told() {
                live(WS_CHANGE_RINGING)
            } else {
                None
            }
        }
        PhoneEvent::Answered { .. } => live(WS_CHANGE_ANSWERED),
        PhoneEvent::Held { .. } => live(WS_CHANGE_HELD),
        PhoneEvent::Resumed { .. } => live(WS_CHANGE_RESUMED),
        PhoneEvent::RemoteHold { .. } => live(WS_CHANGE_REMOTE_HELD),
        PhoneEvent::RemoteResume { .. } => live(WS_CHANGE_REMOTE_RESUMED),
        PhoneEvent::HoldFailed { status, .. } => {
            let (change, call, mut detail) = live(WS_CHANGE_HOLD_FAILED)?;
            detail.sip_status = status.map_or(0, i32::from);
            Some((change, call, detail))
        }
        PhoneEvent::IceInterrupted { .. } => live(WS_CHANGE_ICE_INTERRUPTED),
        PhoneEvent::IceFailed { .. } => live(WS_CHANGE_ICE_FAILED),
        PhoneEvent::IceRestored { .. } => live(WS_CHANGE_ICE_RESTORED),
        PhoneEvent::Ended {
            end,
            status,
            reason,
            report,
            ..
        } => {
            let call = before?.clone();
            let detail = Detail {
                state: WS_CALL_ENDED,
                end: end_number(*end),
                sip_status: status.map_or(0, i32::from),
                reason: reason.clone(),
                report: report.as_ref().map(|r| r.ended_line()).unwrap_or_default(),
            };
            Some((WS_CHANGE_ENDED, call, detail))
        }
        PhoneEvent::Registered { .. }
        | PhoneEvent::RegistrationFailed { .. }
        | PhoneEvent::RegistrationLost { .. }
        | PhoneEvent::MessageReceived { .. }
        | PhoneEvent::MessageSent { .. }
        | PhoneEvent::MessageFailed { .. }
        | PhoneEvent::Stopped => None,
    }
}

/// The registration as the state has it: the string its `WsRegistration` points to lives here.
pub(crate) struct RegistrationReason {
    state: i32,
    sip_status: i32,
    expires_s: u32,
    reason: CString,
}

impl RegistrationReason {
    pub(crate) fn of(state: &PhoneState) -> Self {
        let (state, sip_status, expires_s, reason) = match &state.registration {
            RegistrationState::Registering => (WS_REG_REGISTERING, 0, 0, String::new()),
            RegistrationState::Registered { expires } => {
                (WS_REG_REGISTERED, 0, *expires, String::new())
            }
            RegistrationState::Failed { status, reason } => (
                WS_REG_FAILED,
                status.map_or(0, i32::from),
                0,
                reason.clone(),
            ),
            RegistrationState::Lost { reason } => (WS_REG_LOST, 0, 0, reason.clone()),
            RegistrationState::Stopped => (WS_REG_STOPPED, 0, 0, String::new()),
        };
        Self {
            state,
            sip_status,
            expires_s,
            reason: c_string(&reason),
        }
    }

    pub(crate) fn registration(&self) -> WsRegistration {
        WsRegistration {
            struct_size: size_of::<WsRegistration>() as u32,
            state: self.state,
            sip_status: self.sip_status,
            expires_s: self.expires_s,
            reason: self.reason.as_ptr(),
        }
    }
}

/// Turn `event` into the `WsEvent` it makes and hand that to `send`, which is the only place the
/// strings it points to are alive. `state` is what the events before this one left; it is
/// brought forward by `event`. An event that tells the caller nothing new calls `send` not at all.
pub(crate) fn deliver(state: &mut PhoneState, event: PhoneEvent, send: impl FnOnce(&WsEvent)) {
    let id = call_of(&event);
    let before = id.and_then(|id| state.call(id).cloned());
    state.apply(&event);
    let after = id.and_then(|id| state.call(id).cloned());

    let (kind, change, call) = match &event {
        PhoneEvent::Registered { .. }
        | PhoneEvent::RegistrationFailed { .. }
        | PhoneEvent::RegistrationLost { .. } => (WS_EVENT_REGISTRATION, 0, None),
        PhoneEvent::Stopped => (WS_EVENT_STOPPED, 0, None),
        PhoneEvent::MessageSent { .. } => (WS_EVENT_MESSAGE_SENT, 0, None),
        PhoneEvent::MessageFailed { .. } => (WS_EVENT_MESSAGE_FAILED, 0, None),
        PhoneEvent::MessageReceived { .. } => (WS_EVENT_MESSAGE_RECEIVED, 0, None),
        _ => match call_change(&event, before.as_ref(), after.as_ref()) {
            Some((change, call, detail)) => (WS_EVENT_CALL, change, Some((call, detail))),
            None => return,
        },
    };

    let reason = RegistrationReason::of(state);
    let registration = reason.registration();

    let strings = call.as_ref().map(|(info, detail)| {
        (
            c_string(&info.remote),
            c_string(&detail.reason),
            c_string(&detail.report),
            c_string(&info.sip_call_id),
        )
    });
    let call_info = call.as_ref().zip(strings.as_ref()).map(
        |((info, detail), (remote, reason, report, sip_call_id))| WsCallInfo {
            struct_size: size_of::<WsCallInfo>() as u32,
            direction: match info.direction {
                CallDirection::Outgoing => WS_OUTGOING,
                CallDirection::Incoming => WS_INCOMING,
            },
            id: info.id.0,
            state: detail.state,
            video: info.video as i32,
            held: info.held as i32,
            remote_held: info.remote_held as i32,
            answered: info.answered as i32,
            end: detail.end,
            sip_status: detail.sip_status,
            reserved: 0,
            remote: remote.as_ptr(),
            reason: reason.as_ptr(),
            report: report.as_ptr(),
            sip_call_id: sip_call_id.as_ptr(),
        },
    );
    // The message part: the strings live until `send` has returned.
    let (mut message_id, mut message_status, mut body) = (0, 0, &[][..]);
    let (mut from, mut display_name, mut content_type, mut date, mut message_reason) =
        (None, None, None, None, None);
    match &event {
        PhoneEvent::MessageSent { message, status } => {
            message_id = message.0;
            message_status = i32::from(*status);
        }
        PhoneEvent::MessageFailed {
            message,
            status,
            reason,
        } => {
            message_id = message.0;
            message_status = status.map_or(0, i32::from);
            message_reason = Some(c_string(reason));
        }
        PhoneEvent::MessageReceived {
            from: sender,
            display_name: name,
            content_type: kind,
            body: bytes,
            date: sent,
        } => {
            from = Some(c_string(sender));
            display_name = name.as_deref().map(c_string);
            content_type = Some(c_string(kind));
            body = bytes;
            date = sent.as_deref().map(c_string);
        }
        _ => {}
    }
    let ice_stream = match &event {
        PhoneEvent::IceInterrupted { stream, .. }
        | PhoneEvent::IceFailed { stream, .. }
        | PhoneEvent::IceRestored { stream, .. } => match stream {
            IceStream::Audio => WS_STREAM_AUDIO,
            IceStream::Video => WS_STREAM_VIDEO,
        },
        _ => 0,
    };
    let pointer = |text: &Option<CString>| text.as_ref().map_or(ptr::null(), |t| t.as_ptr());
    send(&WsEvent {
        struct_size: size_of::<WsEvent>() as u32,
        kind,
        change,
        reserved: 0,
        registration: &registration,
        call: call_info.as_ref().map_or(ptr::null(), ptr::from_ref),
        message_id,
        from: pointer(&from),
        display_name: pointer(&display_name),
        content_type: pointer(&content_type),
        body: if body.is_empty() {
            ptr::null()
        } else {
            body.as_ptr()
        },
        body_len: body.len(),
        date: pointer(&date),
        message_status,
        message_reserved: 0,
        message_reason: pointer(&message_reason),
        safety_number: ptr::null(),
        ice_stream,
        ice_reserved: 0,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const CALL: CallId = CallId(7);

    /// The kind, the change, the stream, and the call's id and state of an event.
    type Told = (i32, i32, i32, Option<(u64, i32)>);

    /// The event for the caller.
    fn told(state: &mut PhoneState, event: PhoneEvent) -> Option<Told> {
        let mut told = None;
        deliver(state, event, |event| {
            let call = unsafe { event.call.as_ref() }.map(|call| (call.id, call.state));
            assert_eq!(event.ice_reserved, 0);
            told = Some((event.kind, event.change, event.ice_stream, call));
        });
        told
    }

    #[test]
    fn what_becomes_of_the_way_of_a_stream_is_told_with_the_stream_and_the_call() {
        let mut state = PhoneState::default();
        let (call, sip_call_id) = (CALL, "a@b".to_string());
        let calling = PhoneEvent::Calling {
            call,
            target: "1002".to_string(),
            video: true,
            sip_call_id,
        };
        told(&mut state, calling).unwrap();
        let answered = PhoneEvent::Answered { call, video: true };
        let active = Some((CALL.0, WS_CALL_ACTIVE));
        let answer = (WS_EVENT_CALL, WS_CHANGE_ANSWERED, 0, active);
        assert_eq!(told(&mut state, answered), Some(answer));
        for (stream, number) in [
            (IceStream::Audio, WS_STREAM_AUDIO),
            (IceStream::Video, WS_STREAM_VIDEO),
        ] {
            for (event, change) in [
                (
                    PhoneEvent::IceInterrupted { call, stream },
                    WS_CHANGE_ICE_INTERRUPTED,
                ),
                (
                    PhoneEvent::IceRestored { call, stream },
                    WS_CHANGE_ICE_RESTORED,
                ),
                (PhoneEvent::IceFailed { call, stream }, WS_CHANGE_ICE_FAILED),
            ] {
                let expected = (WS_EVENT_CALL, change, number, active);
                assert_eq!(told(&mut state, event), Some(expected));
            }
        }
        // Nothing of a call that the caller does not know.
        let (call, stream) = (CallId(8), IceStream::Audio);
        assert_eq!(
            told(&mut state, PhoneEvent::IceFailed { call, stream }),
            None
        );
    }
}

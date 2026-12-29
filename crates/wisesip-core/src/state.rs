//! The call model: what a phone's registration and calls are at any moment, the end of a call,
//! and the checks a command passes before it reaches the phone's task. Pure: no I/O, no clock.

use crate::{
    call::{CallReport, EndReason},
    ice::IceStream,
};

/// A call's id: unique within one phone, starts at 1, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CallId(pub u64);

/// A message's id: unique within one phone, starts at 1, never reused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallDirection {
    Outgoing,
    Incoming,
}

/// Where a live call is. Hold is two flags on an `Active` call, not a state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Calling,
    Ringing,
    Incoming,
    Active,
}

/// Why a call is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEnd {
    LocalHangup,
    RemoteHangup,
    Declined,
    Busy,
    NotFound,
    Rejected,
    NoAnswer,
    Cancelled,
    Missed,
    LocalDeclined,
    Network,
    Media,
    InvalidTarget,
    MediaTimeout,
    SessionExpired,
    NoAck,
    RegistrationLost,
    PhoneStopped,
}

impl CallEnd {
    /// The end a final SIP status of 300 or more gives an outgoing call.
    pub fn from_status(status: u16) -> CallEnd {
        match status {
            603 => CallEnd::Declined,
            486 | 600 => CallEnd::Busy,
            404 | 410 | 480 | 604 => CallEnd::NotFound,
            408 => CallEnd::NoAnswer,
            488 | 606 => CallEnd::Media,
            _ => CallEnd::Rejected,
        }
    }

    /// The end of an answered call, from the Core's reason.
    pub fn from_reason(reason: EndReason) -> CallEnd {
        match reason {
            EndReason::LocalBye => CallEnd::LocalHangup,
            EndReason::RemoteBye => CallEnd::RemoteHangup,
            EndReason::NoAck => CallEnd::NoAck,
            EndReason::MediaTimeout => CallEnd::MediaTimeout,
            EndReason::SessionExpired => CallEnd::SessionExpired,
            EndReason::NoMediaKeys => CallEnd::Media,
        }
    }

    /// The canonical snake_case name.
    pub fn name(self) -> &'static str {
        match self {
            CallEnd::LocalHangup => "local_hangup",
            CallEnd::RemoteHangup => "remote_hangup",
            CallEnd::Declined => "declined",
            CallEnd::Busy => "busy",
            CallEnd::NotFound => "not_found",
            CallEnd::Rejected => "rejected",
            CallEnd::NoAnswer => "no_answer",
            CallEnd::Cancelled => "cancelled",
            CallEnd::Missed => "missed",
            CallEnd::LocalDeclined => "local_declined",
            CallEnd::Network => "network",
            CallEnd::Media => "media",
            CallEnd::InvalidTarget => "invalid_target",
            CallEnd::MediaTimeout => "media_timeout",
            CallEnd::SessionExpired => "session_expired",
            CallEnd::NoAck => "no_ack",
            CallEnd::RegistrationLost => "registration_lost",
            CallEnd::PhoneStopped => "phone_stopped",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallInfo {
    pub id: CallId,
    pub direction: CallDirection,
    /// Outgoing: the target as dialled; incoming: the caller.
    pub remote: String,
    pub state: CallState,
    /// Before the answer: video is offered; after: the call has it.
    pub video: bool,
    /// We hold the call.
    pub held: bool,
    /// The far end holds the call.
    pub remote_held: bool,
    /// The call has been active.
    pub answered: bool,
    /// The Call-ID header of the call's INVITE.
    pub sip_call_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationState {
    Registering,
    Registered { expires: u32 },
    Failed { status: Option<u16>, reason: String },
    Lost { reason: String },
    Stopped,
}

/// Why a command was refused before it reached the phone's task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandError {
    InvalidArgument,
    Stopped,
    NotRegistered,
    Busy,
    NoSuchCall,
    WrongState,
}

/// What happens to the phone, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum PhoneEvent {
    Registered {
        expires: u32,
    },
    RegistrationFailed {
        status: Option<u16>,
        reason: String,
    },
    RegistrationLost {
        reason: String,
    },
    Calling {
        call: CallId,
        target: String,
        video: bool,
        sip_call_id: String,
    },
    Ringing {
        call: CallId,
    },
    Incoming {
        call: CallId,
        from: String,
        video: bool,
        sip_call_id: String,
    },
    Answered {
        call: CallId,
        video: bool,
    },
    Held {
        call: CallId,
    },
    Resumed {
        call: CallId,
    },
    RemoteHold {
        call: CallId,
    },
    RemoteResume {
        call: CallId,
    },
    HoldFailed {
        call: CallId,
        status: Option<u16>,
    },
    /// The far end of this stream has not answered ICE for 15 s: what is said may be lost. Without
    /// an answer the phone stops sending it after 30 s, and the call ends when no stream has had a
    /// way for the media timeout.
    IceInterrupted {
        call: CallId,
        stream: IceStream,
    },
    /// ICE has looked for a way for this stream for 15 s in vain. It goes on for some time.
    IceFailed {
        call: CallId,
        stream: IceStream,
    },
    /// There is a way for this stream again, or after all.
    IceRestored {
        call: CallId,
        stream: IceStream,
    },
    Ended {
        call: CallId,
        end: CallEnd,
        status: Option<u16>,
        reason: String,
        report: Option<Box<CallReport>>,
    },
    /// A MESSAGE (RFC 3428) came from the registrar and passed the receive checks. The text
    /// fields have control characters replaced with `?`; the body is the raw bytes.
    MessageReceived {
        from: String,
        display_name: Option<String>,
        content_type: String,
        body: Vec<u8>,
        date: Option<String>,
    },
    /// The far end took the message (the status of its final 2xx).
    MessageSent {
        message: MessageId,
        status: u16,
    },
    /// The message was not sent or not taken: 'status' is the far end's refusal, None on a
    /// timeout, a lost transport, or a phone that stopped first.
    MessageFailed {
        message: MessageId,
        status: Option<u16>,
        reason: String,
    },
    Stopped,
}

/// The registration and the calls of a phone, as the events have left them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneState {
    pub registration: RegistrationState,
    pub calls: Vec<CallInfo>,
}

impl Default for PhoneState {
    fn default() -> Self {
        PhoneState::new()
    }
}

impl PhoneState {
    pub fn new() -> PhoneState {
        PhoneState {
            registration: RegistrationState::Registering,
            calls: Vec::new(),
        }
    }

    pub fn call(&self, id: CallId) -> Option<&CallInfo> {
        self.calls.iter().find(|c| c.id == id)
    }

    fn call_mut(&mut self, id: CallId) -> Option<&mut CallInfo> {
        self.calls.iter_mut().find(|c| c.id == id)
    }

    pub fn apply(&mut self, event: &PhoneEvent) {
        match event {
            PhoneEvent::Registered { expires } => {
                self.registration = RegistrationState::Registered { expires: *expires };
            }
            PhoneEvent::RegistrationFailed { status, reason } => {
                self.registration = RegistrationState::Failed {
                    status: *status,
                    reason: reason.clone(),
                };
            }
            PhoneEvent::RegistrationLost { reason } => {
                self.registration = RegistrationState::Lost {
                    reason: reason.clone(),
                };
            }
            PhoneEvent::Calling {
                call,
                target,
                video,
                sip_call_id,
            } => {
                // A call that a dial added has no Call-ID until its INVITE is built.
                if let Some(known) = self.call_mut(*call) {
                    if known.sip_call_id.is_empty() {
                        known.sip_call_id = sip_call_id.clone();
                    }
                    return;
                }
                self.add(CallInfo {
                    id: *call,
                    direction: CallDirection::Outgoing,
                    remote: target.clone(),
                    state: CallState::Calling,
                    video: *video,
                    held: false,
                    remote_held: false,
                    answered: false,
                    sip_call_id: sip_call_id.clone(),
                })
            }
            PhoneEvent::Incoming {
                call,
                from,
                video,
                sip_call_id,
            } => self.add(CallInfo {
                id: *call,
                direction: CallDirection::Incoming,
                remote: from.clone(),
                state: CallState::Incoming,
                video: *video,
                held: false,
                remote_held: false,
                answered: false,
                sip_call_id: sip_call_id.clone(),
            }),
            PhoneEvent::Ringing { call } => {
                if let Some(c) = self.call_mut(*call)
                    && c.state == CallState::Calling
                {
                    c.state = CallState::Ringing;
                }
            }
            PhoneEvent::Answered { call, video } => {
                if let Some(c) = self.call_mut(*call) {
                    c.state = CallState::Active;
                    c.video = *video;
                    c.answered = true;
                }
            }
            PhoneEvent::Held { call } => self.set_flag(*call, |c| c.held = true),
            PhoneEvent::Resumed { call } => self.set_flag(*call, |c| c.held = false),
            PhoneEvent::RemoteHold { call } => self.set_flag(*call, |c| c.remote_held = true),
            PhoneEvent::RemoteResume { call } => self.set_flag(*call, |c| c.remote_held = false),
            PhoneEvent::HoldFailed { .. }
            | PhoneEvent::IceInterrupted { .. }
            | PhoneEvent::IceFailed { .. }
            | PhoneEvent::IceRestored { .. } => {}
            PhoneEvent::Ended { call, .. } => self.calls.retain(|c| c.id != *call),
            // A message changes neither the registration nor a call.
            PhoneEvent::MessageReceived { .. }
            | PhoneEvent::MessageSent { .. }
            | PhoneEvent::MessageFailed { .. } => {}
            PhoneEvent::Stopped => {
                if !matches!(
                    self.registration,
                    RegistrationState::Failed { .. } | RegistrationState::Lost { .. }
                ) {
                    self.registration = RegistrationState::Stopped;
                }
            }
        }
    }

    fn add(&mut self, info: CallInfo) {
        if self.call(info.id).is_none() {
            self.calls.push(info);
        }
    }

    fn set_flag(&mut self, id: CallId, f: impl FnOnce(&mut CallInfo)) {
        if let Some(c) = self.call_mut(id) {
            f(c);
        }
    }

    pub fn check_dial(&self, target: &str) -> Result<(), CommandError> {
        match self.registration {
            RegistrationState::Failed { .. }
            | RegistrationState::Lost { .. }
            | RegistrationState::Stopped => return Err(CommandError::Stopped),
            RegistrationState::Registering => return Err(CommandError::NotRegistered),
            RegistrationState::Registered { .. } => {}
        }
        if !self.calls.is_empty() {
            return Err(CommandError::Busy);
        }
        if target.is_empty() || target.chars().any(char::is_control) {
            return Err(CommandError::InvalidArgument);
        }
        Ok(())
    }

    /// For answer and decline.
    pub fn check_answer(&self, call: CallId) -> Result<(), CommandError> {
        self.require(call, |c| c.state == CallState::Incoming)
    }

    pub fn check_hang_up(&self, call: CallId) -> Result<(), CommandError> {
        self.require(call, |_| true)
    }

    pub fn check_hold(&self, call: CallId) -> Result<(), CommandError> {
        self.require(call, |c| c.state == CallState::Active && !c.held)
    }

    pub fn check_resume(&self, call: CallId) -> Result<(), CommandError> {
        self.require(call, |c| c.state == CallState::Active && c.held)
    }

    pub fn check_dtmf(&self, call: CallId, digits: &str) -> Result<(), CommandError> {
        self.require(call, |c| c.state == CallState::Active)?;
        let valid = |c: char| c.is_ascii_digit() || matches!(c, '*' | '#' | 'A'..='D');
        if digits.is_empty() || !digits.chars().all(valid) {
            return Err(CommandError::InvalidArgument);
        }
        Ok(())
    }

    pub fn check_stats(&self, call: CallId) -> Result<(), CommandError> {
        self.check_active(call)
    }

    pub(crate) fn check_active(&self, call: CallId) -> Result<(), CommandError> {
        self.require(call, |c| c.state == CallState::Active)
    }

    fn require(
        &self,
        id: CallId,
        fits: impl FnOnce(&CallInfo) -> bool,
    ) -> Result<(), CommandError> {
        match self.call(id) {
            None => Err(CommandError::NoSuchCall),
            Some(c) if fits(c) => Ok(()),
            Some(_) => Err(CommandError::WrongState),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: CallId = CallId(1);

    fn calling() -> PhoneEvent {
        PhoneEvent::Calling {
            call: ID,
            target: "1003".into(),
            video: true,
            sip_call_id: "abc@host".into(),
        }
    }

    fn registered() -> PhoneState {
        let mut s = PhoneState::new();
        s.apply(&PhoneEvent::Registered { expires: 60 });
        s
    }

    fn state_with(events: &[PhoneEvent]) -> PhoneState {
        let mut s = registered();
        for e in events {
            s.apply(e);
        }
        s
    }

    #[test]
    fn outgoing_video_call_life() {
        let mut s = PhoneState::new();
        assert_eq!(s.registration, RegistrationState::Registering);
        s.apply(&PhoneEvent::Registered { expires: 60 });
        assert_eq!(
            s.registration,
            RegistrationState::Registered { expires: 60 }
        );
        assert!(s.calls.is_empty());

        // (event, state, held, remote_held, answered)
        let steps = [
            (calling(), CallState::Calling, false, false, false),
            (
                PhoneEvent::Ringing { call: ID },
                CallState::Ringing,
                false,
                false,
                false,
            ),
            (
                PhoneEvent::Answered {
                    call: ID,
                    video: true,
                },
                CallState::Active,
                false,
                false,
                true,
            ),
            (
                PhoneEvent::Held { call: ID },
                CallState::Active,
                true,
                false,
                true,
            ),
            (
                PhoneEvent::Resumed { call: ID },
                CallState::Active,
                false,
                false,
                true,
            ),
            (
                PhoneEvent::RemoteHold { call: ID },
                CallState::Active,
                false,
                true,
                true,
            ),
            (
                PhoneEvent::RemoteResume { call: ID },
                CallState::Active,
                false,
                false,
                true,
            ),
        ];
        for (event, state, held, remote_held, answered) in steps {
            s.apply(&event);
            assert_eq!(s.calls.len(), 1, "after {event:?}");
            let c = s.call(ID).unwrap();
            assert_eq!(c.direction, CallDirection::Outgoing);
            assert_eq!(c.remote, "1003");
            assert_eq!(c.sip_call_id, "abc@host");
            assert!(c.video, "after {event:?}");
            assert_eq!(
                (c.state, c.held, c.remote_held, c.answered),
                (state, held, remote_held, answered),
                "after {event:?}"
            );
        }
        s.apply(&PhoneEvent::Ended {
            call: ID,
            end: CallEnd::LocalHangup,
            status: None,
            reason: "we hung up".into(),
            report: None,
        });
        assert!(s.calls.is_empty());
    }

    #[test]
    fn incoming_call_starts_incoming_and_answer_may_drop_video() {
        let mut s = state_with(&[PhoneEvent::Incoming {
            call: ID,
            from: "sip:1001@x".into(),
            video: true,
            sip_call_id: "in@host".into(),
        }]);
        let c = s.call(ID).unwrap();
        assert_eq!(
            (c.direction, c.state, c.answered),
            (CallDirection::Incoming, CallState::Incoming, false)
        );
        s.apply(&PhoneEvent::Answered {
            call: ID,
            video: false,
        });
        let c = s.call(ID).unwrap();
        assert_eq!(
            (c.state, c.video, c.answered),
            (CallState::Active, false, true)
        );
    }

    #[test]
    fn status_table() {
        let rows = [
            (603, CallEnd::Declined),
            (486, CallEnd::Busy),
            (600, CallEnd::Busy),
            (404, CallEnd::NotFound),
            (410, CallEnd::NotFound),
            (480, CallEnd::NotFound),
            (604, CallEnd::NotFound),
            (408, CallEnd::NoAnswer),
            (488, CallEnd::Media),
            (606, CallEnd::Media),
            (500, CallEnd::Rejected),
            (302, CallEnd::Rejected),
        ];
        for (status, end) in rows {
            assert_eq!(CallEnd::from_status(status), end, "status {status}");
        }
    }

    #[test]
    fn reasons_and_names() {
        let rows = [
            (EndReason::LocalBye, CallEnd::LocalHangup, "local_hangup"),
            (EndReason::RemoteBye, CallEnd::RemoteHangup, "remote_hangup"),
            (EndReason::NoAck, CallEnd::NoAck, "no_ack"),
            (
                EndReason::MediaTimeout,
                CallEnd::MediaTimeout,
                "media_timeout",
            ),
            (
                EndReason::SessionExpired,
                CallEnd::SessionExpired,
                "session_expired",
            ),
            (EndReason::NoMediaKeys, CallEnd::Media, "media"),
        ];
        for (reason, end, name) in rows {
            assert_eq!(CallEnd::from_reason(reason), end);
            assert_eq!(end.name(), name);
        }
        assert_eq!(CallEnd::PhoneStopped.name(), "phone_stopped");
        assert_eq!(CallEnd::RegistrationLost.name(), "registration_lost");
        assert_eq!(CallEnd::LocalDeclined.name(), "local_declined");
    }

    #[test]
    fn command_checks() {
        use CommandError::*;
        let incoming = PhoneEvent::Incoming {
            call: ID,
            from: "x".into(),
            video: false,
            sip_call_id: "i".into(),
        };
        let active = [
            calling(),
            PhoneEvent::Answered {
                call: ID,
                video: true,
            },
        ];
        let held = [
            calling(),
            PhoneEvent::Answered {
                call: ID,
                video: true,
            },
            PhoneEvent::Held { call: ID },
        ];

        let failed = {
            let mut s = PhoneState::new();
            s.apply(&PhoneEvent::RegistrationFailed {
                status: Some(401),
                reason: "no".into(),
            });
            s
        };
        let lost = {
            let mut s = registered();
            s.apply(&PhoneEvent::RegistrationLost {
                reason: "gone".into(),
            });
            s
        };
        let stopped = {
            let mut s = registered();
            s.apply(&PhoneEvent::Stopped);
            s
        };
        assert_eq!(failed.check_dial("1003"), Err(Stopped));
        assert_eq!(lost.check_dial("1003"), Err(Stopped));
        assert_eq!(stopped.check_dial("1003"), Err(Stopped));
        assert_eq!(PhoneState::new().check_dial("1003"), Err(NotRegistered));
        assert_eq!(state_with(&active).check_dial("1003"), Err(Busy));
        assert_eq!(registered().check_dial(""), Err(InvalidArgument));
        assert_eq!(registered().check_dial("10\n03"), Err(InvalidArgument));
        assert_eq!(registered().check_dial("1003"), Ok(()));

        let none = registered();
        let ringing = state_with(&[calling(), PhoneEvent::Ringing { call: ID }]);
        let incoming = state_with(&[incoming]);
        let active = state_with(&active);
        let held = state_with(&held);

        // (name, check) for each command on: no call, calling, incoming, active, held
        type Check = fn(&PhoneState) -> Result<(), CommandError>;
        type Row = (&'static str, Check, [Result<(), CommandError>; 5]);
        let table: [Row; 6] = [
            (
                "answer",
                |s| s.check_answer(ID),
                [
                    Err(NoSuchCall),
                    Err(WrongState),
                    Ok(()),
                    Err(WrongState),
                    Err(WrongState),
                ],
            ),
            (
                "hang_up",
                |s| s.check_hang_up(ID),
                [Err(NoSuchCall), Ok(()), Ok(()), Ok(()), Ok(())],
            ),
            (
                "hold",
                |s| s.check_hold(ID),
                [
                    Err(NoSuchCall),
                    Err(WrongState),
                    Err(WrongState),
                    Ok(()),
                    Err(WrongState),
                ],
            ),
            (
                "resume",
                |s| s.check_resume(ID),
                [
                    Err(NoSuchCall),
                    Err(WrongState),
                    Err(WrongState),
                    Err(WrongState),
                    Ok(()),
                ],
            ),
            (
                "dtmf",
                |s| s.check_dtmf(ID, "12*#AD"),
                [
                    Err(NoSuchCall),
                    Err(WrongState),
                    Err(WrongState),
                    Ok(()),
                    Ok(()),
                ],
            ),
            (
                "stats",
                |s| s.check_stats(ID),
                [
                    Err(NoSuchCall),
                    Err(WrongState),
                    Err(WrongState),
                    Ok(()),
                    Ok(()),
                ],
            ),
        ];
        let states = [&none, &ringing, &incoming, &active, &held];
        for (name, check, expect) in &table {
            for (state, want) in states.iter().zip(expect) {
                assert_eq!(check(state), *want, "{name} on {:?}", state.calls);
            }
        }
        assert_eq!(active.check_dtmf(ID, ""), Err(InvalidArgument));
        assert_eq!(active.check_dtmf(ID, "12E"), Err(InvalidArgument));
        assert_eq!(active.check_dtmf(ID, "1 2"), Err(InvalidArgument));
        assert_eq!(ringing.check_dtmf(ID, ""), Err(WrongState));
        assert_eq!(active.check_hang_up(CallId(9)), Err(NoSuchCall));
    }

    #[test]
    fn unknown_ids_and_repeats_change_nothing() {
        let base = state_with(&[calling(), PhoneEvent::Ringing { call: ID }]);
        let other = CallId(7);
        let events = [
            PhoneEvent::Ringing { call: other },
            PhoneEvent::Answered {
                call: other,
                video: true,
            },
            PhoneEvent::Held { call: other },
            PhoneEvent::Resumed { call: other },
            PhoneEvent::RemoteHold { call: other },
            PhoneEvent::RemoteResume { call: other },
            PhoneEvent::HoldFailed {
                call: other,
                status: Some(500),
            },
            PhoneEvent::Ended {
                call: other,
                end: CallEnd::Busy,
                status: Some(486),
                reason: "busy".into(),
                report: None,
            },
            PhoneEvent::Calling {
                call: ID,
                target: "other".into(),
                video: false,
                sip_call_id: "zzz".into(),
            },
            PhoneEvent::Incoming {
                call: ID,
                from: "other".into(),
                video: false,
                sip_call_id: "zzz".into(),
            },
        ];
        for event in events {
            let mut s = base.clone();
            s.apply(&event);
            assert_eq!(s, base, "after {event:?}");
        }

        // A call added by a dial has no Call-ID yet: the `Calling` of its INVITE fills it, and
        // changes nothing else; a second one, with the Call-ID already there, changes nothing.
        let mut dialled = state_with(&[PhoneEvent::Calling {
            call: ID,
            target: "1003".into(),
            video: true,
            sip_call_id: String::new(),
        }]);
        let mut expected = dialled.clone();
        dialled.apply(&PhoneEvent::Ringing { call: ID });
        expected.calls[0].state = CallState::Ringing;
        expected.calls[0].sip_call_id = "abc@host".into();
        dialled.apply(&PhoneEvent::Calling {
            call: ID,
            target: "other".into(),
            video: false,
            sip_call_id: "abc@host".into(),
        });
        assert_eq!(dialled, expected);
        dialled.apply(&PhoneEvent::Calling {
            call: ID,
            target: "1003".into(),
            video: true,
            sip_call_id: "later".into(),
        });
        assert_eq!(dialled, expected);
    }

    #[test]
    fn stopped_keeps_failed_and_lost() {
        let mut failed = PhoneState::new();
        failed.apply(&PhoneEvent::RegistrationFailed {
            status: None,
            reason: "x".into(),
        });
        let mut lost = registered();
        lost.apply(&PhoneEvent::RegistrationLost { reason: "y".into() });
        for mut s in [failed, lost] {
            let before = s.clone();
            s.apply(&PhoneEvent::Stopped);
            assert_eq!(s, before);
        }
        let mut s = registered();
        s.apply(&PhoneEvent::Stopped);
        assert_eq!(s.registration, RegistrationState::Stopped);
    }
}

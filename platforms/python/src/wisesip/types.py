"""Public value types of the package: states, ends, statistics and the exceptions."""

from __future__ import annotations

import enum
from dataclasses import dataclass


class RegistrationState(enum.StrEnum):
    REGISTERING = "registering"
    REGISTERED = "registered"
    FAILED = "failed"
    LOST = "lost"
    STOPPED = "stopped"


class Direction(enum.StrEnum):
    OUTGOING = "outgoing"
    INCOMING = "incoming"


class CallState(enum.StrEnum):
    CALLING = "calling"
    RINGING = "ringing"
    INCOMING = "incoming"
    ACTIVE = "active"
    ENDED = "ended"


class CallEndKind(enum.StrEnum):
    LOCAL_HANGUP = "local_hangup"
    REMOTE_HANGUP = "remote_hangup"
    DECLINED = "declined"
    BUSY = "busy"
    NOT_FOUND = "not_found"
    REJECTED = "rejected"
    NO_ANSWER = "no_answer"
    CANCELLED = "cancelled"
    MISSED = "missed"
    LOCAL_DECLINED = "local_declined"
    NETWORK = "network"
    MEDIA = "media"
    INVALID_TARGET = "invalid_target"
    MEDIA_TIMEOUT = "media_timeout"
    SESSION_EXPIRED = "session_expired"
    NO_ACK = "no_ack"
    REGISTRATION_LOST = "registration_lost"
    PHONE_STOPPED = "phone_stopped"


class PhoneErrorCode(enum.StrEnum):
    """The command errors of the call model."""

    INVALID_ARGUMENT = "invalid_argument"
    STOPPED = "stopped"
    NOT_REGISTERED = "not_registered"
    BUSY = "busy"
    NO_SUCH_CALL = "no_such_call"
    WRONG_STATE = "wrong_state"
    UNSUPPORTED = "unsupported"
    IN_CALLBACK = "in_callback"
    MERGED = "merged"
    NOT_MERGED = "not_merged"


@dataclass(frozen=True)
class Registration:
    state: RegistrationState
    sip_status: int | None = None
    expires: int = 0
    reason: str = ""


@dataclass(frozen=True)
class CallEnd:
    kind: CallEndKind
    sip_status: int | None = None
    reason: str = ""
    report: str = ""


@dataclass(frozen=True)
class CallStats:
    has_video: bool
    duration_ms: int
    audio_rtp_sent: int
    audio_rtp_received: int
    audio_rtp_lost: int
    video_rtp_sent: int
    video_rtp_received: int
    video_frames_encoded: int
    video_frames_decoded: int
    video_keyframes_sent: int
    video_pli_sent: int
    video_pli_received: int
    video_bytes_sent: int


class PhoneError(Exception):
    """A command the Core refused; `code` says why."""

    def __init__(self, code: PhoneErrorCode) -> None:
        super().__init__(code.value)
        self.code = code


class RegistrationError(Exception):
    """The registration failed or was lost; `registration` is how it stands."""

    def __init__(self, registration: Registration) -> None:
        detail = f" ({registration.reason})" if registration.reason else ""
        status = f" with status {registration.sip_status}" if registration.sip_status else ""
        super().__init__(f"registration {registration.state.value}{status}{detail}")
        self.registration = registration
        self.status: int = registration.sip_status or 0  # 0: no SIP answer (a transport failure)
        self.reason: str = registration.reason


class CallFailed(Exception):
    """The call ended before it was answered; `end` says how."""

    def __init__(self, end: CallEnd) -> None:
        detail = f" ({end.reason})" if end.reason else ""
        super().__init__(f"the call ended before it was answered: {end.kind.value}{detail}")
        self.end = end

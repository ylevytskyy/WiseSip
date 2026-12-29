"""ctypes binding of the C ABI in crates/wisesip-abi/include/wisesip.h (version 2).

Structs, constants and function signatures are written by hand, in the header's order; the
layout test compares them with what the C compiler sees. Callback objects made from the types
below must be kept alive for as long as the Core may call them.
"""

from __future__ import annotations

import ctypes
import os
import sys
from ctypes import (
    CFUNCTYPE,
    POINTER,
    Structure,
    c_bool,
    c_char_p,
    c_int16,
    c_int32,
    c_size_t,
    c_uint8,
    c_uint16,
    c_uint32,
    c_uint64,
    c_void_p,
)
from pathlib import Path

WS_ABI_VERSION = 2

# WsStatus
WS_OK = 0
WS_ERR_INVALID_ARGUMENT = 1
WS_ERR_STOPPED = 2
WS_ERR_NOT_REGISTERED = 3
WS_ERR_BUSY = 4
WS_ERR_NO_SUCH_CALL = 5
WS_ERR_WRONG_STATE = 6
WS_ERR_UNSUPPORTED = 7
WS_ERR_IN_CALLBACK = 8
WS_ERR_MERGED = 9
WS_ERR_NOT_MERGED = 10

# WsPhoneConfig.transport
WS_TRANSPORT_UDP = 0
WS_TRANSPORT_TCP = 1
WS_TRANSPORT_TLS = 2
WS_MEDIA_ENCRYPTION_OFF = 0
WS_MEDIA_ENCRYPTION_OPTIONAL = 1
WS_MEDIA_ENCRYPTION_REQUIRED = 2
WS_KEY_EXCHANGE_SDES = 0
WS_KEY_EXCHANGE_DTLS = 1
WS_NETWORK_CHANGES_OFF = 0
WS_NETWORK_CHANGES_ON = 1
WS_ICE_OFF = 0
WS_ICE_ON = 1
WS_ICE_RELAY_ONLY = 2

# WsIceServer.kind
WS_ICE_SERVER_STUN = 1
WS_ICE_SERVER_TURN_UDP = 2
WS_ICE_SERVER_TURN_TCP = 3
WS_ICE_SERVER_TURN_TLS = 4

# WsBridgeCallbacks.on_mode
WS_LEG_IDLE = 0
WS_LEG_HELD = 1
WS_LEG_PRIVATE = 2
WS_LEG_MERGED = 3

# WsRegistration.state
WS_REG_REGISTERING = 1
WS_REG_REGISTERED = 2
WS_REG_FAILED = 3
WS_REG_LOST = 4
WS_REG_STOPPED = 5

# WsCallInfo.direction
WS_OUTGOING = 1
WS_INCOMING = 2

# WsCallInfo.state
WS_CALL_CALLING = 1
WS_CALL_RINGING = 2
WS_CALL_INCOMING = 3
WS_CALL_ACTIVE = 4
WS_CALL_ENDED = 5

# WsCallInfo.end
WS_END_LOCAL_HANGUP = 1
WS_END_REMOTE_HANGUP = 2
WS_END_DECLINED = 3
WS_END_BUSY = 4
WS_END_NOT_FOUND = 5
WS_END_REJECTED = 6
WS_END_NO_ANSWER = 7
WS_END_CANCELLED = 8
WS_END_MISSED = 9
WS_END_LOCAL_DECLINED = 10
WS_END_NETWORK = 11
WS_END_MEDIA = 12
WS_END_INVALID_TARGET = 13
WS_END_MEDIA_TIMEOUT = 14
WS_END_SESSION_EXPIRED = 15
WS_END_NO_ACK = 16
WS_END_REGISTRATION_LOST = 17
WS_END_PHONE_STOPPED = 18

# WsEvent.kind
WS_EVENT_REGISTRATION = 1
WS_EVENT_CALL = 2
WS_EVENT_STOPPED = 3
WS_EVENT_MESSAGE_SENT = 4
WS_EVENT_MESSAGE_FAILED = 5
WS_EVENT_MESSAGE_RECEIVED = 6
WS_EVENT_E2E_TEXT = 7
WS_EVENT_E2E_SENT = 8
WS_EVENT_E2E_DELIVERED = 9
WS_EVENT_E2E_FAILED = 10
WS_EVENT_E2E_TRUSTED = 11
WS_EVENT_E2E_KEY_CHANGED = 12
WS_EVENT_E2E_UNDECRYPTABLE = 13
WS_EVENT_E2E_STATE_CHANGED = 14

# WsEvent.change
WS_CHANGE_CREATED = 1
WS_CHANGE_RINGING = 2
WS_CHANGE_ANSWERED = 3
WS_CHANGE_HELD = 4
WS_CHANGE_RESUMED = 5
WS_CHANGE_REMOTE_HELD = 6
WS_CHANGE_REMOTE_RESUMED = 7
WS_CHANGE_HOLD_FAILED = 8
WS_CHANGE_ENDED = 9
WS_CHANGE_ICE_INTERRUPTED = 10
WS_CHANGE_ICE_FAILED = 11
WS_CHANGE_ICE_RESTORED = 12

# WsEvent.ice_stream
WS_STREAM_AUDIO = 1
WS_STREAM_VIDEO = 2

# WsPicture.format
WS_PIXEL_I420 = 1
WS_PIXEL_NV12 = 2
WS_PIXEL_NV21 = 3
WS_PIXEL_BGRA = 4
WS_PIXEL_RGBA = 5

WsStatus = c_int32
WsCallId = c_uint64
# WsPhone and WsFrame are opaque: pointers to them are c_void_p.
WsPhonePtr = c_void_p
WsBridgePtr = c_void_p
WsFramePtr = c_void_p


class WsRegistration(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("state", c_int32),
        ("sip_status", c_int32),
        ("expires_s", c_uint32),
        ("reason", c_char_p),
    ]


class WsCallInfo(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("direction", c_int32),
        ("id", WsCallId),
        ("state", c_int32),
        ("video", c_int32),
        ("held", c_int32),
        ("remote_held", c_int32),
        ("answered", c_int32),
        ("end", c_int32),
        ("sip_status", c_int32),
        ("reserved", c_int32),
        ("remote", c_char_p),
        ("reason", c_char_p),
        ("report", c_char_p),
        ("sip_call_id", c_char_p),
    ]


class WsEvent(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("kind", c_int32),
        ("change", c_int32),
        ("reserved", c_int32),
        ("registration", POINTER(WsRegistration)),
        ("call", POINTER(WsCallInfo)),
        # appended for messages; every pointer is valid during the callback only
        ("message_id", c_uint64),
        ("from", c_char_p),
        ("display_name", c_char_p),
        ("content_type", c_char_p),
        ("body", POINTER(c_uint8)),
        ("body_len", c_size_t),
        ("date", c_char_p),
        ("message_status", c_int32),
        ("message_reserved", c_int32),
        ("message_reason", c_char_p),
        # appended for end-to-end text
        ("safety_number", c_char_p),
        # appended for ICE; the stream of a WS_CHANGE_ICE_*, 0 for every other event
        ("ice_stream", c_int32),
        ("ice_reserved", c_int32),
    ]


# Callback types. `context` is a c_void_p; the frame is passed as a c_void_p (an int).
ON_EVENT = CFUNCTYPE(None, c_void_p, POINTER(WsEvent))
ON_AUDIO = CFUNCTYPE(None, c_void_p, WsCallId, POINTER(c_int16), c_size_t, c_uint32)
ON_VIDEO = CFUNCTYPE(None, c_void_p, WsCallId, WsFramePtr)


class WsCallbacks(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("reserved", c_uint32),
        ("context", c_void_p),
        ("on_event", ON_EVENT),
        ("on_audio", ON_AUDIO),
        ("on_video", ON_VIDEO),
    ]


class WsIceServer(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("kind", c_int32),
        ("host", c_char_p),
        ("port", c_uint16),
        ("reserved", c_uint16),
        ("username", c_char_p),
        ("password", c_char_p),
    ]


class WsPhoneConfig(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("transport", c_int32),
        ("user", c_char_p),
        ("password", c_char_p),
        ("domain", c_char_p),
        ("port", c_uint16),
        ("reserved", c_uint16),
        ("playback_rate", c_uint32),
        ("outbound_proxy", c_char_p),
        ("ca_file", c_char_p),
        ("bridge", c_void_p),
        ("tone_hz", c_uint32),
        ("message_types", c_char_p),
        # appended for end-to-end text; a NULL e2e_key is no E2E
        ("e2e_key", c_void_p),
        ("e2e_state", c_void_p),
        ("e2e_state_len", c_size_t),
        # appended for encrypted media; 0 is off, SDES
        ("media_encryption", c_int32),
        ("key_exchange", c_int32),
        # appended for ICE; 0 and no server is off
        ("ice", c_int32),
        ("ice_reserved", c_int32),
        ("ice_servers", POINTER(POINTER(WsIceServer))),
        ("ice_server_count", c_size_t),
        # appended for a device that changes its network; 0: the phone stops with its connection
        ("network_changes", c_int32),
        ("network_reserved", c_int32),
    ]


class WsBridgeConfig(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("playback_rate", c_uint32),
        ("tone_hz", c_uint32),
    ]


ON_BRIDGE_AUDIO = CFUNCTYPE(None, c_void_p, POINTER(c_int16), c_size_t, c_uint32)
ON_BRIDGE_MODE = CFUNCTYPE(None, c_void_p, c_void_p, c_int32)


class WsBridgeCallbacks(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("reserved", c_uint32),
        ("context", c_void_p),
        ("on_audio", ON_BRIDGE_AUDIO),
        ("on_mode", ON_BRIDGE_MODE),
    ]


class WsPicture(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("format", c_int32),
        ("width", c_uint32),
        ("height", c_uint32),
        ("rotation", c_int32),
        ("reserved", c_int32),
        ("planes", POINTER(c_uint8) * 3),
        ("strides", c_size_t * 3),
    ]


class WsStats(Structure):
    _fields_ = [
        ("struct_size", c_uint32),
        ("has_video", c_int32),
        ("duration_ms", c_uint64),
        ("audio_rtp_sent", c_uint64),
        ("audio_rtp_received", c_uint64),
        ("audio_rtp_lost", c_uint64),
        ("video_rtp_sent", c_uint64),
        ("video_rtp_received", c_uint64),
        ("video_frames_encoded", c_uint64),
        ("video_frames_decoded", c_uint64),
        ("video_keyframes_sent", c_uint64),
        ("video_pli_sent", c_uint64),
        ("video_pli_received", c_uint64),
        ("video_bytes_sent", c_uint64),
    ]


def _library_name() -> str:
    if sys.platform == "darwin":
        return "libwisesip.dylib"
    if sys.platform == "win32":
        return "wisesip.dll"
    return "libwisesip.so"


def _load() -> ctypes.CDLL:
    override = os.environ.get("WISESIP_LIBRARY")
    path = Path(override) if override else Path(__file__).parent / "_native" / _library_name()
    if not path.is_file():
        raise ImportError(f"libwisesip not found at {path}")
    try:
        return ctypes.CDLL(str(path))
    except OSError as error:
        raise ImportError(f"libwisesip at {path} cannot be loaded: {error}") from error


def _declare(lib: ctypes.CDLL) -> None:
    """argtypes and restype of every function of the header."""
    sigs: dict[str, tuple[type | None, list[type]]] = {
        "ws_abi_version": (c_uint32, []),
        "ws_status_text": (c_char_p, [WsStatus]),
        "ws_phone_start": (
            WsStatus,
            [POINTER(WsPhoneConfig), POINTER(WsCallbacks), POINTER(WsPhonePtr)],
        ),
        "ws_phone_stop": (WsStatus, [WsPhonePtr]),
        "ws_phone_dial": (WsStatus, [WsPhonePtr, c_char_p, c_bool, POINTER(WsCallId)]),
        "ws_phone_set_muted": (WsStatus, [WsPhonePtr, c_bool]),
        "ws_phone_set_camera_enabled": (WsStatus, [WsPhonePtr, c_bool]),
        "ws_phone_set_inputs": (WsStatus, [WsPhonePtr, c_int32, c_int32]),
        "ws_phone_set_ice_servers": (
            WsStatus,
            [WsPhonePtr, POINTER(POINTER(WsIceServer)), c_size_t],
        ),
        "ws_phone_network_changed": (WsStatus, [WsPhonePtr]),
        "ws_phone_push_audio": (
            WsStatus,
            [WsPhonePtr, c_void_p, c_size_t, c_uint32, c_uint32],
        ),
        "ws_phone_push_video": (WsStatus, [WsPhonePtr, POINTER(WsPicture)]),
        "ws_call_answer": (WsStatus, [WsPhonePtr, WsCallId, c_bool]),
        "ws_call_decline": (WsStatus, [WsPhonePtr, WsCallId]),
        "ws_call_hang_up": (WsStatus, [WsPhonePtr, WsCallId]),
        "ws_call_hold": (WsStatus, [WsPhonePtr, WsCallId]),
        "ws_call_resume": (WsStatus, [WsPhonePtr, WsCallId]),
        "ws_call_send_dtmf": (WsStatus, [WsPhonePtr, WsCallId, c_char_p]),
        "ws_call_stats": (WsStatus, [WsPhonePtr, WsCallId, POINTER(WsStats)]),
        "ws_frame_retain": (WsFramePtr, [WsFramePtr]),
        "ws_frame_release": (None, [WsFramePtr]),
        "ws_frame_width": (c_uint32, [WsFramePtr]),
        "ws_frame_height": (c_uint32, [WsFramePtr]),
        "ws_frame_plane": (c_void_p, [WsFramePtr, c_int32, POINTER(c_size_t)]),
        "ws_frame_copy": (WsStatus, [WsFramePtr, c_int32, c_void_p, c_size_t, c_size_t]),
        "ws_bridge_start": (
            WsStatus,
            [POINTER(WsBridgeConfig), POINTER(WsBridgeCallbacks), POINTER(WsBridgePtr)],
        ),
        "ws_bridge_stop": (WsStatus, [WsBridgePtr]),
        "ws_callbacks_close": (WsStatus, [c_uint32]),
        "ws_bridge_push_audio": (
            WsStatus,
            [WsBridgePtr, c_void_p, c_size_t, c_uint32, c_uint32],
        ),
        "ws_bridge_focus": (WsStatus, [WsBridgePtr, WsPhonePtr]),
        "ws_bridge_merge": (WsStatus, [WsBridgePtr, POINTER(WsPhonePtr), c_size_t]),
        "ws_bridge_split": (WsStatus, [WsBridgePtr, WsPhonePtr]),
        "ws_bridge_hold": (WsStatus, [WsBridgePtr, WsPhonePtr]),
        "ws_bridge_focus_call": (WsStatus, [WsBridgePtr, WsPhonePtr, WsCallId]),
        "ws_bridge_split_call": (WsStatus, [WsBridgePtr, WsPhonePtr, WsCallId]),
        "ws_bridge_hold_call": (WsStatus, [WsBridgePtr, WsPhonePtr, WsCallId]),
        "ws_bridge_merge_calls": (
            WsStatus,
            [WsBridgePtr, POINTER(WsPhonePtr), POINTER(WsCallId), c_size_t],
        ),
    }
    for name, (restype, argtypes) in sigs.items():
        try:
            fn = getattr(lib, name)
        except AttributeError as error:
            raise ImportError(
                f"libwisesip has no function {name}: the wisesip package and its library must be "
                f"of the same release"
            ) from error
        fn.restype = restype
        fn.argtypes = argtypes


lib = _load()
_declare(lib)

_found = lib.ws_abi_version()
if _found != WS_ABI_VERSION:
    raise ImportError(
        f"libwisesip speaks ABI version {_found}, this package was written for {WS_ABI_VERSION}"
    )

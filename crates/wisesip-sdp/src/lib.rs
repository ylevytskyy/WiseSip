//! Sans-IO SDP (RFC 4566) parser and serializer, and the audio offer/answer of RFC 3264.
//!
//! No I/O and no async runtime: bytes in, a typed session description out, and back.
#![forbid(unsafe_code)]

pub mod crypto;
pub mod ice;
pub mod negotiate;
pub mod session;
pub mod video;

pub use crypto::{
    AgreedKeys, CryptoSuite, DtlsPeer, InlineKey, LocalDtls, LocalKey, NegotiatedCrypto,
};
pub use ice::{IceCandidate, IceChosen, IceDescription, IceKind, say_chosen, without_ice};
pub use negotiate::{
    AudioFormat, LocalAudio, NegotiateError, Negotiated, accept_answer, answer_audio,
    answer_audio_limited, as_offer, audio_offer, reoffer, set_version,
};
pub use session::{
    Attribute, Connection, Direction, Media, MediaKind, Origin, RtpMap, SdpError,
    SessionDescription, parse,
};
pub use video::{
    CallNegotiated, LocalVideo, VideoNegotiated, accept_call_answer, agreed_offer, answer_call,
    answer_call_limited, call_offer, has_unusable_video_keys, move_to,
};

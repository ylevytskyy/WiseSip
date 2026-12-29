//! I/O for WiseSip: the tokio UDP transport and the driver that runs SIP transactions on it.
//!
//! The protocol crates are sans-IO; this is the only crate that touches sockets.

pub mod bridge;
pub mod call;
pub mod cipher;
pub mod client;
pub mod control;
pub mod driver;
pub mod dtls;
pub mod e2e;
mod follow;
mod gate;
mod gather;
mod hold;
pub mod ice;
mod line;
pub mod listen;
pub mod live;
mod lookup;
pub mod media;
mod moving;
mod network;
pub mod pager;
mod path;
pub mod peer;
pub mod phone;
pub mod safety;
pub mod secure;
mod socket;
pub mod srtp;
pub mod state;
pub mod stun;
pub mod tls;
pub mod transport;
pub mod video;

pub use bridge::{Bridge, BridgeClock, BridgeError, BridgeLeg, LegId, LegMode, forward_events};
pub use call::{
    CallError, CallOptions, CallProgress, CallReport, DEFAULT_ANSWER_TIMEOUT, EndReason,
};
pub use cipher::{CipherError, Decrypted, IdentityKey, KeyBundle, MessageCipher};
pub use client::{Account, Client, RegisterError, Registered, RegistrationHandle, Transport};
pub use control::{CallCommand, CallSnapshot, LiveMedia};
pub use driver::{Driver, Incoming, SentInvite, ServerTx, TxError};
pub use dtls::{DtlsError, DtlsHandshake, DtlsKeys, DtlsProvider, DtlsRole, DtlsStep, Fingerprint};
pub use e2e::{
    E2E_KEY_TIMEOUT, E2E_PENDING_MAX, E2E_TEXT_MAX, E2E_TEXT_MAX_UDP, E2E_WIRE_MAX, E2eEngine,
    E2eError, E2eEvent, E2eMessageId, E2eOutput, KEYS_CONTENT_TYPE, OLM_CONTENT_TYPE, WireId,
};
pub use gather::{IceServers, TurnServer};
pub use ice::{Ice, IcePair, IceStream};
pub use listen::{
    ControlProgress, ListenError, ListenExit, ListenOptions, ListenProgress, Refusal,
};
pub use live::{AudioFeed, AudioTap, VideoFeed, VideoIo, VideoTap};
pub use media::{
    AudioSetupError, AudioSink, AudioSinkSpec, AudioSource, AudioSourceSpec, DEFAULT_MEDIA_TIMEOUT,
    MediaEnd, MediaHandle, MediaSession,
};
#[doc(hidden)]
pub use network::{Family, Network};
pub use pager::{MessageAccepted, MessageError, default_message_types};
pub use peer::normalise_peer;
pub use phone::{AudioInput, Phone, PhoneConfig, PhoneHandle, PhoneMedia, VideoInput};
pub use safety::safety_number;
pub use secure::{E2E_MESSAGE_TYPES, SecureEvent, SecurePhone};
pub use srtp::{
    KeyExchange, MediaEncryption, MediaEncryptionError, SrtpError, SrtpKeys, SrtpProvider,
    SrtpSession, SrtpSuite,
};
pub use state::{
    CallDirection, CallEnd, CallId, CallInfo, CallState, CommandError, MessageId, PhoneEvent,
    PhoneState, RegistrationState,
};
pub use tls::{TlsError, TlsErrorKind, TlsProvider, TlsStream, TlsTransport};
pub use transport::{StreamTransport, TcpTransport, UdpTransport};
pub use video::{VideoHandle, VideoOptions, VideoReport, VideoSession, VideoSource};
pub use wisesip_audio::stream::StreamStats;
pub use wisesip_sip::envelope;
pub use wisesip_sip::pager::MediaType;
pub use wisesip_sip::session_timer::{RefreshBy, SessionTimerConfig};
pub use wisesip_video::{VideoStats, VideoStreamConfig};

//! The seam between the Core and an SRTP implementation (RFC 3711).
//!
//! The Core holds no SRTP crypto: a plugin crate implements [`SrtpProvider`]
//! (`wisesip-srtp-rustcrypto`, ADR 0011). Nothing here prints key material.

use crate::dtls::{DtlsHandshake, DtlsKeys, DtlsProvider, DtlsRole};
use crate::path::Reach;
use std::{
    fmt, io,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};
use wisesip_sdp::{AgreedKeys, CryptoSuite, DtlsPeer, InlineKey, NegotiatedCrypto};

/// How long a DTLS handshake may take before the call is ended.
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(10);

/// How long a far end that is to send may be silent, soon after a re-INVITE, before we take it to
/// have lost its association: three packets of audio.
pub(crate) const AUDIO_LOST_AFTER: Duration = Duration::from_millis(60);

/// The same for video: three pictures at 15 a second.
pub(crate) const VIDEO_LOST_AFTER: Duration = Duration::from_millis(200);

/// For how long after a re-INVITE, or the ACK of one that is the far end's, that is looked for.
const LOST_WITHIN: Duration = Duration::from_secs(5);

/// How many packets or pictures those are.
const LOST: u32 = 3;

/// An SRTP crypto suite (RFC 4568 §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SrtpSuite {
    /// AES-128 counter mode, HMAC-SHA1 with an 80-bit tag on SRTP and SRTCP.
    AesCm128HmacSha1_80,
    /// AES-128 counter mode, HMAC-SHA1 with a 32-bit tag on SRTP; SRTCP keeps the 80-bit tag
    /// (RFC 5764 §4.1.2, `SRTP_AES128_CM_HMAC_SHA1_32`: "RTCP auth_tag_length: 80").
    AesCm128HmacSha1_32,
}

impl SrtpSuite {
    /// The RTP authentication tag length in bytes.
    pub fn rtp_tag_len(self) -> usize {
        match self {
            Self::AesCm128HmacSha1_80 => 10,
            Self::AesCm128HmacSha1_32 => 4,
        }
    }

    /// The RTCP authentication tag length in bytes: 80 bits for both suites.
    pub fn rtcp_tag_len(self) -> usize {
        10
    }
}

/// The master key and salt of one direction of one media stream.
///
/// `Debug` prints the suite only, never the key or salt. The key and salt are zeroed on drop. Those
/// of SDES are copied from and to an [`InlineKey`], which is zeroed on drop as well, but the text of
/// the descriptions that carried them is not.
#[derive(PartialEq, Eq)]
pub struct SrtpKeys {
    pub suite: SrtpSuite,
    pub master_key: [u8; 16],
    pub master_salt: [u8; 14],
}

impl Drop for SrtpKeys {
    fn drop(&mut self) {
        wipe(&mut self.master_key);
        wipe(&mut self.master_salt);
    }
}

/// Zeroes `bytes` with writes the compiler may not remove as dead stores.
fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, aligned, exclusive reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

impl fmt::Debug for SrtpKeys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SrtpKeys")
            .field("suite", &self.suite)
            .finish_non_exhaustive()
    }
}

/// Why a packet was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SrtpError {
    /// Too short, not version 2, or its header runs past its end.
    Malformed,
    /// The authentication tag does not match.
    AuthFailed,
    /// The packet index was already received (RFC 3711 §3.3.2).
    Replayed,
    /// The packet index is behind the replay window (RFC 3711 §3.3.2).
    TooOld,
    /// The sender ran out of packet indexes for this master key (RFC 3711 §9.2).
    IndexExhausted,
    /// The sender already used this packet index, or a later one, for this SSRC: sending it
    /// again would reuse keystream (RFC 3711 §9.1).
    IndexReused,
}

impl fmt::Display for SrtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "malformed packet",
            Self::AuthFailed => "authentication failed",
            Self::Replayed => "replayed packet",
            Self::TooOld => "packet older than the replay window",
            Self::IndexExhausted => "packet index exhausted for this key",
            Self::IndexReused => "packet index already sent",
        })
    }
}

impl std::error::Error for SrtpError {}

/// One direction of SRTP and SRTCP under one master key. Keeps per-SSRC state: the rollover
/// counter, the replay window and the SRTCP index. Every call works in place; on error the
/// buffer and the state are unchanged.
pub trait SrtpSession: Send {
    /// Encrypts and authenticates an RTP packet, appending the tag.
    fn protect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// Checks and decrypts an SRTP packet, removing the tag.
    fn unprotect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// Encrypts and authenticates an RTCP packet, appending the E-bit, index and tag.
    fn protect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// Checks and decrypts an SRTCP packet, removing the index and tag.
    fn unprotect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError>;
    /// The session that follows this one when the stream goes on under other keys. Its rollover
    /// counters and SRTCP indexes go on from this one's (RFC 3711 §3.3.1 and §3.4). As some
    /// senders start the rollover counter again, one of 0 is taken as well from a sender that
    /// has not been heard under the new keys.
    fn rekeyed(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession>;
}

/// The SRTP implementation, supplied by a plugin.
pub trait SrtpProvider: Send + Sync + 'static {
    /// A session for one direction keyed with `keys`.
    fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession>;
    /// Fresh keys from a cryptographically secure random source. The Core has none of its own.
    fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys>;
}

/// Whether calls encrypt their media.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MediaEncryption {
    /// Plain RTP.
    #[default]
    Off,
    /// SRTP with a far end that can, plain RTP with one that cannot. Whoever can change the
    /// signalling on the way, such as a SIP proxy, can make such a call plain.
    Optional,
    /// SRTP or no call: a far end without it is refused, and nothing goes out in the clear.
    Required,
}

/// How our offers ask to agree on the SRTP keys. A client that has what DTLS needs answers either.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeyExchange {
    /// In the session description (RFC 4568), which only TLS keeps from others.
    #[default]
    Sdes,
    /// By a DTLS handshake on the media path (RFC 5764): no proxy sees them.
    Dtls,
}

/// Why a client cannot encrypt its media as asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaEncryptionError {
    /// The signalling is not over TLS, so anyone on the way could read or change the keys, or the
    /// fingerprints.
    NeedsTls,
    /// DTLS was asked for without a DTLS implementation.
    NoDtls,
}

impl fmt::Display for MediaEncryptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NeedsTls => "media encryption needs SIP over TLS",
            Self::NoDtls => "no DTLS provider for DTLS-SRTP",
        })
    }
}

impl std::error::Error for MediaEncryptionError {}

/// The plugins that encrypt media, in a type that can sit in a `Debug` one.
#[derive(Clone)]
pub(crate) struct Srtp {
    pub(crate) srtp: Arc<dyn SrtpProvider>,
    pub(crate) dtls: Option<Arc<dyn DtlsProvider>>,
}

impl fmt::Debug for Srtp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Srtp(..)")
    }
}

impl Srtp {
    /// A key of ours for one stream's session description.
    pub(crate) fn inline_key(&self) -> io::Result<InlineKey> {
        let keys = self.srtp.generate_keys(SrtpSuite::AesCm128HmacSha1_80)?;
        Ok(InlineKey {
            master_key: keys.master_key,
            master_salt: keys.master_salt,
        })
    }
}

/// What a stream's datagrams go through between the RTP stack and the socket.
pub(crate) struct Protection {
    srtp: Option<Srtp>,
    state: State,
    /// There will be no keys: the call has to end.
    failed: bool,
    /// A handshake has given keys since [`Protection::take_new_keys`] was last called.
    new_keys: bool,
    /// See [`Protection::share_port`].
    muxed: bool,
}

enum State {
    /// Plain RTP was agreed.
    Plain,
    Srtp {
        agreed: NegotiatedCrypto,
        ours: Box<dyn SrtpSession>,
        theirs: Box<dyn SrtpSession>,
        /// Their key before the last change, until a packet under the new one has come: both are
        /// in use for a while (RFC 4568 section 7.1.4).
        previous: Option<Box<dyn SrtpSession>>,
    },
    Dtls(DtlsPath),
    /// Keys were agreed but there are none: nothing passes, in or out.
    Blocked,
}

/// A stream whose keys come from a DTLS handshake.
struct DtlsPath {
    peer: DtlsPeer,
    /// The far end's address: the handshake is with nobody else.
    remote: SocketAddr,
    handshake: Box<dyn DtlsHandshake>,
    deadline: Instant,
    /// Ours and theirs. Nothing passes before they are there.
    sessions: Option<[Box<dyn SrtpSession>; 2]>,
    /// For how long we have listened, and heard nothing, since the far end last sent, was told by a
    /// re-INVITE that it is to send, acknowledged our answer to its own, or got the keys for it.
    silence: Duration,
    /// When that was last counted, or began.
    looked: Instant,
    /// As in [`StreamKeys`].
    patience: Option<Duration>,
    /// We hold the call, or are about to.
    held: bool,
    /// The re-INVITE of our hold is out, and has already let the far end begin anew.
    hold_is_out: bool,
    /// The last DTLS datagram that came meanwhile.
    kept: Option<Vec<u8>>,
    /// Until when silence of the far end means that it has lost the association.
    watched_until: Option<Instant>,
    /// As in [`StreamKeys`], until [`Protection::acknowledged`].
    unacknowledged: bool,
    /// A handshake that we began anew, as the client, and its deadline. It takes the place of
    /// the other if it gives keys, and until then changes nothing.
    renewal: Option<(Box<dyn DtlsHandshake>, Instant)>,
}

/// The keys of a stream after a re-INVITE.
#[derive(Debug, Clone)]
pub(crate) struct StreamKeys {
    pub(crate) agreed: AgreedKeys,
    /// If the far end is to send: how long it may be silent before we take it to have lost its DTLS
    /// association.
    pub(crate) patience: Option<Duration>,
    /// We hold the call.
    pub(crate) held: bool,
    /// They are our answer to a re-INVITE of the far end, which may not have it yet.
    pub(crate) unacknowledged: bool,
}

impl DtlsPath {
    /// Begin anew if the far end is silent since a re-INVITE that has it send; since its ACK, if the
    /// re-INVITE was its own. Asterisk, without
    /// ICE, forgets the association with each re-INVITE, though it says `connection:existing`; as
    /// the server it then waits for a hello, and can send nothing.
    ///
    /// To be called when what waits in the socket has been read. Even so a look that comes late says
    /// that we stood still, not that the far end was silent: we may not know yet of what came just
    /// now. So the time before it counts for no more than one packet that is missing.
    fn look_for_loss(&mut self, dtls: &dyn DtlsProvider, now: Instant) {
        let since = now.saturating_duration_since(self.looked);
        self.looked = now;
        let Some(patience) = self.patience else {
            return;
        };
        self.silence += since.min(patience / LOST);
        let lost = self.silence > patience && self.watched_until.is_some_and(|until| now < until);
        if lost && self.peer.active && self.sessions.is_some() && self.renewal.is_none() {
            self.watched_until = None;
            self.renewal = dtls
                .handshake(DtlsRole::Client, &self.peer.fingerprint)
                .ok()
                .map(|handshake| (handshake, now + HANDSHAKE_LIMIT));
        }
    }

    /// The far end has sent something now, or is to send, and can, from now on.
    fn heard(&mut self) {
        self.silence = Duration::ZERO;
        self.looked = Instant::now();
    }
}

/// What a datagram on the RTP socket is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Arrived {
    Rtp,
    Rtcp,
    Dtls,
}

impl Protection {
    /// For a stream whose far end is at `remote`.
    pub(crate) fn new(
        agreed: Option<&AgreedKeys>,
        srtp: Option<&Srtp>,
        remote: SocketAddr,
    ) -> Protection {
        let mut protection = Protection {
            srtp: srtp.cloned(),
            state: State::Plain,
            failed: false,
            new_keys: false,
            muxed: false,
        };
        if let Some(agreed) = agreed {
            protection.rekey(agreed, false, remote);
        }
        protection
    }

    /// We are about to put the far end on hold, or that has failed. From here on, and not only from
    /// its answer: it may begin anew, and forget our address, before it answers.
    pub(crate) fn holding(&mut self, held: bool) {
        if let State::Dtls(path) = &mut self.state {
            path.held = held;
            path.hold_is_out = held;
            if held {
                path.handshake.may_begin_anew();
            }
        }
    }

    /// Go on as `new` says after a re-INVITE, with the far end at `remote`. `moved` says that it is
    /// at another address now, so that nothing under its old key is from there.
    pub(crate) fn reinvited(&mut self, new: &StreamKeys, moved: bool, remote: SocketAddr) {
        // Each association has its own deadline.
        let association = |state: &State| match state {
            State::Dtls(path) => Some(path.deadline),
            _ => None,
        };
        let before = association(&self.state);
        self.rekey(&new.agreed, moved, remote);
        let kept = association(&self.state) == before;
        if let State::Dtls(path) = &mut self.state {
            // One new handshake for each re-INVITE, and none beside that of a new association.
            if !std::mem::take(&mut path.hold_is_out) && kept {
                path.handshake.may_begin_anew();
            }
            path.heard();
            path.patience = new.patience;
            path.held = new.held;
            // It may have forgotten a hello of ours that it has not answered yet.
            path.renewal = None;
            path.unacknowledged = new.unacknowledged;
            path.watched_until = (!new.unacknowledged).then(|| path.looked + LOST_WITHIN);
        }
    }

    /// The far end has our answer to its re-INVITE. Asterisk loses the association when it reads
    /// that answer: a hello of ours that came before would be lost with it, and there is no other.
    pub(crate) fn acknowledged(&mut self) {
        if let State::Dtls(path) = &mut self.state
            && std::mem::take(&mut path.unacknowledged)
        {
            path.heard();
            path.watched_until = Some(path.looked + LOST_WITHIN);
        }
    }

    fn rekey(&mut self, new: &AgreedKeys, moved: bool, remote: SocketAddr) {
        match new {
            AgreedKeys::Sdes(new) => self.rekey_sdes(new, moved),
            AgreedKeys::Dtls(new) => self.associate(new, moved, remote),
        }
    }

    /// Have a handshake with `peer`, unless there was or is one: the same certificate, role and
    /// address are the same association (RFC 5763 section 6.6). A far end on hold may name no
    /// address; it has not moved. With ICE it never has: `moved` is false, whatever `remote` is.
    fn associate(&mut self, peer: &DtlsPeer, moved: bool, remote: SocketAddr) {
        if let State::Dtls(path) = &mut self.state
            && path.peer == *peer
            && (!moved || path.remote == remote || remote.ip().is_unspecified())
        {
            if !remote.ip().is_unspecified() {
                path.remote = remote;
            }
            return;
        }
        let role = match peer.active {
            true => DtlsRole::Client,
            false => DtlsRole::Server,
        };
        let dtls = self.srtp.as_ref().and_then(|srtp| srtp.dtls.as_ref());
        let handshake = dtls
            .ok_or_else(|| io::Error::other("no DTLS implementation"))
            .and_then(|dtls| dtls.handshake(role, &peer.fingerprint));
        self.state = match handshake {
            Ok(handshake) => State::Dtls(DtlsPath {
                peer: peer.clone(),
                remote,
                handshake,
                deadline: Instant::now() + HANDSHAKE_LIMIT,
                sessions: None,
                silence: Duration::ZERO,
                looked: Instant::now(),
                patience: None,
                held: false,
                hold_is_out: false,
                kept: None,
                watched_until: None,
                unacknowledged: false,
                renewal: None,
            }),
            Err(e) => {
                tracing::error!("DTLS cannot begin: {e}");
                self.failed = true;
                State::Blocked
            }
        };
    }

    /// RTCP has the port of RTP from now on, or one of its own: what was agreed last. Returns
    /// whether that is a change.
    pub(crate) fn share_port(&mut self, muxed: bool) -> bool {
        std::mem::replace(&mut self.muxed, muxed) != muxed
    }

    /// Whether RTCP shares the port of RTP. With DTLS it always does.
    pub(crate) fn is_muxed(&self) -> bool {
        self.muxed || matches!(self.state, State::Dtls(_))
    }

    /// Whether packets can go out: not while a handshake is to give the keys.
    pub(crate) fn is_ready(&self) -> bool {
        !matches!(&self.state, State::Dtls(path) if path.sessions.is_none())
    }

    /// There are no keys and there will be none: the call has to end (RFC 5763 section 5).
    pub(crate) fn has_failed(&self) -> bool {
        self.failed
    }

    /// Whether a handshake has given keys since the last call of this.
    pub(crate) fn take_new_keys(&mut self) -> bool {
        std::mem::take(&mut self.new_keys)
    }

    /// What `datagram`, which came on the RTP socket, is (RFC 7983, RFC 5761 section 4).
    pub(crate) fn kind_of(&self, datagram: &[u8]) -> Arrived {
        match datagram {
            _ if !self.is_muxed() => Arrived::Rtp,
            [20..=63, ..] => Arrived::Dtls,
            [_, 192..=223, ..] => Arrived::Rtcp,
            _ => Arrived::Rtp,
        }
    }

    /// Go on with the handshake, with a datagram and where it came from, or without one: to be
    /// called every 20 ms or so, once what waits in the socket has been read. Returns what to send
    /// now, and where to. With ICE only what comes from the far end that it knows may be given to
    /// this, and nothing begins before it has found the way: `reach` has it. When ICE gives up,
    /// so does this.
    pub(crate) fn handshake(
        &mut self,
        arrived: Option<(&[u8], SocketAddr)>,
        reach: Reach,
        now: Instant,
    ) -> Vec<(Vec<u8>, SocketAddr)> {
        let (State::Dtls(path), Some(srtp)) = (&mut self.state, &self.srtp) else {
            return Vec::new();
        };
        let datagram = match arrived {
            Some((datagram, from)) if reach.ice || from == path.remote => Some(datagram),
            Some(_) => return Vec::new(),
            None => None,
        };
        let Some(to) = reach.to else {
            // The far end may have its way before we have ours.
            if let Some(datagram) = datagram {
                path.kept = Some(datagram.to_vec());
            }
            path.looked = now;
            if path.sessions.is_none() {
                path.deadline = now + HANDSHAKE_LIMIT;
                if reach.given_up {
                    tracing::warn!("no SRTP keys: no way to the far end for the handshake");
                    self.state = State::Blocked;
                    self.failed = true;
                }
            }
            return Vec::new();
        };
        // A far end that begins anew on being held may be deaf until it is resumed: Asterisk has no
        // address for its answers till then, and says them again only after ever longer waits. So
        // it is answered then.
        if path.held && path.sessions.is_some() {
            if let Some(datagram) = datagram {
                path.kept = Some(datagram.to_vec());
            }
            return Vec::new();
        }
        let kept = path.kept.take();
        let datagram = datagram.or(kept.as_deref());
        let remote = if reach.ice { to } else { path.remote };
        let to_remote = |out: Vec<Vec<u8>>| out.into_iter().map(|d| (d, remote)).collect();
        // With ICE the association lives on, in Asterisk too. It may be silent because the phone at its
        // other side is, and at a hello that it does not expect it restarts the stream to that one.
        if arrived.is_none()
            && !reach.ice
            && let Some(dtls) = &srtp.dtls
        {
            path.look_for_loss(dtls.as_ref(), now);
        }
        if let Some((renewal, deadline)) = &mut path.renewal {
            let step = renewal.step(datagram);
            match step.outcome {
                Some(Ok(DtlsKeys { ours, theirs })) => {
                    path.sessions = Some([srtp.srtp.session(&ours), srtp.srtp.session(&theirs)]);
                    if let Some((renewed, _)) = path.renewal.take() {
                        path.handshake = renewed;
                    }
                    self.new_keys = true;
                }
                Some(Err(_)) => path.renewal = None,
                None if now >= *deadline => path.renewal = None,
                None => {}
            }
            return to_remote(step.outgoing);
        }
        let step = path.handshake.step(datagram);
        let failure = match step.outcome {
            Some(Ok(DtlsKeys { ours, theirs })) => {
                path.sessions = Some([srtp.srtp.session(&ours), srtp.srtp.session(&theirs)]);
                // It could not send before.
                path.heard();
                self.new_keys = true;
                None
            }
            Some(Err(e)) => Some(e.to_string()),
            None if path.sessions.is_none() && now >= path.deadline => {
                Some("no DTLS handshake in time".to_string())
            }
            None => None,
        };
        if let Some(why) = failure {
            tracing::warn!(%remote, "no SRTP keys: {why}");
            self.state = State::Blocked;
            self.failed = true;
        }
        to_remote(step.outgoing)
    }

    /// Go on with the keys of `new`. A key that stays keeps its session, and so its packet
    /// counters: a new session under an old key would use its keystream again (RFC 3711 section
    /// 9.1).
    fn rekey_sdes(&mut self, new: &NegotiatedCrypto, moved: bool) {
        let Some(srtp) = self.srtp.as_ref().map(|srtp| &srtp.srtp) else {
            tracing::error!("encrypted media was agreed without an SRTP implementation");
            self.state = State::Blocked;
            return;
        };
        let keys = |key: &InlineKey| SrtpKeys {
            suite: match new.suite {
                CryptoSuite::AesCm128HmacSha1_80 => SrtpSuite::AesCm128HmacSha1_80,
                CryptoSuite::AesCm128HmacSha1_32 => SrtpSuite::AesCm128HmacSha1_32,
            },
            master_key: key.master_key,
            master_salt: key.master_salt,
        };
        // A far end that has moved may not know the counters: they start again on both sides
        // (RFC 4568 section 7.1.4).
        let next = |old: &dyn SrtpSession, key: &InlineKey| match moved {
            true => srtp.session(&keys(key)),
            false => old.rekeyed(&keys(key)),
        };
        let State::Srtp {
            agreed,
            ours,
            theirs,
            previous,
        } = &mut self.state
        else {
            self.state = State::Srtp {
                agreed: new.clone(),
                ours: srtp.session(&keys(&new.local)),
                theirs: srtp.session(&keys(&new.remote)),
                previous: None,
            };
            return;
        };
        let same_suite = agreed.suite == new.suite;
        if !same_suite || agreed.local != new.local {
            *ours = next(ours.as_ref(), &new.local);
        }
        if !same_suite || agreed.remote != new.remote {
            let new = next(theirs.as_ref(), &new.remote);
            let old = std::mem::replace(theirs, new);
            *previous = (!moved).then_some(old);
        } else if moved {
            *previous = None;
        }
        *agreed = new.clone();
    }

    /// The call is encrypted now, and this stream has no keys: nothing plain goes out or comes in.
    pub(crate) fn end_plain(&mut self) {
        if matches!(self.state, State::Plain) {
            self.state = State::Blocked;
        }
    }

    /// `packet` as it goes on the wire, once per packet: `None` when it must not go out.
    pub(crate) fn seal_rtp(&mut self, packet: Vec<u8>) -> Option<Vec<u8>> {
        self.pass(packet, true, |session, packet| session.protect_rtp(packet))
    }

    pub(crate) fn seal_rtcp(&mut self, packet: Vec<u8>) -> Option<Vec<u8>> {
        self.pass(packet, true, |session, packet| session.protect_rtcp(packet))
    }

    /// The packet in `datagram`: `None` for one that is not from the holder of the peer's key,
    /// or was here before.
    pub(crate) fn open_rtp(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        let packet = self.pass(datagram.to_vec(), false, |session, packet| {
            session.unprotect_rtp(packet)
        })?;
        if let State::Dtls(path) = &mut self.state {
            path.heard();
        }
        Some(packet)
    }

    pub(crate) fn open_rtcp(&mut self, datagram: &[u8]) -> Option<Vec<u8>> {
        self.pass(datagram.to_vec(), false, |session, packet| {
            session.unprotect_rtcp(packet)
        })
    }

    fn pass(
        &mut self,
        mut packet: Vec<u8>,
        outgoing: bool,
        change: impl Fn(&mut dyn SrtpSession, &mut Vec<u8>) -> Result<(), SrtpError>,
    ) -> Option<Vec<u8>> {
        let result = match &mut self.state {
            State::Plain => return Some(packet),
            State::Blocked => return None,
            State::Dtls(DtlsPath { sessions, .. }) => match sessions {
                Some([ours, _]) if outgoing => change(ours.as_mut(), &mut packet),
                Some([_, theirs]) => change(theirs.as_mut(), &mut packet),
                None => return None,
            },
            State::Srtp { ours, .. } if outgoing => change(ours.as_mut(), &mut packet),
            State::Srtp {
                theirs, previous, ..
            } => match (change(theirs.as_mut(), &mut packet), &mut *previous) {
                (Ok(()), _) => {
                    *previous = None;
                    Ok(())
                }
                // A packet that is refused is left as it came.
                (Err(_), Some(old)) => change(old.as_mut(), &mut packet),
                (refused, None) => refused,
            },
        };
        match result {
            Ok(()) => Some(packet),
            Err(e) => {
                tracing::debug!(outgoing, "SRTP packet dropped: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dtls::DtlsStep;

    #[test]
    fn srtp_keys_debug_prints_no_key_bytes() {
        let keys = SrtpKeys {
            suite: SrtpSuite::AesCm128HmacSha1_80,
            master_key: [0xAB; 16],
            master_salt: [0xCD; 14],
        };
        let shown = format!("{keys:?}");
        assert_eq!(shown, "SrtpKeys { suite: AesCm128HmacSha1_80, .. }");
    }

    struct Refusing;
    impl SrtpProvider for Refusing {
        fn session(&self, _: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(Refusing)
        }
        fn generate_keys(&self, _: SrtpSuite) -> io::Result<SrtpKeys> {
            Err(io::Error::other("no randomness"))
        }
    }
    impl SrtpSession for Refusing {
        fn protect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::IndexExhausted)
        }
        fn unprotect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::AuthFailed)
        }
        fn protect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::IndexExhausted)
        }
        fn unprotect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Err(SrtpError::AuthFailed)
        }
        fn rekeyed(&self, _: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(Refusing)
        }
    }

    #[test]
    fn a_packet_that_cannot_be_encrypted_or_checked_goes_nowhere() {
        let key = InlineKey {
            master_key: [1; 16],
            master_salt: [2; 14],
        };
        let agreed = AgreedKeys::Sdes(NegotiatedCrypto {
            suite: CryptoSuite::AesCm128HmacSha1_80,
            local: key.clone(),
            remote: key,
        });
        let remote = "127.0.0.1:5000".parse().unwrap();
        let srtp = Srtp {
            srtp: Arc::new(Refusing),
            dtls: None,
        };
        for srtp in [Some(&srtp), None] {
            let mut protection = Protection::new(Some(&agreed), srtp, remote);
            assert_eq!(protection.seal_rtp(vec![0x80; 172]), None);
            assert_eq!(protection.seal_rtcp(vec![0x80; 60]), None);
            assert_eq!(protection.open_rtp(&[0x80; 172]), None);
            assert_eq!(protection.open_rtcp(&[0x80; 60]), None);
        }
        assert!(srtp.inline_key().is_err());
        let mut plain = Protection::new(None, None, remote);
        assert_eq!(plain.seal_rtp(vec![7; 9]), Some(vec![7; 9]));
        assert_eq!(plain.open_rtcp(&[7; 9]), Some(vec![7; 9]));
    }

    /// A session that takes everything, and a DTLS client whose hello any datagram answers.
    struct Agreeing;
    impl SrtpProvider for Agreeing {
        fn session(&self, _: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(Agreeing)
        }
        fn generate_keys(&self, _: SrtpSuite) -> io::Result<SrtpKeys> {
            Err(io::Error::other("no randomness"))
        }
    }
    impl SrtpSession for Agreeing {
        fn protect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Ok(())
        }
        fn unprotect_rtp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Ok(())
        }
        fn protect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Ok(())
        }
        fn unprotect_rtcp(&mut self, _: &mut Vec<u8>) -> Result<(), SrtpError> {
            Ok(())
        }
        fn rekeyed(&self, _: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(Agreeing)
        }
    }
    impl DtlsProvider for Agreeing {
        fn fingerprint(&self) -> [u8; 32] {
            [1; 32]
        }
        fn handshake(&self, _: DtlsRole, _: &[u8; 32]) -> io::Result<Box<dyn DtlsHandshake>> {
            Ok(Box::new(Hello { answered: false }))
        }
    }
    struct Hello {
        answered: bool,
    }
    impl DtlsHandshake for Hello {
        fn step(&mut self, datagram: Option<&[u8]>) -> DtlsStep {
            let keys = || SrtpKeys {
                suite: SrtpSuite::AesCm128HmacSha1_80,
                master_key: [1; 16],
                master_salt: [2; 14],
            };
            let outcome = datagram.filter(|_| !self.answered).map(|_| {
                Ok(DtlsKeys {
                    ours: keys(),
                    theirs: keys(),
                })
            });
            self.answered |= outcome.is_some();
            DtlsStep {
                outgoing: if self.answered {
                    vec![]
                } else {
                    vec![vec![22]]
                },
                outcome,
            }
        }
        fn may_begin_anew(&mut self) {}
    }

    /// Without ICE the address in the description is the way.
    const HERE: Reach = Reach {
        to: Some(SocketAddr::new(
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
            5000,
        )),
        ice: false,
        given_up: false,
    };

    /// A stream just after a re-INVITE that has the far end send, with or without its first keys.
    fn reinvited(has_keys: bool) -> Protection {
        let agreed = AgreedKeys::Dtls(DtlsPeer {
            fingerprint: [2; 32],
            active: true,
        });
        let remote = "127.0.0.1:5000".parse().unwrap();
        let srtp = Srtp {
            srtp: Arc::new(Agreeing),
            dtls: Some(Arc::new(Agreeing)),
        };
        let mut protection = Protection::new(Some(&agreed), Some(&srtp), remote);
        if has_keys {
            protection.handshake(Some((&[22], remote)), HERE, Instant::now());
        }
        assert_eq!(protection.is_ready(), has_keys);
        let keys = StreamKeys {
            agreed,
            patience: Some(AUDIO_LOST_AFTER),
            held: false,
            unacknowledged: false,
        };
        protection.reinvited(&keys, false, remote);
        protection
    }

    /// The looks at the handshake come late when the process stood still. What the far end sent
    /// meanwhile is in the socket, and nobody says that it is read before the look.
    #[test]
    fn packets_that_waited_while_we_stood_still_are_no_silence() {
        let mut protection = reinvited(true);
        let begin = Instant::now();
        for second in 1..5 {
            let late = begin + Duration::from_secs(1) * second;
            assert_eq!(
                protection.handshake(None, HERE, late),
                [],
                "second {second}"
            );
            assert!(protection.open_rtp(&[0x80; 172]).is_some());
        }
    }

    /// The time for the handshake begins when there is a way for it. It is over when it is clear that
    /// there will be none.
    #[test]
    fn without_a_way_the_handshake_has_no_limit_until_ice_gives_up() {
        let mut protection = reinvited(false);
        let begin = Instant::now();
        let at = |seconds| begin + Duration::from_secs(seconds);
        let mut reach = Reach {
            to: None,
            ice: true,
            given_up: false,
        };
        for second in 1..=30 {
            assert_eq!(protection.handshake(None, reach, at(second)), []);
        }
        // A way that is found this late still has the whole time.
        assert_ne!(protection.handshake(None, HERE, at(31)), []);
        assert!(!protection.has_failed());
        reach.given_up = true;
        assert_eq!(protection.handshake(None, reach, at(32)), []);
        assert!(protection.has_failed());
    }

    /// A far end cannot send before there are keys, however long the handshake takes.
    #[test]
    fn a_long_handshake_is_no_silence() {
        let remote = "127.0.0.1:5000".parse().unwrap();
        let mut protection = reinvited(false);
        let begin = Instant::now();
        let at = |ms| begin + Duration::from_millis(ms);
        for look in 1..=10 {
            let hello = protection.handshake(None, HERE, at(20 * look));
            assert_eq!(hello, [(vec![22], remote)]);
        }
        assert_eq!(
            protection.handshake(Some((&[22], remote)), HERE, at(205)),
            []
        );
        assert!(protection.is_ready());
        assert_eq!(protection.handshake(None, HERE, at(220)), []);
    }

    /// The far end may lose the association only when it has our answer to its re-INVITE.
    #[test]
    fn silence_counts_from_the_ack_of_our_answer() {
        let mut protection = reinvited(true);
        let State::Dtls(path) = &protection.state else {
            panic!("no DTLS");
        };
        let keys = StreamKeys {
            agreed: AgreedKeys::Dtls(path.peer.clone()),
            patience: Some(AUDIO_LOST_AFTER),
            held: false,
            unacknowledged: true,
        };
        let remote = path.remote;
        protection.reinvited(&keys, false, remote);
        let look_from = |protection: &mut Protection, begin: Instant, looks: u32| {
            let times = (1..=looks).map(|n| begin + Duration::from_millis(20) * n);
            times
                .take_while(|now| protection.handshake(None, HERE, *now).is_empty())
                .count()
        };
        let begin = Instant::now();
        assert_eq!(look_from(&mut protection, begin, 500), 500);
        protection.acknowledged();
        assert_eq!(look_from(&mut protection, Instant::now(), 500), 3);
        // One that comes again, or for nothing, brings no other.
        protection.acknowledged();
        if let State::Dtls(path) = &mut protection.state {
            path.renewal = None;
        }
        assert_eq!(look_from(&mut protection, Instant::now(), 500), 500);
    }

    /// Its packets may wait behind a datagram of the handshake: only the next look tells.
    #[test]
    fn a_datagram_of_the_handshake_is_no_silence() {
        let remote = "127.0.0.1:5000".parse().unwrap();
        let mut protection = reinvited(true);
        let begin = Instant::now();
        let at = |ms| begin + Duration::from_millis(ms);
        for look in 1..=3 {
            assert_eq!(protection.handshake(None, HERE, at(20 * look)), []);
        }
        assert_eq!(
            protection.handshake(Some((&[22], remote)), HERE, at(80)),
            []
        );
        assert_eq!(
            protection.handshake(None, HERE, at(80)),
            [(vec![22], remote)]
        );
    }

    /// A far end that is silent while we listen has lost the association, though we stood still
    /// before or look seldom, as the video does while it is busy with a picture.
    #[test]
    fn silence_while_we_listen_begins_a_handshake() {
        let (audio, video) = (AUDIO_LOST_AFTER, VIDEO_LOST_AFTER);
        for (patience, first, step, looks) in [
            (audio, 20, 20, 3),
            (audio, 1000, 20, 3),
            (audio, 90, 90, 3),
            (video, 30, 30, 6),
            (video, 1000, 30, 5),
            (video, 460, 460, 3),
        ] {
            let mut protection = reinvited(true);
            if let State::Dtls(path) = &mut protection.state {
                path.patience = Some(patience);
            }
            let begin = Instant::now();
            let times = (0..20).map(|n| begin + Duration::from_millis(first + n * step));
            let quiet = times.take_while(|now| protection.handshake(None, HERE, *now).is_empty());
            assert_eq!(
                quiet.count(),
                looks,
                "{patience:?}: {first} ms, then every {step} ms"
            );
        }
    }

    /// With ICE the association lives on, in Asterisk too: the far end may be silent because the one
    /// that it is in a call with changes its network, and our hello would disturb it.
    #[test]
    fn with_ice_silence_begins_no_handshake() {
        let reach = Reach { ice: true, ..HERE };
        let mut protection = reinvited(true);
        let begin = Instant::now();
        let times = (1..=250).map(|n| begin + Duration::from_millis(20) * n);
        let quiet = times.take_while(|now| protection.handshake(None, reach, *now).is_empty());
        assert_eq!(quiet.count(), 250);
    }

    #[test]
    fn wipe_zeroes_every_byte() {
        let mut bytes = [0xA5u8; 30];
        wipe(&mut bytes);
        assert_eq!(bytes, [0u8; 30]);
    }

    #[test]
    fn the_32_suite_keeps_an_80_bit_srtcp_tag() {
        assert_eq!(SrtpSuite::AesCm128HmacSha1_32.rtp_tag_len(), 4);
        assert_eq!(SrtpSuite::AesCm128HmacSha1_32.rtcp_tag_len(), 10);
        assert_eq!(SrtpSuite::AesCm128HmacSha1_80.rtp_tag_len(), 10);
    }
}

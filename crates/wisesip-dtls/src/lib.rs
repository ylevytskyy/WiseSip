//! The DTLS 1.2 handshake of DTLS-SRTP (RFC 5764) on OpenSSL, behind the Core's
//! [`DtlsProvider`]. Nothing here prints key material.

use foreign_types::ForeignTypeRef;
use openssl::{
    asn1::Asn1Time,
    bn::{BigNum, MsbOption},
    ec::{EcGroup, EcKey},
    error::ErrorStack,
    hash::MessageDigest,
    nid::Nid,
    pkey::PKey,
    srtp::SrtpProfileId,
    ssl::{
        ErrorCode, Ssl, SslContext, SslMethod, SslOptions, SslRef, SslSessionCacheMode, SslStream,
        SslVerifyMode, SslVersion,
    },
    x509::{X509, X509NameBuilder, X509Ref},
};
use std::{
    ffi::{c_uint, c_void},
    fmt,
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use wisesip_core::{
    SrtpSuite,
    dtls::{
        DtlsError, DtlsHandshake, DtlsKeys, DtlsProvider, DtlsRole, DtlsStep, EXPORTER_LABEL,
        Fingerprint,
    },
};
use zeroize::Zeroizing;

/// The largest datagram of a handshake: it passes any path that carries media.
const MTU: u32 = 1200;

/// Suites with forward secrecy and an AEAD, for certificates of either kind.
const CIPHERS: &str = "ECDHE+AESGCM:ECDHE+CHACHA20";

/// In the order that we prefer.
const SRTP_PROFILES: &str = "SRTP_AES128_CM_SHA1_80:SRTP_AES128_CM_SHA1_32";

/// How long our certificate is valid. The far end knows it by its fingerprint.
const VALID_FROM: &str = "20200101000000Z";
const VALID_DAYS: u32 = 365;

/// DTLS on OpenSSL, with a self-signed certificate made for this value.
pub struct OpensslDtls {
    context: SslContext,
    fingerprint: Fingerprint,
}

impl fmt::Debug for OpensslDtls {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("OpensslDtls(..)")
    }
}

impl OpensslDtls {
    /// Make a key and a certificate.
    pub fn new() -> io::Result<OpensslDtls> {
        let curve = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1)?;
        let key = PKey::from_ec_key(EcKey::generate(&curve)?)?;

        let mut serial = BigNum::new()?;
        serial.rand(127, MsbOption::MAYBE_ZERO, false)?;
        let serial = serial.to_asn1_integer()?;
        // The name says nothing about the user: a far end reads it.
        let mut name = X509NameBuilder::new()?;
        name.append_entry_by_nid(Nid::COMMONNAME, "WiseSip")?;
        let name = name.build();
        let mut cert = X509::builder()?;
        cert.set_version(2)?;
        cert.set_serial_number(&serial)?;
        cert.set_subject_name(&name)?;
        cert.set_issuer_name(&name)?;
        // Long ago, for a far end whose clock is behind.
        cert.set_not_before(&*Asn1Time::from_str(VALID_FROM)?)?;
        cert.set_not_after(&*Asn1Time::days_from_now(VALID_DAYS)?)?;
        cert.set_pubkey(&key)?;
        cert.sign(&key, MessageDigest::sha256())?;
        let cert = cert.build();

        let mut context = SslContext::builder(SslMethod::dtls())?;
        context.set_min_proto_version(Some(SslVersion::DTLS1_2))?;
        context.set_max_proto_version(Some(SslVersion::DTLS1_2))?;
        context.set_cipher_list(CIPHERS)?;
        context.set_tlsext_use_srtp(SRTP_PROFILES)?;
        // Every handshake is a full one: no session goes on in another.
        context.set_session_cache_mode(SslSessionCacheMode::OFF);
        context.set_options(
            SslOptions::NO_TICKET | SslOptions::NO_RENEGOTIATION | SslOptions::NO_QUERY_MTU,
        );
        context.set_certificate(&cert)?;
        context.set_private_key(&key)?;
        context.check_private_key()?;
        Ok(OpensslDtls {
            context: context.build(),
            fingerprint: fingerprint_of(&cert)?,
        })
    }
}

/// How long to wait for an answer before a flight is sent again, in microseconds: the first time,
/// and at most. RFC 6347 section 4.2.4.1 has 1 s and 60 s, and leaves less to applications that
/// cannot wait: here media does. OpenSSL gives up at the 13th time, more than 10 s after the first.
const FIRST_WAIT: c_uint = 100_000;
const LONGEST_WAIT: c_uint = 1_000_000;

/// The wait after one of `last` microseconds, or the first one after 0.
extern "C" fn next_wait(_: *mut c_void, last: c_uint) -> c_uint {
    match last {
        0 => FIRST_WAIT,
        last => last.saturating_mul(2).min(LONGEST_WAIT),
    }
}

/// Set the retransmission timer, for which the `openssl` crate has no function.
fn say_again_soon(ssl: &SslRef) {
    unsafe extern "C" {
        // ssl.h; the callback takes the `SSL *`, which ours ignores.
        fn DTLS_set_timer_cb(
            ssl: *mut c_void,
            callback: Option<extern "C" fn(*mut c_void, c_uint) -> c_uint>,
        );
    }
    // SAFETY: the pointer is of a live SSL made with the DTLS method, and OpenSSL only stores the
    // callback, a function that touches nothing but its number.
    unsafe { DTLS_set_timer_cb(ssl.as_ptr().cast(), Some(next_wait)) }
}

fn fingerprint_of(cert: &X509Ref) -> Result<Fingerprint, ErrorStack> {
    let mut fingerprint = [0; 32];
    fingerprint.copy_from_slice(&cert.digest(MessageDigest::sha256())?);
    Ok(fingerprint)
}

fn is_the_one(cert: Option<&X509Ref>, announced: &Fingerprint) -> bool {
    cert.is_some_and(|cert| fingerprint_of(cert).is_ok_and(|found| found == *announced))
}

impl DtlsProvider for OpensslDtls {
    fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    fn handshake(&self, role: DtlsRole, peer: &Fingerprint) -> io::Result<Box<dyn DtlsHandshake>> {
        Ok(Box::new(Handshake::new(&self.context, role, peer)?))
    }
}

/// The datagrams on their way in and out of OpenSSL, which reads and writes one at a time.
#[derive(Default)]
struct Wire {
    incoming: Option<Vec<u8>>,
    outgoing: Vec<Vec<u8>>,
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let datagram = self.incoming.take().ok_or(io::ErrorKind::WouldBlock)?;
        // What does not fit is lost, as with a socket.
        let n = datagram.len().min(buf.len());
        buf[..n].copy_from_slice(&datagram[..n]);
        Ok(n)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.outgoing.push(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[derive(PartialEq)]
enum Stage {
    Running,
    /// The keys were given. The far end may still ask for our last flight.
    Done,
    Failed,
}

struct Handshake {
    stream: SslStream<Wire>,
    role: DtlsRole,
    peer: Fingerprint,
    /// The far end has shown another certificate.
    stranger: Arc<AtomicBool>,
    stage: Stage,
    context: SslContext,
    /// What tells the hello that we answered, as the server, from another.
    hello: Option<[u8; 32]>,
    /// The handshakes that hellos have begun after this one was done, the newest last. The first
    /// that gives keys takes the place of this one, and until then nothing changes: anyone can
    /// send a hello, and only the far end can finish what it began.
    next: Vec<Handshake>,
    /// How often the far end may still begin anew.
    anew: u32,
    /// A hello that came while it might not, and when: the re-INVITE that allows it may be just
    /// behind.
    early: Option<(Instant, Vec<u8>)>,
}

/// How long a hello waits for that. After it, the far end has said it again.
const EARLY: Duration = Duration::from_secs(1);

/// How many new handshakes may be under way beside one that is done.
const MOST_ANEW: usize = 4;

/// The random of the ClientHello that `datagram` begins with, in the clear. The same hello sent
/// again has the same.
fn hello_random(datagram: &[u8]) -> Option<[u8; 32]> {
    // After 13 bytes of record header and 12 of handshake header there are 2 of the version.
    let is_hello = datagram.first() == Some(&22)
        && datagram.get(3..5) == Some(&[0, 0])
        && datagram.get(13) == Some(&1)
        && datagram.get(19..22) == Some(&[0, 0, 0]);
    let random = datagram.get(27..59).filter(|_| is_hello)?;
    random.try_into().ok()
}

impl Handshake {
    fn new(context: &SslContext, role: DtlsRole, peer: &Fingerprint) -> io::Result<Handshake> {
        let mut ssl = Ssl::new(context)?;
        ssl.set_mtu(MTU)?;
        say_again_soon(&ssl);
        match role {
            DtlsRole::Client => ssl.set_connect_state(),
            DtlsRole::Server => ssl.set_accept_state(),
        }
        // The fingerprint alone says who the far end is (RFC 5763 section 5): not who signed the
        // certificate, nor its name or dates. Refused here, the far end gets an alert.
        let announced = *peer;
        let stranger = Arc::new(AtomicBool::new(false));
        let found_stranger = stranger.clone();
        ssl.set_verify_callback(
            SslVerifyMode::PEER | SslVerifyMode::FAIL_IF_NO_PEER_CERT,
            move |_, chain| {
                let good = chain.error_depth() > 0 || is_the_one(chain.current_cert(), &announced);
                found_stranger.fetch_or(!good, Ordering::Relaxed);
                good
            },
        );
        Ok(Handshake {
            stream: SslStream::new(ssl, Wire::default())?,
            context: context.clone(),
            role,
            peer: *peer,
            stranger,
            stage: Stage::Running,
            hello: None,
            next: Vec::new(),
            anew: 0,
            early: None,
        })
    }

    /// Take `datagram` as one of a far end that begins, or has begun, anew. None if it has not.
    fn step_anew(&mut self, datagram: Option<&[u8]>) -> Option<DtlsStep> {
        let early = self.early.take_if(|_| self.anew > 0 && datagram.is_none());
        let early = early.filter(|(came, _)| came.elapsed() < EARLY);
        let datagram = datagram.or(early.as_ref().map(|(_, hello)| &hello[..]));
        let random = datagram.and_then(hello_random);
        let known = random == self.hello || self.next.iter().any(|next| next.hello == random);
        if random.is_some() && !known {
            if self.anew == 0 {
                self.early = datagram.map(|hello| (Instant::now(), hello.to_vec()));
                return Some(DtlsStep::default());
            }
            let next = Handshake::new(&self.context, self.role, &self.peer).ok()?;
            if self.next.len() == MOST_ANEW {
                self.next.remove(0);
            }
            self.next.push(next);
        }
        let newest = self.next.len().checked_sub(1)?;
        let (mut outgoing, mut last_words) = (Vec::new(), Vec::new());
        for (n, mut next) in std::mem::take(&mut self.next).into_iter().enumerate() {
            // A hello is for the one that it began, and the rest does not say which it is for. Only
            // the newest says things again unasked: two at once would confuse the far end.
            let for_it = random.is_none() || next.hello == random || next.hello.is_none();
            let datagram = datagram.filter(|_| for_it);
            if datagram.is_none() && n < newest {
                self.next.push(next);
                continue;
            }
            let step = next.step(datagram);
            match step.outcome {
                Some(Ok(_)) => {
                    next.anew = self.anew - 1;
                    *self = next;
                    return Some(step);
                }
                Some(Err(_)) => last_words = step.outgoing,
                None => {
                    outgoing.extend(step.outgoing);
                    self.next.push(next);
                }
            }
        }
        // An alert would end the others too.
        if self.next.is_empty() {
            outgoing = last_words;
        }
        Some(DtlsStep {
            outgoing,
            outcome: None,
        })
    }

    /// The keys, once the handshake is through.
    fn keys(&self) -> Result<DtlsKeys, DtlsError> {
        let ssl: &SslRef = self.stream.ssl();
        // Checked again on what OpenSSL holds at the end: no keys come out unless it is the one.
        if !is_the_one(ssl.peer_certificate().as_deref(), &self.peer) {
            return Err(DtlsError::WrongFingerprint);
        }
        let suite = match ssl.selected_srtp_profile().map(|profile| profile.id()) {
            Some(SrtpProfileId::SRTP_AES128_CM_SHA1_80) => SrtpSuite::AesCm128HmacSha1_80,
            Some(SrtpProfileId::SRTP_AES128_CM_SHA1_32) => SrtpSuite::AesCm128HmacSha1_32,
            _ => return Err(DtlsError::NoSrtp),
        };
        let mut block = Zeroizing::new([0; DtlsKeys::EXPORTED]);
        ssl.export_keying_material(&mut block[..], EXPORTER_LABEL, None)
            .map_err(|e| DtlsError::Failed(e.to_string()))?;
        Ok(DtlsKeys::from_exported(self.role, suite, &block))
    }

    /// Why OpenSSL gave up.
    fn failure(&self, error: &openssl::ssl::Error) -> DtlsError {
        match self.stranger.load(Ordering::Relaxed) {
            true => DtlsError::WrongFingerprint,
            false => DtlsError::Failed(error.to_string()),
        }
    }
}

impl DtlsHandshake for Handshake {
    fn may_begin_anew(&mut self) {
        self.anew += 1;
    }

    fn step(&mut self, datagram: Option<&[u8]>) -> DtlsStep {
        // Only what is DTLS by its first byte (RFC 7983). OpenSSL would take an empty datagram for the
        // end of the connection, and give up on media that reads as a record of an unknown type.
        let datagram = datagram.filter(|d| d.first().is_some_and(|b| (20..=63).contains(b)));
        if self.role == DtlsRole::Server {
            if self.stage == Stage::Done
                && let Some(step) = self.step_anew(datagram)
            {
                return step;
            }
            self.hello = self.hello.or(datagram.and_then(hello_random));
        }
        self.stream.get_mut().incoming = datagram.map(<[u8]>::to_vec);
        let outcome = match self.stage {
            // OpenSSL looks at its retransmission timer on each call.
            Stage::Running => match self.stream.do_handshake() {
                Ok(()) => Some(self.keys()),
                Err(e) if e.code() == ErrorCode::WANT_READ => None,
                Err(e) => Some(Err(self.failure(&e))),
            },
            // It answers a repeated last flight of the far end with ours. There is no data.
            Stage::Done if datagram.is_some() => {
                let _ = self.stream.ssl_read(&mut [0; 256]);
                None
            }
            Stage::Done | Stage::Failed => None,
        };
        match outcome {
            Some(Ok(_)) => self.stage = Stage::Done,
            Some(Err(_)) => {
                self.stage = Stage::Failed;
                // OpenSSL was content if it was we who refused: tell the far end. Otherwise it has
                // sent its alert, and this does nothing.
                let _ = self.stream.shutdown();
            }
            None => {}
        }
        let wire = self.stream.get_mut();
        wire.incoming = None;
        DtlsStep {
            outgoing: std::mem::take(&mut wire.outgoing),
            outcome,
        }
    }
}

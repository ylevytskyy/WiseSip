//! The DTLS 1.2 handshake of DTLS-SRTP (RFC 5764) on OpenSSL, behind the Core's
//! [`DtlsProvider`]. Nothing here prints key material.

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
    fmt,
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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
        // Each call has a full handshake of its own, and one only.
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
        let mut ssl = Ssl::new(&self.context)?;
        ssl.set_mtu(MTU)?;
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
        Ok(Box::new(Handshake {
            stream: SslStream::new(ssl, Wire::default())?,
            role,
            peer: *peer,
            stranger,
            stage: Stage::Running,
        }))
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
}

impl Handshake {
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
    fn step(&mut self, datagram: Option<&[u8]>) -> DtlsStep {
        // Only what is DTLS by its first byte (RFC 7983). OpenSSL would take an empty datagram for the
        // end of the connection, and give up on media that reads as a record of an unknown type.
        let datagram = datagram.filter(|d| d.first().is_some_and(|b| (20..=63).contains(b)));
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

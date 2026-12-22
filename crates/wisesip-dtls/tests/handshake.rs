//! Two ends of a handshake over a loopback UDP pair, with a path that can lose, repeat and
//! reorder datagrams.

use openssl::{
    asn1::Asn1Time,
    hash::MessageDigest,
    pkey::{PKey, Private},
    rsa::Rsa,
    ssl::{
        ErrorCode, Ssl, SslContext, SslMethod, SslOptions, SslStream, SslVerifyMode, SslVersion,
    },
    x509::{X509, X509NameBuilder},
};
use std::{
    io::{self, Read, Write},
    net::UdpSocket,
    time::{Duration, Instant},
};
use wisesip_core::{
    SrtpProvider, SrtpSuite,
    dtls::{
        DtlsError, DtlsHandshake, DtlsKeys, DtlsProvider, DtlsRole, DtlsStep, EXPORTER_LABEL,
        Fingerprint,
    },
};
use wisesip_dtls::OpensslDtls;
use wisesip_srtp_rustcrypto::RustCryptoSrtp;

type Outcome = Result<DtlsKeys, DtlsError>;

/// What the path does to a datagram, given its number on the wire: how many copies arrive.
type Path<'a> = &'a mut dyn FnMut(usize, &[u8]) -> usize;

struct End {
    handshake: Box<dyn DtlsHandshake>,
    socket: UdpSocket,
    outcome: Option<Outcome>,
}

impl End {
    fn new(handshake: Box<dyn DtlsHandshake>) -> End {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        End {
            handshake,
            socket,
            outcome: None,
        }
    }

    fn take(&mut self, step: DtlsStep, sent: &mut Vec<Vec<u8>>, path: Path) {
        for datagram in step.outgoing {
            let copies = path(sent.len(), &datagram);
            for _ in 0..copies {
                self.socket.send(&datagram).unwrap();
            }
            sent.push(datagram);
        }
        if let Some(outcome) = step.outcome {
            assert!(self.outcome.is_none(), "the outcome is told once");
            self.outcome = Some(outcome);
        }
    }

    fn go_on(&mut self, sent: &mut Vec<Vec<u8>>, path: Path) {
        let mut buf = [0u8; 16384];
        while let Ok(n) = self.socket.recv(&mut buf) {
            let step = self.handshake.step(Some(&buf[..n]));
            self.take(step, sent, path);
        }
        let step = self.handshake.step(None);
        self.take(step, sent, path);
    }
}

/// Run both ends until both have an outcome, or for 6 s. Returns the outcomes and the datagrams.
fn run(
    client: Box<dyn DtlsHandshake>,
    server: Box<dyn DtlsHandshake>,
    path: Path,
) -> (Option<Outcome>, Option<Outcome>, Vec<Vec<u8>>) {
    let (mut client, mut server) = (End::new(client), End::new(server));
    let to = server.socket.local_addr().unwrap();
    client.socket.connect(to).unwrap();
    let to = client.socket.local_addr().unwrap();
    server.socket.connect(to).unwrap();
    let mut sent = Vec::new();
    let until = Instant::now() + Duration::from_secs(6);
    while (client.outcome.is_none() || server.outcome.is_none()) && Instant::now() < until {
        client.go_on(&mut sent, path);
        server.go_on(&mut sent, path);
        std::thread::sleep(Duration::from_millis(5));
    }
    (client.outcome, server.outcome, sent)
}

fn all(_: usize, _: &[u8]) -> usize {
    1
}

/// A handshake between two providers that know each other's fingerprints.
fn pair(a: &OpensslDtls, b: &OpensslDtls) -> (Box<dyn DtlsHandshake>, Box<dyn DtlsHandshake>) {
    (
        a.handshake(DtlsRole::Client, &b.fingerprint()).unwrap(),
        b.handshake(DtlsRole::Server, &a.fingerprint()).unwrap(),
    )
}

fn assert_agree(client: Option<Outcome>, server: Option<Outcome>) -> DtlsKeys {
    let client = client.expect("the client has no outcome").unwrap();
    let server = server.expect("the server has no outcome").unwrap();
    assert!(client.ours == server.theirs, "client to server");
    assert!(client.theirs == server.ours, "server to client");
    assert!(client.ours.master_key != client.theirs.master_key);
    assert!(client.ours.master_salt != client.theirs.master_salt);
    client
}

#[test]
fn both_ends_get_the_same_keys_in_both_roles() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let mut seen: Vec<DtlsKeys> = Vec::new();
    for (client, server) in [(&a, &b), (&b, &a), (&a, &b)] {
        let (client, server) = pair(client, server);
        let (client, server, _) = run(client, server, &mut all);
        let keys = assert_agree(client, server);
        assert_eq!(keys.ours.suite, SrtpSuite::AesCm128HmacSha1_80);
        assert!(!seen.contains(&keys), "a handshake has keys of its own");
        seen.push(keys);
    }
}

#[test]
fn srtp_passes_between_the_ends_under_the_keys() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (client, server) = pair(&a, &b);
    let (client, server, _) = run(client, server, &mut all);
    let (client, server) = (client.unwrap().unwrap(), server.unwrap().unwrap());
    for (from, to) in [
        (&client.ours, &server.theirs),
        (&server.ours, &client.theirs),
    ] {
        let plain = [&[0x80, 0, 0, 1, 0, 0, 0, 1, 1, 2, 3, 4][..], &[0xD5; 160]].concat();
        let mut packet = plain.clone();
        RustCryptoSrtp
            .session(from)
            .protect_rtp(&mut packet)
            .unwrap();
        assert_ne!(packet[12..172], plain[12..]);
        RustCryptoSrtp
            .session(to)
            .unprotect_rtp(&mut packet)
            .unwrap();
        assert_eq!(packet, plain);
    }
}

fn refused(outcome: Option<Outcome>) -> DtlsError {
    outcome.expect("no outcome").expect_err("keys came out")
}

/// The certificate of a stranger looks the same but for its key.
#[test]
fn a_certificate_with_another_fingerprint_is_refused_in_both_roles() {
    let (a, b, stranger) = (
        OpensslDtls::new().unwrap(),
        OpensslDtls::new().unwrap(),
        OpensslDtls::new().unwrap(),
    );
    // The server is not who the client was told.
    let client = a.handshake(DtlsRole::Client, &b.fingerprint()).unwrap();
    let server = stranger.handshake(DtlsRole::Server, &a.fingerprint());
    let (client, server, _) = run(client, server.unwrap(), &mut all);
    assert_eq!(refused(client), DtlsError::WrongFingerprint);
    assert!(matches!(refused(server), DtlsError::Failed(_)));
    // The client is not who the server was told.
    let client = stranger.handshake(DtlsRole::Client, &b.fingerprint());
    let server = b.handshake(DtlsRole::Server, &a.fingerprint()).unwrap();
    let (client, server, _) = run(client.unwrap(), server, &mut all);
    assert_eq!(refused(server), DtlsError::WrongFingerprint);
    assert!(matches!(refused(client), DtlsError::Failed(_)));
}

#[test]
fn a_fingerprint_that_differs_in_one_bit_is_refused() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    for byte in [0, 31] {
        let mut wrong = b.fingerprint();
        wrong[byte] ^= 1;
        let client = a.handshake(DtlsRole::Client, &wrong).unwrap();
        let server = b.handshake(DtlsRole::Server, &a.fingerprint()).unwrap();
        let (client, _, _) = run(client, server, &mut all);
        assert_eq!(refused(client), DtlsError::WrongFingerprint);
    }
}

/// Each datagram of a handshake is lost once, the first and the last among them.
#[test]
fn any_datagram_may_be_lost() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (client, server) = pair(&a, &b);
    let (client, server, sent) = run(client, server, &mut all);
    assert_agree(client, server);
    let count = sent.len();
    assert!(count >= 4, "{count} datagrams");
    std::thread::scope(|scope| {
        for lost in 0..count {
            let (a, b) = (&a, &b);
            scope.spawn(move || {
                let (client, server) = pair(a, b);
                let mut path = |n: usize, _: &[u8]| usize::from(n != lost);
                let (client, server, sent) = run(client, server, &mut path);
                assert_agree(client, server);
                assert!(sent.len() > count, "datagram {lost} was not sent again");
            });
        }
    });
}

/// Media waits for the handshake: a flight is sent again after 100 ms, 200 ms and so on, at most a
/// second apart, and for as long as a call waits for its keys.
#[test]
fn what_is_lost_is_sent_again_soon_and_often() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (mut client, mut server) = pair(&a, &b);
    let hello = client.step(None).outgoing;
    let began = Instant::now();
    let answer = server.step(Some(&hello[0])).outgoing;
    assert!(!answer.is_empty());
    let mut at = [Vec::new(), Vec::new()];
    while began.elapsed() < Duration::from_millis(9500) {
        for (end, at) in [&mut client, &mut server].into_iter().zip(&mut at) {
            let step = end.step(None);
            assert!(step.outcome.is_none(), "gave up after {at:?}");
            if !step.outgoing.is_empty() {
                at.push(began.elapsed().as_millis() as u64);
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    for at in at {
        assert!(at.len() >= 11, "{at:?}");
        let mut last = 0;
        for (n, at) in at.into_iter().enumerate() {
            let due = [100, 200, 400, 800].get(n).copied().unwrap_or(1000);
            // OpenSSL takes the last 15 ms of a wait for passed. A busy machine is late.
            let waited = at - last;
            assert!(
                (due - 20..due + 150).contains(&waited),
                "{n}: {waited} ms, not {due}"
            );
            last = at;
        }
    }
}

#[test]
fn repeated_datagrams_do_no_harm() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (client, server) = pair(&a, &b);
    let (client, server, _) = run(client, server, &mut |_, _| 3);
    assert_agree(client, server);
}

/// Give `end` what is in `inbox`, then a step without a datagram. Returns what it sends.
fn feed(
    end: &mut dyn DtlsHandshake,
    inbox: Vec<Vec<u8>>,
    outcome: &mut Option<Outcome>,
) -> Vec<Vec<u8>> {
    let mut flight = Vec::new();
    for datagram in inbox.into_iter().map(Some).chain([None]) {
        let step = end.step(datagram.as_deref());
        flight.extend(step.outgoing);
        *outcome = outcome.take().or(step.outcome);
    }
    flight
}

/// Pass datagrams between the ends in memory until neither has any; `hello` goes
/// to the server first. Returns the outcomes told on the way.
fn exchange(
    client: &mut dyn DtlsHandshake,
    server: &mut dyn DtlsHandshake,
    hello: Vec<Vec<u8>>,
) -> (Option<Outcome>, Option<Outcome>) {
    let (mut at_client, mut at_server) = (None, None);
    let mut to_server = hello;
    for _ in 0..6 {
        let to_client = feed(server, to_server, &mut at_server);
        to_server = feed(client, to_client, &mut at_client);
    }
    (at_client, at_server)
}

/// A far end that has lost its association, as Asterisk has after each re-INVITE, begins another
/// on the same ports: it gets new keys, as often as it may (RFC 6347 section 4.2.8). A hello that
/// comes just before it may is answered as soon as it may.
#[test]
fn a_far_end_that_begins_anew_gets_new_keys() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (mut client, mut server) = pair(&a, &b);
    let hello = client.step(None).outgoing;
    let (at_client, at_server) = exchange(&mut *client, &mut *server, hello.clone());
    let mut seen = vec![assert_agree(at_client, at_server)];
    for _ in 0..2 {
        // The first hello again is no new one.
        assert!(server.step(Some(&hello[0])).outcome.is_none());
        let (mut client, _) = pair(&a, &b);
        // One that is given up for the next, on the way. It comes too early.
        let (mut given_up, _) = pair(&a, &b);
        let step = server.step(Some(&given_up.step(None).outgoing[0]));
        assert!(step.outgoing.is_empty() && step.outcome.is_none());
        assert!(server.step(None).outgoing.is_empty());
        server.may_begin_anew();
        let step = server.step(None);
        assert!(!step.outgoing.is_empty() && step.outcome.is_none());
        let hello = client.step(None).outgoing;
        let (at_client, at_server) = exchange(&mut *client, &mut *server, hello);
        let keys = assert_agree(at_client, at_server);
        assert!(!seen.contains(&keys), "new keys");
        seen.push(keys);
    }
}

/// Whoever else begins anew gets no keys, and what was agreed stays: no outcome is told.
#[test]
fn a_stranger_that_begins_anew_changes_nothing() {
    let (a, b, c) = (
        OpensslDtls::new().unwrap(),
        OpensslDtls::new().unwrap(),
        OpensslDtls::new().unwrap(),
    );
    let (mut client, mut server) = pair(&a, &b);
    let hello = client.step(None).outgoing;
    let (at_client, at_server) = exchange(&mut *client, &mut *server, hello);
    assert_agree(at_client, at_server);
    server.may_begin_anew();
    let (mut stranger, _) = pair(&c, &b);
    let hello = stranger.step(None).outgoing;
    let (at_stranger, at_server) = exchange(&mut *stranger, &mut *server, hello);
    assert!(at_server.is_none(), "told of a stranger");
    assert!(!matches!(at_stranger, Some(Ok(_))));
    // The far end itself can still begin anew after it.
    let (mut client, _) = pair(&a, &b);
    let hello = client.step(None).outgoing;
    let (at_client, at_server) = exchange(&mut *client, &mut *server, hello);
    assert_agree(at_client, at_server);
}

/// Nor does a stranger's hello, or a few, end what the far end has begun meanwhile.
#[test]
fn a_stranger_does_not_end_a_new_handshake_that_is_under_way() {
    let (a, b, c) = (
        OpensslDtls::new().unwrap(),
        OpensslDtls::new().unwrap(),
        OpensslDtls::new().unwrap(),
    );
    let (mut client, mut server) = pair(&a, &b);
    let hello = client.step(None).outgoing;
    let (at_client, at_server) = exchange(&mut *client, &mut *server, hello);
    assert_agree(at_client, at_server);

    server.may_begin_anew();
    let (mut client, _) = pair(&a, &b);
    let mut to_client = server.step(Some(&client.step(None).outgoing[0])).outgoing;
    for _ in 0..3 {
        let (mut stranger, _) = pair(&c, &b);
        let step = server.step(Some(&stranger.step(None).outgoing[0]));
        assert!(step.outcome.is_none());
        // The far end gets the answers to the stranger too.
        to_client.extend(step.outgoing);
    }
    let (mut at_client, mut at_server) = (None, None);
    let to_server = feed(&mut *client, to_client, &mut at_client);
    let to_client = feed(&mut *server, to_server, &mut at_server);
    feed(&mut *client, to_client, &mut at_client);
    assert_agree(at_client, at_server);
}

/// Media may come before the handshake is over, and anyone can send to the port.
#[test]
fn datagrams_that_are_not_dtls_do_no_harm() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (mut client, mut server) = pair(&a, &b);
    let hello = client.step(None).outgoing.remove(0);
    let mut cut = hello.clone();
    cut.truncate(20);
    let mut empty_record = hello[..13].to_vec();
    empty_record[11..].fill(0);
    // Media whose bytes happen to read as a DTLS header after the first.
    let (mut above, mut below) = (hello.clone(), hello.clone());
    (above[0], below[0]) = (0x80, 0x13);
    let junk: [&[u8]; 8] = [
        &[],
        &[0x16],
        &[0x80; 172],
        &[0xFF; 1500],
        &cut,
        &empty_record,
        &above,
        &below,
    ];
    for datagram in junk {
        for end in [&mut client, &mut server] {
            let step = end.step(Some(datagram));
            assert!(step.outcome.is_none(), "{datagram:?}");
        }
    }
    let first = server.step(Some(&hello));
    for datagram in junk {
        for end in [&mut client, &mut server] {
            assert!(end.step(Some(datagram)).outcome.is_none(), "{datagram:?}");
        }
    }
    let mut to_client = first.outgoing;
    let (mut at_client, mut at_server) = (None, first.outcome);
    for _ in 0..4 {
        let mut to_server = Vec::new();
        for datagram in to_client.drain(..) {
            let step = client.step(Some(&datagram));
            to_server.extend(step.outgoing);
            at_client = at_client.or(step.outcome);
        }
        for datagram in to_server {
            let step = server.step(Some(&datagram));
            to_client.extend(step.outgoing);
            at_server = at_server.or(step.outcome);
        }
    }
    assert_agree(at_client, at_server);
    // Nor does it end what has been agreed, or tell the outcome again.
    for datagram in junk {
        for end in [&mut client, &mut server] {
            assert!(end.step(Some(datagram)).outcome.is_none());
        }
    }
}

#[test]
fn no_datagram_is_larger_than_the_path_takes() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (client, server) = pair(&a, &b);
    let (client, server, sent) = run(client, server, &mut all);
    assert_agree(client, server);
    let largest = sent.iter().map(Vec::len).max().unwrap();
    assert!(largest <= 1200, "{largest}");
    // DTLS as RFC 7983 tells it from media on the same port.
    assert!(sent.iter().all(|datagram| (20..=63).contains(&datagram[0])));
}

/// A far end that is not ours, straight on OpenSSL.
struct Other {
    stream: SslStream<Pipe>,
    done: bool,
    /// We have ended the connection.
    told: bool,
}

#[derive(Default)]
struct Pipe(Option<Vec<u8>>, Vec<Vec<u8>>);
impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let datagram = self.0.take().ok_or(io::ErrorKind::WouldBlock)?;
        buf[..datagram.len()].copy_from_slice(&datagram);
        Ok(datagram.len())
    }
}
impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.1.push(buf.to_vec());
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// An RSA-2048 certificate, as the test PBX has.
fn rsa() -> (X509, PKey<Private>) {
    let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
    let mut name = X509NameBuilder::new().unwrap();
    name.append_entry_by_text("CN", "pbx").unwrap();
    let name = name.build();
    let mut cert = X509::builder().unwrap();
    cert.set_version(2).unwrap();
    cert.set_subject_name(&name).unwrap();
    cert.set_issuer_name(&name).unwrap();
    // It expired long ago: only its fingerprint counts.
    cert.set_not_before(&Asn1Time::from_unix(0).unwrap())
        .unwrap();
    cert.set_not_after(&Asn1Time::from_unix(1).unwrap())
        .unwrap();
    cert.set_pubkey(&key).unwrap();
    cert.sign(&key, MessageDigest::sha256()).unwrap();
    (cert.build(), key)
}

fn digest(cert: &X509) -> Fingerprint {
    let digest = cert.digest(MessageDigest::sha256()).unwrap();
    digest.as_ref().try_into().unwrap()
}

impl Other {
    fn new(role: DtlsRole, identity: Option<&(X509, PKey<Private>)>, srtp: Option<&str>) -> Other {
        Other::with_mtu(role, identity, srtp, 1200)
    }

    fn with_mtu(
        role: DtlsRole,
        identity: Option<&(X509, PKey<Private>)>,
        srtp: Option<&str>,
        mtu: u32,
    ) -> Other {
        let mut context = SslContext::builder(SslMethod::dtls()).unwrap();
        context.set_options(SslOptions::NO_QUERY_MTU);
        context
            .set_max_proto_version(Some(SslVersion::DTLS1_2))
            .unwrap();
        // It asks for a certificate, and takes any.
        context.set_verify_callback(SslVerifyMode::PEER, |_, _| true);
        if let Some((cert, key)) = identity {
            context.set_certificate(cert).unwrap();
            context.set_private_key(key).unwrap();
        }
        if identity.is_none() && role == DtlsRole::Server {
            context.set_cipher_list("aNULL:@SECLEVEL=0").unwrap();
        }
        if let Some(profiles) = srtp {
            context.set_tlsext_use_srtp(profiles).unwrap();
        }
        let mut ssl = Ssl::new(&context.build()).unwrap();
        ssl.set_mtu(mtu).unwrap();
        match role {
            DtlsRole::Client => ssl.set_connect_state(),
            DtlsRole::Server => ssl.set_accept_state(),
        }
        Other {
            stream: SslStream::new(ssl, Pipe::default()).unwrap(),
            done: false,
            told: false,
        }
    }

    fn step(&mut self, datagram: Option<&[u8]>) -> Vec<Vec<u8>> {
        self.stream.get_mut().0 = datagram.map(<[u8]>::to_vec);
        if self.done {
            let read = self.stream.ssl_read(&mut [0; 64]);
            self.told |= read.is_err_and(|e| e.code() == ErrorCode::ZERO_RETURN);
        }
        self.done |= self.stream.do_handshake().is_ok();
        std::mem::take(&mut self.stream.get_mut().1)
    }
}

/// Our outcome against `other`, which has the other role.
fn against(ours: &mut dyn DtlsHandshake, other: &mut Other) -> Option<Outcome> {
    against_reordered(ours, other, false).0
}

/// The same, with each flight of `other` coming last datagram first if `reversed`; and how many
/// datagrams its largest flight had.
fn against_reordered(
    ours: &mut dyn DtlsHandshake,
    other: &mut Other,
    reversed: bool,
) -> (Option<Outcome>, usize) {
    let (mut to_us, mut outcome) = (Vec::<Vec<u8>>::new(), None);
    let mut largest = 0;
    for _ in 0..10 {
        largest = largest.max(to_us.len());
        if reversed {
            to_us.reverse();
        }
        let to_other = feed(ours, to_us, &mut outcome);
        to_us = Vec::new();
        for datagram in to_other.into_iter().map(Some).chain([None]) {
            to_us.extend(other.step(datagram.as_deref()));
        }
    }
    (outcome, largest)
}

const ROLES: [(DtlsRole, DtlsRole); 2] = [
    (DtlsRole::Client, DtlsRole::Server),
    (DtlsRole::Server, DtlsRole::Client),
];

#[test]
fn a_far_end_with_an_expired_rsa_certificate_and_the_32_bit_suite_gives_the_same_keys() {
    let a = OpensslDtls::new().unwrap();
    let identity = rsa();
    for (our_role, role) in ROLES {
        let mut ours = a.handshake(our_role, &digest(&identity.0)).unwrap();
        let mut other = Other::new(role, Some(&identity), Some("SRTP_AES128_CM_SHA1_32"));
        let keys = against(ours.as_mut(), &mut other).unwrap().unwrap();
        assert!(other.done);
        let mut block = [0; DtlsKeys::EXPORTED];
        let ssl = other.stream.ssl();
        ssl.export_keying_material(&mut block, EXPORTER_LABEL, None)
            .unwrap();
        let suite = SrtpSuite::AesCm128HmacSha1_32;
        let expected = DtlsKeys::from_exported(our_role, suite, &block);
        assert!(keys == expected, "{our_role:?}");
        // What the far end saw is what we announce.
        let seen = ssl.peer_certificate().unwrap();
        assert_eq!(digest(&seen), a.fingerprint());
        assert_eq!(
            seen.public_key()
                .unwrap()
                .ec_key()
                .unwrap()
                .group()
                .degree(),
            256
        );
        assert!(
            seen.verify(&seen.public_key().unwrap()).unwrap(),
            "self-signed"
        );
    }
}

#[test]
fn datagrams_in_another_order_do_no_harm() {
    let a = OpensslDtls::new().unwrap();
    let identity = rsa();
    for (our_role, role) in ROLES {
        let mut ours = a.handshake(our_role, &digest(&identity.0)).unwrap();
        // Its certificate takes several datagrams.
        let srtp = Some("SRTP_AES128_CM_SHA1_80");
        let mut other = Other::with_mtu(role, Some(&identity), srtp, 300);
        let (outcome, largest) = against_reordered(ours.as_mut(), &mut other, true);
        assert!(largest >= 3, "{largest} datagrams at most");
        outcome.expect("no outcome").unwrap();
    }
}

#[test]
fn a_far_end_without_srtp_or_without_a_certificate_gets_no_keys() {
    let a = OpensslDtls::new().unwrap();
    let identity = rsa();
    let fingerprint = digest(&identity.0);
    for (our_role, role) in ROLES {
        let mut ours = a.handshake(our_role, &fingerprint).unwrap();
        let mut other = Other::new(role, Some(&identity), None);
        assert_eq!(
            refused(against(ours.as_mut(), &mut other)),
            DtlsError::NoSrtp
        );
    }
    // The far end, which was content, is told.
    let mut ours = a.handshake(DtlsRole::Client, &fingerprint).unwrap();
    let mut other = Other::new(DtlsRole::Server, Some(&identity), None);
    against(ours.as_mut(), &mut other);
    assert!(other.done);
    assert!(other.told);
    // Only a client can be without one: a server has nothing to sign with.
    let mut ours = a.handshake(DtlsRole::Server, &fingerprint).unwrap();
    let mut other = Other::new(DtlsRole::Client, None, Some("SRTP_AES128_CM_SHA1_80"));
    let error = refused(against(ours.as_mut(), &mut other));
    assert!(matches!(error, DtlsError::Failed(_)), "{error}");
}

/// A server can do without a certificate only with a suite that has none.
#[test]
fn a_server_without_a_certificate_gets_no_keys() {
    let a = OpensslDtls::new().unwrap();
    let mut ours = a.handshake(DtlsRole::Client, &[0; 32]).unwrap();
    let mut other = Other::new(DtlsRole::Server, None, Some("SRTP_AES128_CM_SHA1_80"));
    let error = refused(against(ours.as_mut(), &mut other));
    assert!(matches!(error, DtlsError::Failed(_)), "{error}");
    assert!(!other.done);
}

/// Of a real handshake, and of each way that one can fail.
#[test]
fn no_key_is_printed() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    let (client, server) = pair(&a, &b);
    let (client, server, _) = run(client, server, &mut all);
    let step = DtlsStep {
        outgoing: Vec::new(),
        outcome: client,
    };
    let shown = format!("{step:?} {server:?}");
    let Some(Ok(keys)) = &step.outcome else {
        panic!("no keys")
    };
    let secrets = [
        &keys.ours.master_key[..],
        &keys.ours.master_salt,
        &keys.theirs.master_key,
        &keys.theirs.master_salt,
    ];
    let hides = |shown: &str| {
        for secret in secrets {
            let hex: String = secret[..4].iter().map(|b| format!("{b:02x}")).collect();
            let list = format!("{:?}", &secret[..4]);
            assert!(!shown.to_lowercase().contains(&hex), "{shown}");
            assert!(!shown.contains(list.trim_matches(['[', ']'])), "{shown}");
        }
    };
    hides(&shown);
    // An error carries no bytes at all, only words of ours or of OpenSSL.
    let stranger = a.handshake(DtlsRole::Client, &[0; 32]).unwrap();
    let server = b.handshake(DtlsRole::Server, &a.fingerprint()).unwrap();
    let (client, server, _) = run(stranger, server, &mut all);
    let shown = format!("{:?} {:?}", refused(client), refused(server));
    assert!(
        shown.starts_with("WrongFingerprint Failed(\"error:"),
        "{shown}"
    );
    assert!(shown.len() < 200, "{shown}");
}

#[test]
fn each_provider_has_a_certificate_of_its_own() {
    let (a, b) = (OpensslDtls::new().unwrap(), OpensslDtls::new().unwrap());
    assert_eq!(a.fingerprint(), a.fingerprint());
    assert_ne!(a.fingerprint(), b.fingerprint());
    assert_eq!(format!("{a:?}"), "OpensslDtls(..)");
}

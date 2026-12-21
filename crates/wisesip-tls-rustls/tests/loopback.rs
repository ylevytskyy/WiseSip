//! The rustls provider against an in-test TLS registrar on a real loopback connection, with
//! certificates made on the spot by a test CA.

use rcgen::{
    BasicConstraints, CertificateParams, DnType, IsCa, KeyPair, KeyUsagePurpose, SanType,
    date_time_ymd,
};
use std::{net::IpAddr, net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        self,
        pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer},
    },
};
use wisesip_core::{Account, Client, Driver, TlsError, TlsErrorKind, TlsTransport, Transport};
use wisesip_sip::{Request, Response, SipMessage, framing::StreamFramer, parse, timers::Timers};
use wisesip_tls_rustls::RustlsProvider;

struct Authority {
    cert: rcgen::Certificate,
    key: KeyPair,
}

impl Authority {
    fn new(name: &str) -> Self {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params.distinguished_name.push(DnType::CommonName, name);
        let cert = params.self_signed(&key).unwrap();
        Authority { cert, key }
    }

    fn pem(&self) -> Vec<u8> {
        self.cert.pem().into_bytes()
    }

    /// A server certificate for the given names (DNS names, or IP addresses), valid from 2020
    /// until `not_after`.
    fn issue(&self, names: &[&str], not_after: (i32, u8, u8)) -> Identity {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        for name in names {
            params.subject_alt_names.push(match name.parse::<IpAddr>() {
                Ok(ip) => SanType::IpAddress(ip),
                Err(_) => SanType::DnsName((*name).try_into().unwrap()),
            });
        }
        params.not_before = date_time_ymd(2020, 1, 1);
        params.not_after = date_time_ymd(not_after.0, not_after.1, not_after.2);
        let cert = params.signed_by(&key, &self.cert, &self.key).unwrap();
        Identity {
            chain: vec![cert.der().clone()],
            key: PrivatePkcs8KeyDer::from(key.serialize_der()),
        }
    }
}

struct Identity {
    chain: Vec<CertificateDer<'static>>,
    key: PrivatePkcs8KeyDer<'static>,
}

const FAR_FUTURE: (i32, u8, u8) = (2999, 1, 1);

async fn read_message<S: AsyncRead + Unpin>(
    stream: &mut S,
    framer: &mut StreamFramer,
) -> Option<SipMessage> {
    let mut buf = [0u8; 4096];
    loop {
        if let Some(message) = framer.next_message() {
            return parse(&message.ok()?).ok();
        }
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        framer.push(&buf[..n]);
    }
}

fn ok(req: &Request) -> Vec<u8> {
    let mut r = Response::for_request(req, 200, "OK");
    r.headers.push("Expires", "300");
    SipMessage::Response(r).to_bytes()
}

/// A TLS registrar on loopback that answers every request 200. Handshakes that the client
/// rejects just end the connection.
async fn registrar(identity: Identity) -> SocketAddr {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(identity.chain, PrivateKeyDer::from(identity.key))
    .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut stream) = acceptor.accept(tcp).await else {
                    return;
                };
                let mut framer = StreamFramer::new(1 << 20);
                while let Some(message) = read_message(&mut stream, &mut framer).await {
                    if let SipMessage::Request(req) = message {
                        stream.write_all(&ok(&req)).await.unwrap();
                    }
                }
            });
        }
    });
    addr
}

fn fast_timers() -> Timers {
    Timers {
        t1: Duration::from_millis(20),
        t2: Duration::from_millis(80),
        t4: Duration::from_millis(40),
    }
}

fn account(domain: &str, port: u16) -> Account {
    Account {
        outbound_proxy: None,
        user: "1001".into(),
        password: "pw".into(),
        domain: domain.into(),
        port,
        transport: Transport::Tls,
    }
}

async fn register_through(host: &str, port: u16, ca_pem: &[u8]) {
    let provider = RustlsProvider::with_ca_pem(ca_pem).unwrap();
    let transport = TlsTransport::connect_host(host, port, &provider)
        .await
        .expect("the handshake verifies the certificate");
    let client = Client::new(Driver::start_tls_with_timers(transport, fast_timers()));
    let registered = client.register(account(host, port)).await.unwrap();
    assert_eq!(registered.expires, 300);
}

#[tokio::test]
async fn a_client_registers_over_tls_against_a_certificate_from_the_trusted_ca() {
    let ca = Authority::new("Test CA");
    let addr = registrar(ca.issue(&["localhost"], FAR_FUTURE)).await;
    register_through("localhost", addr.port(), &ca.pem()).await;
}

#[tokio::test]
async fn a_certificate_that_cannot_be_trusted_fails_with_the_matching_kind() {
    let trusted = Authority::new("Trusted CA");
    let stranger = Authority::new("Unknown CA");
    let cases = [
        (
            "expired",
            trusted.issue(&["localhost"], (2021, 1, 1)),
            TlsErrorKind::Expired,
        ),
        (
            "for another name",
            trusted.issue(&["other.example"], FAR_FUTURE),
            TlsErrorKind::WrongName,
        ),
        (
            "from an unknown CA",
            stranger.issue(&["localhost"], FAR_FUTURE),
            TlsErrorKind::UnknownIssuer,
        ),
    ];
    for (label, identity, expected) in cases {
        let addr = registrar(identity).await;
        let provider = RustlsProvider::with_ca_pem(&trusted.pem()).unwrap();
        let error = TlsTransport::connect_host("localhost", addr.port(), &provider)
            .await
            .expect_err(label);
        let tls = error
            .get_ref()
            .and_then(|inner| inner.downcast_ref::<TlsError>())
            .unwrap_or_else(|| panic!("{label}: not a TlsError: {error}"));
        assert_eq!(tls.kind, expected, "{label}: {tls}");
    }
}

#[tokio::test]
async fn an_ip_address_host_is_checked_against_the_certificates_ip_addresses() {
    let ca = Authority::new("Test CA");
    let addr = registrar(ca.issue(&["127.0.0.1"], FAR_FUTURE)).await;
    register_through("127.0.0.1", addr.port(), &ca.pem()).await;

    // A certificate that only names "localhost" does not vouch for the address.
    let addr = registrar(ca.issue(&["localhost"], FAR_FUTURE)).await;
    let provider = RustlsProvider::with_ca_pem(&ca.pem()).unwrap();
    let error = TlsTransport::connect_host("127.0.0.1", addr.port(), &provider)
        .await
        .expect_err("no IP address in the certificate");
    let tls = error.get_ref().unwrap().downcast_ref::<TlsError>().unwrap();
    assert_eq!(tls.kind, TlsErrorKind::WrongName, "{tls}");
}

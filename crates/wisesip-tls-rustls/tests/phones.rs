//! What a phone that keeps running does when its owner changes whom the system trusts. For the iOS
//! simulator and an Android emulator only (scripts/verify-mobile-tls.sh).
#![cfg(any(target_os = "android", target_os = "ios"))]

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, KeyPair};
use std::{net::SocketAddr, sync::Arc};
use tokio::{io::AsyncWriteExt, net::TcpListener, sync::mpsc};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        HandshakeKind, ServerConfig, crypto::ring::default_provider, pki_types::PrivatePkcs8KeyDer,
    },
};
#[cfg(target_os = "android")]
use wisesip_core::TlsErrorKind;
use wisesip_core::{Driver, TlsError, TlsTransport};
use wisesip_tls_rustls::RustlsProvider;

/// A CA of that name, and a TLS server with a certificate of it that tells how each handshake went.
async fn server(
    ca_name: &str,
) -> (
    rcgen::Certificate,
    SocketAddr,
    mpsc::UnboundedReceiver<HandshakeKind>,
) {
    let (ca_key, key) = (KeyPair::generate().unwrap(), KeyPair::generate().unwrap());
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.distinguished_name.push(DnType::CommonName, ca_name);
    let ca = params.self_signed(&ca_key).unwrap();
    let params = CertificateParams::new(vec!["localhost".to_string()]).unwrap();
    let cert = params.signed_by(&key, &ca, &ca_key).unwrap();
    let config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![cert.der().clone()],
            PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
        )
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tell, told) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = listener.accept().await.unwrap();
            if let Ok(mut stream) = acceptor.accept(tcp).await {
                let _ = tell.send(stream.get_ref().1.handshake_kind().unwrap());
                // Something to read, so that the client has seen the tickets for a resumption.
                let _ = stream.write_all(b"\r\n\r\n").await;
                tokio::spawn(
                    async move { tokio::io::copy(&mut stream, &mut tokio::io::sink()).await },
                );
            }
        }
    });
    (ca, addr, told)
}

async fn connect(provider: &RustlsProvider, port: u16) -> Result<(), TlsError> {
    let transport = TlsTransport::connect_host("localhost", port, provider)
        .await
        .map_err(|e| {
            let tls = e.get_ref().and_then(|e| e.downcast_ref::<TlsError>());
            tls.expect("a refusal of the certificate").clone()
        })?;
    let driver = Driver::start_tls(transport);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    drop(driver);
    Ok(())
}

/// A resumed session is not verified, so a CA that has been switched off since would still count.
#[tokio::test]
async fn every_connection_of_a_phone_has_the_certificate_verified() {
    let (ca, addr, mut told) = server("Test CA").await;
    let provider = RustlsProvider::with_ca_pem(ca.pem().as_bytes()).unwrap();
    for connection in 1..=3 {
        connect(&provider, addr.port()).await.unwrap();
        let kind = told.recv().await.unwrap();
        assert_ne!(kind, HandshakeKind::Resumed, "connection {connection}");
    }
}

#[cfg(target_os = "android")]
#[tokio::test]
async fn a_root_that_is_switched_off_counts_from_the_next_connection() {
    use std::sync::Mutex;
    static TRUSTED: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());
    let (ca, addr, _told) = server("Test CA").await;
    let (other, ..) = server("Other CA").await;
    let other_pem = other.pem();
    let (ca, other) = (ca.der(), other.der());
    wisesip_tls_rustls::android::read_roots_with(|| Ok(TRUSTED.lock().unwrap().clone()));

    *TRUSTED.lock().unwrap() = vec![ca.to_vec(), other.to_vec()];
    let provider = RustlsProvider::system().unwrap();
    assert_eq!(connect(&provider, addr.port()).await, Ok(()));
    *TRUSTED.lock().unwrap() = vec![other.to_vec()];
    let refused = connect(&provider, addr.port()).await.unwrap_err();
    assert_eq!(refused.kind, TlsErrorKind::UnknownIssuer);
    *TRUSTED.lock().unwrap() = vec![other.to_vec(), ca.to_vec()];
    assert_eq!(connect(&provider, addr.port()).await, Ok(()));

    // The list cannot be read, or is empty: the app's own CA goes on, and a refusal says so.
    TRUSTED.lock().unwrap().clear();
    let lookup = "loading the OS trust roots: none found";
    let refused = connect(&provider, addr.port()).await.unwrap_err();
    assert_eq!(
        (refused.kind, refused.detail.as_str()),
        (TlsErrorKind::Io, lookup)
    );
    let provider = RustlsProvider::with_ca_pem(other_pem.as_bytes()).unwrap();
    let refused = connect(&provider, addr.port()).await.unwrap_err();
    assert_eq!(refused.kind, TlsErrorKind::UnknownIssuer);
    assert!(refused.detail.ends_with(lookup), "{}", refused.detail);
}

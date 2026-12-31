//! Servers on the internet with a certificate of a public CA. `scripts/verify-mobile-tls.sh` runs
//! this on an iOS simulator; elsewhere: `cargo test -p wisesip-tls-rustls -- --ignored`.

use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
use wisesip_core::TlsTransport;
use wisesip_tls_rustls::RustlsProvider;

const SERVERS: [&str; 2] = ["www.iana.org", "www.google.com"];

async fn reach_all(provider: &RustlsProvider) {
    for host in SERVERS {
        if let Err(error) = TlsTransport::connect_host(host, 443, provider).await {
            panic!("{host}: {error}");
        }
    }
}

#[tokio::test]
#[ignore = "needs the internet"]
async fn a_public_certificate_is_trusted_without_a_ca_file() {
    reach_all(&RustlsProvider::system().unwrap()).await;
}

#[tokio::test]
#[ignore = "needs the internet"]
async fn a_private_ca_does_not_take_the_place_of_the_public_ones() {
    let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let private = params.self_signed(&KeyPair::generate().unwrap()).unwrap();
    reach_all(&RustlsProvider::with_ca_pem(private.pem().as_bytes()).unwrap()).await;
}

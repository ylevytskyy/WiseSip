//! A CA file that cannot be used is reported as such, not as a failed handshake.

use std::io;
use wisesip_core::{TlsError, TlsErrorKind};
use wisesip_tls_rustls::RustlsProvider;

fn temp_file(label: &str, content: &[u8]) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("wisesip-ca-file-{}-{label}", std::process::id()));
    std::fs::write(&path, content).unwrap();
    path
}

#[test]
fn a_missing_ca_file_is_a_ca_file_error() {
    let path = std::env::temp_dir().join(format!("wisesip-no-such-ca-{}", std::process::id()));
    let error = RustlsProvider::with_ca_file(&path)
        .err()
        .expect("no such file");
    assert_eq!(error.kind, TlsErrorKind::CaFile, "{error}");
    assert!(
        error.to_string().starts_with("the CA file cannot be used"),
        "{error}"
    );
}

#[test]
fn a_ca_file_without_a_certificate_is_a_ca_file_error() {
    let path = temp_file("empty", b"not a certificate\n");
    let error = RustlsProvider::with_ca_file(&path)
        .err()
        .expect("no certificate");
    assert_eq!(error.kind, TlsErrorKind::CaFile, "{error}");
    let _ = std::fs::remove_file(path);
}

#[test]
fn a_ca_file_error_converts_to_invalid_data_carrying_the_tls_error() {
    let error = RustlsProvider::with_ca_pem(b"")
        .err()
        .expect("no certificate");
    let io_error = io::Error::from(error);
    assert_eq!(io_error.kind(), io::ErrorKind::InvalidData);
    let inner = io_error
        .get_ref()
        .unwrap()
        .downcast_ref::<TlsError>()
        .unwrap();
    assert_eq!(inner.kind, TlsErrorKind::CaFile);
}

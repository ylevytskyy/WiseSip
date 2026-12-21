//! TLS for WiseSip through rustls with the ring backend. This is the only crate that holds TLS
//! crypto; the Core sees it through [`TlsProvider`].
#![forbid(unsafe_code)]

use rustls_pki_types::{CertificateDer, ServerName, pem::PemObject};
use std::{path::Path, sync::Arc};
use tokio::net::TcpStream;
use tokio_rustls::{
    TlsConnector,
    rustls::{
        CertificateError, ClientConfig, Error as RustlsError, RootCertStore,
        crypto::ring::default_provider,
    },
};
use wisesip_core::{
    TlsStream,
    tls::{TlsConnecting, TlsError, TlsErrorKind, TlsProvider},
};

/// Verifies the server's certificate against the OS trust roots plus any CA given. TLS 1.2 and
/// 1.3. An IP-address host is checked against the certificate's IP addresses.
#[derive(Clone)]
pub struct RustlsProvider {
    connector: TlsConnector,
}

fn failure(kind: TlsErrorKind, detail: impl ToString) -> TlsError {
    TlsError {
        kind,
        detail: detail.to_string(),
    }
}

impl RustlsProvider {
    /// Trust what the operating system trusts.
    pub fn system() -> Result<Self, TlsError> {
        Self::from_roots(system_roots()?)
    }

    /// Trust the OS roots plus the certificates in the PEM file at `path`.
    pub fn with_ca_file(path: &Path) -> Result<Self, TlsError> {
        let pem = std::fs::read(path)
            .map_err(|e| failure(TlsErrorKind::CaFile, format!("{}: {e}", path.display())))?;
        Self::with_ca_pem(&pem)
    }

    /// Trust the OS roots plus the certificates in `pem`.
    pub fn with_ca_pem(pem: &[u8]) -> Result<Self, TlsError> {
        let mut roots = system_roots_or_empty();
        let mut added = 0;
        for cert in CertificateDer::pem_slice_iter(pem) {
            let cert = cert.map_err(|e| failure(TlsErrorKind::CaFile, format!("CA PEM: {e}")))?;
            roots
                .add(cert)
                .map_err(|e| failure(TlsErrorKind::CaFile, format!("CA certificate: {e}")))?;
            added += 1;
        }
        if added == 0 {
            return Err(failure(TlsErrorKind::CaFile, "CA PEM holds no certificate"));
        }
        Self::from_roots(roots)
    }

    fn from_roots(roots: RootCertStore) -> Result<Self, TlsError> {
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(|e| failure(TlsErrorKind::Handshake, e))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(RustlsProvider {
            connector: TlsConnector::from(Arc::new(config)),
        })
    }
}

fn system_roots() -> Result<RootCertStore, TlsError> {
    let loaded = rustls_native_certs::load_native_certs();
    if loaded.certs.is_empty()
        && let Some(first) = loaded.errors.first()
    {
        return Err(failure(
            TlsErrorKind::Io,
            format!("loading the OS trust roots: {first}"),
        ));
    }
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(loaded.certs);
    Ok(roots)
}

/// With an explicit CA the OS roots are a bonus: if they cannot be loaded, the CA still works.
fn system_roots_or_empty() -> RootCertStore {
    system_roots().unwrap_or_else(|_| RootCertStore::empty())
}

/// Sort a failed handshake by what the certificate verifier said; a failure of the connection
/// itself is `Io`.
fn handshake_error(error: std::io::Error) -> TlsError {
    let Some(rustls_error) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<RustlsError>())
    else {
        return failure(TlsErrorKind::Io, error);
    };
    let kind = match rustls_error {
        RustlsError::InvalidCertificate(
            CertificateError::Expired
            | CertificateError::ExpiredContext { .. }
            | CertificateError::NotValidYet
            | CertificateError::NotValidYetContext { .. },
        ) => TlsErrorKind::Expired,
        RustlsError::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
        ) => TlsErrorKind::WrongName,
        RustlsError::InvalidCertificate(CertificateError::UnknownIssuer) => {
            TlsErrorKind::UnknownIssuer
        }
        _ => TlsErrorKind::Handshake,
    };
    failure(kind, rustls_error)
}

impl TlsProvider for RustlsProvider {
    fn connect(&self, server_name: &str, tcp: TcpStream) -> TlsConnecting {
        let connector = self.connector.clone();
        let name = ServerName::try_from(server_name.to_string());
        Box::pin(async move {
            let name = name.map_err(|e| failure(TlsErrorKind::Handshake, e))?;
            let stream = connector
                .connect(name, tcp)
                .await
                .map_err(handshake_error)?;
            Ok(Box::new(stream) as Box<dyn TlsStream>)
        })
    }
}

//! TLS for WiseSip through rustls with the ring backend. This is the only crate that holds TLS
//! crypto; the Core sees it through [`TlsProvider`].
#![forbid(unsafe_code)]

// Every Apple system but macOS, whose roots can be listed.
#[cfg(target_os = "android")]
pub mod android;
#[cfg(all(target_vendor = "apple", any(not(target_os = "macos"), test)))]
mod apple;

use rustls_pki_types::{CertificateDer, ServerName, pem::PemObject};
use std::{path::Path, sync::Arc};
use tokio::net::TcpStream;
#[cfg(all(target_vendor = "apple", not(target_os = "macos")))]
use tokio_rustls::rustls::client::Resumption;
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

/// Verifies the server's certificate against the OS trust roots plus any CA given; on iOS, which
/// does not list its roots, the OS itself judges it (ADR 0013). TLS 1.2 and 1.3. An IP-address host
/// is checked against the certificate's IP addresses.
#[derive(Clone)]
pub struct RustlsProvider {
    connector: TlsConnector,
    /// Why the roots of the system are not trusted, when only the app's CAs are.
    missing: Option<String>,
    /// The CAs the app named, for the connector of the next connection.
    #[cfg(target_os = "android")]
    private: RootCertStore,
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
        Self::trusting(RootCertStore::empty())
    }

    /// Trust the OS roots plus the certificates in the PEM file at `path`.
    pub fn with_ca_file(path: &Path) -> Result<Self, TlsError> {
        let pem = std::fs::read(path)
            .map_err(|e| failure(TlsErrorKind::CaFile, format!("{}: {e}", path.display())))?;
        Self::with_ca_pem(&pem)
    }

    /// Trust the OS roots plus the certificates in `pem`.
    pub fn with_ca_pem(pem: &[u8]) -> Result<Self, TlsError> {
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(pem) {
            let cert = cert.map_err(|e| failure(TlsErrorKind::CaFile, format!("CA PEM: {e}")))?;
            roots
                .add(cert)
                .map_err(|e| failure(TlsErrorKind::CaFile, format!("CA certificate: {e}")))?;
        }
        if roots.is_empty() {
            return Err(failure(TlsErrorKind::CaFile, "CA PEM holds no certificate"));
        }
        Self::trusting(roots)
    }

    /// Trust the OS and the CAs in `private`.
    fn trusting(private: RootCertStore) -> Result<Self, TlsError> {
        let provider = Arc::new(default_provider());
        let builder = ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| failure(TlsErrorKind::Handshake, e))?;
        #[cfg(all(target_vendor = "apple", not(target_os = "macos")))]
        let (config, missing) = {
            let verifier = apple::SystemVerifier::new(private, provider);
            // "Dangerous" is rustls's word for any verifier but its own.
            let mut config = builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(verifier))
                .with_no_client_auth();
            // Nobody verifies the certificate of a resumed session, and the owner of the phone can
            // stop trusting its CA while the app runs.
            config.resumption = Resumption::disabled();
            (config, None)
        };
        #[cfg(not(all(target_vendor = "apple", not(target_os = "macos"))))]
        let (config, missing) = {
            #[cfg(target_os = "android")]
            let private = private.clone();
            let (roots, missing) = merged(system_roots(), private)?;
            let config = builder.with_root_certificates(roots).with_no_client_auth();
            (config, missing)
        };
        Ok(RustlsProvider {
            connector: TlsConnector::from(Arc::new(config)),
            missing,
            #[cfg(target_os = "android")]
            private,
        })
    }

    /// Android's list of roots is read for every connection, as its owner can change it while the
    /// app runs. A new configuration has no session to resume either, so the certificate is verified.
    /// Reading takes some 50 ms, so it keeps off the threads that carry a call.
    #[cfg(target_os = "android")]
    async fn for_next_connection(self) -> Result<Self, TlsError> {
        tokio::task::spawn_blocking(move || Self::trusting(self.private))
            .await
            .map_err(|e| failure(TlsErrorKind::Io, format!("loading the OS trust roots: {e}")))?
    }

    #[cfg(not(target_os = "android"))]
    async fn for_next_connection(self) -> Result<Self, TlsError> {
        Ok(self)
    }
}

/// The roots of the system and the CAs in `private`, and why the former are missing if they are.
#[cfg(any(not(target_vendor = "apple"), target_os = "macos", test))]
fn merged(
    system: Result<RootCertStore, TlsError>,
    private: RootCertStore,
) -> Result<(RootCertStore, Option<String>), TlsError> {
    match system {
        Ok(mut roots) => {
            roots.extend(private.roots);
            Ok((roots, None))
        }
        Err(why) if private.is_empty() => Err(why),
        // With an explicit CA the OS roots are a bonus: if they cannot be loaded, the CA still works.
        Err(why) => Ok((private, Some(why.detail))),
    }
}

/// The roots a lookup found. One that found none is an error, and `why` says what went wrong if the
/// lookup knows: with an empty store every server would be "from an unknown issuer".
#[cfg(any(not(target_vendor = "apple"), target_os = "macos", test))]
fn found(certs: Vec<CertificateDer<'_>>, why: Option<String>) -> Result<RootCertStore, TlsError> {
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(certs);
    if roots.is_empty() {
        let why = why.unwrap_or_else(|| "none found".into());
        return Err(failure(
            TlsErrorKind::Io,
            format!("loading the OS trust roots: {why}"),
        ));
    }
    Ok(roots)
}

#[cfg(all(
    not(target_os = "android"),
    any(not(target_vendor = "apple"), target_os = "macos")
))]
fn system_roots() -> Result<RootCertStore, TlsError> {
    let loaded = rustls_native_certs::load_native_certs();
    found(loaded.certs, loaded.errors.first().map(ToString::to_string))
}

#[cfg(target_os = "android")]
fn system_roots() -> Result<RootCertStore, TlsError> {
    match android::read() {
        Ok(certs) => found(certs.into_iter().map(CertificateDer::from).collect(), None),
        Err(why) => found(Vec::new(), Some(why)),
    }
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

/// `refusal`; that of an unknown issuer with the reason why the roots of the system are `missing`.
fn told_with(mut refusal: TlsError, missing: Option<&str>) -> TlsError {
    if let (TlsErrorKind::UnknownIssuer, Some(why)) = (refusal.kind, missing) {
        refusal.detail = format!("{}; {why}", refusal.detail);
    }
    refusal
}

impl TlsProvider for RustlsProvider {
    fn connect(&self, server_name: &str, tcp: TcpStream) -> TlsConnecting {
        let provider = self.clone();
        let name = ServerName::try_from(server_name.to_string());
        Box::pin(async move {
            let name = name.map_err(|e| failure(TlsErrorKind::Handshake, e))?;
            let RustlsProvider {
                connector, missing, ..
            } = provider.for_next_connection().await?;
            let stream = connector
                .connect(name, tcp)
                .await
                .map_err(|e| told_with(handshake_error(e), missing.as_deref()))?;
            Ok(Box::new(stream) as Box<dyn TlsStream>)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a_root() -> CertificateDer<'static> {
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.self_signed(&key).unwrap().der().clone()
    }

    fn a_store() -> RootCertStore {
        found(vec![a_root()], None).unwrap()
    }

    #[test]
    fn a_lookup_that_finds_no_roots_and_no_reason_is_an_error() {
        let why = found(Vec::new(), None).unwrap_err();
        assert_eq!(why.kind, TlsErrorKind::Io);
        assert_eq!(why.detail, "loading the OS trust roots: none found");
    }

    #[test]
    fn a_lookup_that_fails_says_why() {
        let why = found(Vec::new(), Some("no access".into())).unwrap_err();
        assert_eq!(why.kind, TlsErrorKind::Io);
        assert_eq!(why.detail, "loading the OS trust roots: no access");
    }

    #[test]
    fn a_lookup_that_finds_only_what_is_no_certificate_is_an_error() {
        let why = found(vec![CertificateDer::from(vec![1, 2, 3])], None).unwrap_err();
        assert_eq!(why.detail, "loading the OS trust roots: none found");
    }

    #[test]
    fn some_roots_are_enough_whatever_else_failed() {
        assert_eq!(found(vec![a_root()], Some("one".into())).unwrap().len(), 1);
    }

    #[test]
    fn the_system_and_the_ca_of_the_app_are_trusted_together() {
        assert_eq!(merged(Ok(a_store()), a_store()).unwrap().0.len(), 2);
    }

    #[test]
    fn without_the_system_the_ca_of_the_app_is_trusted_alone_and_nothing_without_it() {
        let failed = || found(Vec::new(), Some("no access".into()));
        let (roots, missing) = merged(failed(), a_store()).unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(
            missing.as_deref(),
            Some("loading the OS trust roots: no access")
        );
        assert!(merged(failed(), RootCertStore::empty()).is_err());
    }

    #[test]
    fn a_stranger_is_told_with_the_lookup_that_failed_if_one_did() {
        let stranger = || {
            std::io::Error::other(RustlsError::InvalidCertificate(
                CertificateError::UnknownIssuer,
            ))
        };
        let plain = handshake_error(stranger());
        assert_eq!(told_with(plain.clone(), None).detail, plain.detail);
        let told = told_with(plain.clone(), Some("loading the OS trust roots: no access"));
        assert_eq!(told.kind, TlsErrorKind::UnknownIssuer);
        assert_eq!(
            told.detail,
            format!("{}; loading the OS trust roots: no access", plain.detail)
        );
    }
}

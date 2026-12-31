//! The system's trust on iOS, which has no list of roots to read: Apple's Security framework
//! judges the certificate itself (ADR 0013). Compiled for macOS in tests only.

use core_foundation::{date::CFDate, error::CFError};
use rustls_pki_types::{CertificateDer, ServerName, UnixTime};
use security_framework::{
    base::Error as OsError, certificate::SecCertificate, policy::SecPolicy,
    secure_transport::SslProtocolSide, trust::SecTrust,
};
use std::sync::Arc;
use tokio_rustls::rustls::{
    CertificateError, DigitallySignedStruct, Error, OtherError, RootCertStore, SignatureScheme,
    client::{
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
        verify_server_cert_signed_by_trust_anchor, verify_server_name,
    },
    crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature},
    server::ParsedCertificate,
};

// What SecTrustEvaluateWithError says (SecBase.h).
const ERR_CERTIFICATE_EXPIRED: isize = -67818;
const ERR_CERTIFICATE_NOT_VALID_YET: isize = -67819;
const ERR_CERTIFICATE_REVOKED: isize = -67820;
const ERR_HOST_NAME_MISMATCH: isize = -67602;
const ERR_NOT_TRUSTED: isize = -67843;
const ERR_CREATE_CHAIN_FAILED: isize = -25318;

/// 2001-01-01, where Apple's time begins, in seconds of Unix time.
const APPLE_EPOCH: f64 = 978_307_200.0;

/// Trusts what Apple's system trusts, and the CAs the app names.
#[derive(Debug)]
pub(crate) struct SystemVerifier {
    /// The CAs the app names, judged as on every other platform; empty without any.
    private: RootCertStore,
    provider: Arc<CryptoProvider>,
}

impl SystemVerifier {
    pub(crate) fn new(private: RootCertStore, provider: Arc<CryptoProvider>) -> Self {
        SystemVerifier { private, provider }
    }
}

impl ServerCertVerifier for SystemVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let cert = ParsedCertificate::try_from(end_entity)?;
        let algorithms = self.provider.signature_verification_algorithms.all;
        // Trusted by either is trusted, as with one list of roots.
        let by_private = verify_server_cert_signed_by_trust_anchor(
            &cert,
            &self.private,
            intermediates,
            now,
            algorithms,
        )
        .and_then(|()| verify_server_name(&cert, server_name));
        let Err(refusal) = by_private else {
            return Ok(ServerCertVerified::assertion());
        };
        system_trusts(end_entity, intermediates, server_name, ocsp_response, now).map_err(
            |why| match (&why, &refusal) {
                // The name alone is wrong, or webpki only misses the issuer: Apple knows better.
                (Error::InvalidCertificate(CertificateError::NotValidForName), _)
                | (_, Error::InvalidCertificate(CertificateError::UnknownIssuer)) => why,
                // A fault that webpki finds is told as on the other platforms.
                _ => refusal,
            },
        )?;
        // Apple has checked the name; this is the check every other platform makes.
        verify_server_name(&cert, server_name)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls12_signature(message, cert, dss, algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let algorithms = &self.provider.signature_verification_algorithms;
        verify_tls13_signature(message, cert, dss, algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Asks the Security framework whether the chain is one of a TLS server named `server_name` at
/// `now`. It fetches nothing over the network, so a handshake does not wait for a third party.
fn system_trusts(
    end_entity: &CertificateDer<'_>,
    intermediates: &[CertificateDer<'_>],
    server_name: &ServerName<'_>,
    ocsp_response: &[u8],
    now: UnixTime,
) -> Result<(), Error> {
    let chain = std::iter::once(end_entity)
        .chain(intermediates)
        .map(|cert| {
            SecCertificate::from_der(cert)
                .map_err(|_| Error::InvalidCertificate(CertificateError::BadEncoding))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let name = server_name.to_str();
    let name = name.strip_suffix('.').unwrap_or(&name);
    let judge = |policy| evaluate(&chain, policy, ocsp_response, now);
    let server = |name| judge(SecPolicy::create_ssl(SslProtocolSide::SERVER, name));
    let Err(mut refusal) = server(Some(name))? else {
        return Ok(());
    };
    // Of several faults Apple names one, so a refusal has it asked again. No answer from here on
    // makes a certificate trusted.
    if refusal.code() == ERR_HOST_NAME_MISMATCH {
        match server(None)? {
            Ok(()) => return Err(CertificateError::NotValidForName.into()),
            Err(worse) => refusal = worse,
        }
    }
    let why = match refusal.code() {
        ERR_CERTIFICATE_EXPIRED | ERR_CERTIFICATE_NOT_VALID_YET => CertificateError::Expired,
        ERR_CERTIFICATE_REVOKED => CertificateError::Revoked,
        ERR_NOT_TRUSTED | ERR_CREATE_CHAIN_FAILED => CertificateError::UnknownIssuer,
        // Without Apple's rules for TLS servers: is the issuer unknown?
        code => match judge(SecPolicy::create_x509())? {
            Err(e) if matches!(e.code(), ERR_NOT_TRUSTED | ERR_CREATE_CHAIN_FAILED) => {
                CertificateError::UnknownIssuer
            }
            _ => CertificateError::Other(OtherError(Arc::from(Box::from(format!(
                "{refusal} ({code})"
            ))))),
        },
    };
    Err(Error::InvalidCertificate(why))
}

/// Apple's answer for the chain under `policy`; the outer error is a service that cannot be asked.
fn evaluate(
    chain: &[SecCertificate],
    policy: SecPolicy,
    ocsp_response: &[u8],
    now: UnixTime,
) -> Result<Result<(), CFError>, Error> {
    let unusable = |e: OsError| Error::General(format!("the system's trust service: {e}"));
    let at = CFDate::new(now.as_secs() as f64 - APPLE_EPOCH);
    let mut trust = SecTrust::create_with_certificates(chain, &[policy]).map_err(unusable)?;
    trust.set_trust_verify_date(&at).map_err(unusable)?;
    trust.set_network_fetch_allowed(false).map_err(unusable)?;
    if !ocsp_response.is_empty() {
        trust
            .set_trust_ocsp_response(std::iter::once(ocsp_response))
            .map_err(unusable)?;
    }
    Ok(trust.evaluate_with_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rcgen::{
        BasicConstraints, Certificate, CertificateParams, DistinguishedName, DnType, DnValue,
        ExtendedKeyUsagePurpose, IsCa, KeyPair,
    };
    use rustls_pki_types::pem::PemObject;
    use std::time::Duration;
    use tokio_rustls::rustls::crypto::ring::default_provider;
    use wisesip_core::TlsErrorKind;

    /// The chain www.iana.org sent on 2026-12-31: its certificate is valid from 2026-12-27 to
    /// 2027-02-25 and leads to a root that Apple trusts.
    const PUBLIC_CHAIN: &[u8] = include_bytes!("../tests/data/www.iana.org.pem");
    const IN_2027_JANUARY: u64 = 1_800_000_000;
    const IN_2026_JANUARY: u64 = 1_767_225_600;
    const IN_2028_JANUARY: u64 = 1_830_297_600;

    fn public_chain() -> Vec<CertificateDer<'static>> {
        CertificateDer::pem_slice_iter(PUBLIC_CHAIN)
            .map(Result::unwrap)
            .collect()
    }

    struct Authority {
        cert: Certificate,
        key: KeyPair,
    }

    fn authority(name: &str) -> Authority {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.distinguished_name.push(DnType::CommonName, name);
        let cert = params.self_signed(&key).unwrap();
        Authority { cert, key }
    }

    /// A certificate of `authority` for `name`, with a lifetime and a use that Apple accepts.
    fn issued(authority: &Authority, name: &str) -> Vec<CertificateDer<'static>> {
        issued_until(authority, name, 2027)
    }

    fn issued_until(authority: &Authority, name: &str, year: i32) -> Vec<CertificateDer<'static>> {
        let mut params = CertificateParams::new(vec![name.to_string()]).unwrap();
        params.not_before = rcgen::date_time_ymd(2026, 12, 1);
        params.not_after = rcgen::date_time_ymd(year, 3, 1);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let key = KeyPair::generate().unwrap();
        let cert = params
            .signed_by(&key, &authority.cert, &authority.key)
            .unwrap();
        vec![cert.der().clone()]
    }

    fn judge(
        private: Option<&Authority>,
        chain: &[CertificateDer<'static>],
        name: &str,
        at: u64,
    ) -> Result<(), TlsErrorKind> {
        let mut roots = RootCertStore::empty();
        if let Some(ca) = private {
            roots.add(ca.cert.der().clone()).unwrap();
        }
        let verifier = SystemVerifier::new(roots, Arc::new(default_provider()));
        let name = ServerName::try_from(name.to_string()).unwrap();
        let now = UnixTime::since_unix_epoch(Duration::from_secs(at));
        match verifier.verify_server_cert(&chain[0], &chain[1..], &name, &[], now) {
            Ok(_) => Ok(()),
            Err(why) => Err(crate::handshake_error(std::io::Error::other(why)).kind),
        }
    }

    #[test]
    fn a_public_chain_is_trusted_without_a_ca_of_the_app() {
        let judged = judge(None, &public_chain(), "www.iana.org", IN_2027_JANUARY);
        assert_eq!(judged, Ok(()));
    }

    #[test]
    fn a_public_chain_is_trusted_beside_a_ca_of_the_app() {
        let ca = authority("Test CA");
        let judged = judge(Some(&ca), &public_chain(), "www.iana.org", IN_2027_JANUARY);
        assert_eq!(judged, Ok(()));
    }

    /// A CA with the name of the one that issued the public certificate, valid until `year`.
    fn namesake(year: i32) -> Authority {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.not_after = rcgen::date_time_ymd(year, 1, 1);
        params.distinguished_name = DistinguishedName::new();
        for (field, text) in [
            (DnType::CountryName, "US"),
            (DnType::OrganizationName, "Google Trust Services"),
            (DnType::CommonName, "WE6"),
        ] {
            let text = DnValue::PrintableString(text.try_into().unwrap());
            params.distinguished_name.push(field, text);
        }
        let cert = params.self_signed(&key).unwrap();
        Authority { cert, key }
    }

    /// As on the other platforms, where webpki finds the way to the root past it.
    #[test]
    fn a_faulty_ca_certificate_that_is_not_needed_changes_no_answer() {
        let mut chain = public_chain();
        chain.insert(1, namesake(2020).cert.der().clone());
        let judge = |name| judge(None, &chain, name, IN_2027_JANUARY);
        assert_eq!(judge("www.iana.org"), Ok(()));
        assert_eq!(judge("www.example.org"), Err(TlsErrorKind::WrongName));
    }

    #[test]
    fn a_ca_of_the_app_with_the_name_of_a_public_one_does_not_hide_it() {
        let namesake = namesake(2999);
        let judged = judge(
            Some(&namesake),
            &public_chain(),
            "www.iana.org",
            IN_2027_JANUARY,
        );
        assert_eq!(judged, Ok(()));
        let for_another_name = judge(
            Some(&namesake),
            &public_chain(),
            "www.example.org",
            IN_2027_JANUARY,
        );
        assert_eq!(for_another_name, Err(TlsErrorKind::WrongName));
        let at_another_time = judge(
            Some(&namesake),
            &public_chain(),
            "www.iana.org",
            IN_2028_JANUARY,
        );
        assert_eq!(at_another_time, Err(TlsErrorKind::Expired));
    }

    #[test]
    fn a_public_chain_for_another_name_is_refused_as_that() {
        let judged = judge(None, &public_chain(), "www.example.org", IN_2027_JANUARY);
        assert_eq!(judged, Err(TlsErrorKind::WrongName));
    }

    #[test]
    fn a_public_chain_for_an_ip_address_is_refused_as_another_name() {
        let judged = judge(None, &public_chain(), "192.0.2.1", IN_2027_JANUARY);
        assert_eq!(judged, Err(TlsErrorKind::WrongName));
    }

    #[test]
    fn a_public_chain_that_has_expired_is_refused_as_that() {
        let judged = judge(None, &public_chain(), "www.iana.org", IN_2028_JANUARY);
        assert_eq!(judged, Err(TlsErrorKind::Expired));
    }

    #[test]
    fn a_public_chain_that_is_not_valid_yet_is_refused_for_its_dates() {
        let judged = judge(None, &public_chain(), "www.iana.org", IN_2026_JANUARY);
        assert_eq!(judged, Err(TlsErrorKind::Expired));
    }

    #[test]
    fn a_private_ca_is_trusted_only_when_the_app_names_it() {
        let (ca, other) = (authority("Test CA"), authority("Other CA"));
        let chain = issued(&ca, "pbx.example.org");
        let judge = |private| judge(private, &chain, "pbx.example.org", IN_2027_JANUARY);
        assert_eq!(judge(Some(&ca)), Ok(()));
        assert_eq!(judge(None), Err(TlsErrorKind::UnknownIssuer));
        assert_eq!(judge(Some(&other)), Err(TlsErrorKind::UnknownIssuer));
    }

    /// What webpki says of it on the other platforms, whatever else Apple dislikes.
    #[test]
    fn a_stranger_whose_certificate_breaks_apples_rules_too_is_an_unknown_issuer() {
        let stranger = authority("Unknown CA");
        let ten_years = issued_until(&stranger, "pbx.example.org", 2036);
        let judged = judge(None, &ten_years, "pbx.example.org", IN_2027_JANUARY);
        assert_eq!(judged, Err(TlsErrorKind::UnknownIssuer));

        let chain = issued(&stranger, "pbx.example.org");
        let judged = judge(None, &chain, "www.example.org", IN_2027_JANUARY);
        assert_eq!(judged, Err(TlsErrorKind::UnknownIssuer));
    }

    /// webpki looks at the dates first, then for the issuer, then at the name, and so do we.
    #[test]
    fn of_several_faults_the_one_told_is_that_of_the_other_platforms() {
        let (stranger, unrelated) = (authority("Unknown CA"), authority("Other CA"));
        let strange = issued(&stranger, "pbx.example.org");
        let itself = [stranger.cert.der().clone()];
        // A CA file that has nothing to do with the server changes no reason.
        for private in [None, Some(&unrelated)] {
            for at in [IN_2026_JANUARY, IN_2028_JANUARY] {
                let judged = judge(private, &strange, "pbx.example.org", at);
                assert_eq!(judged, Err(TlsErrorKind::Expired), "a stranger's at {at}");
                let judged = judge(private, &public_chain(), "www.example.org", at);
                assert_eq!(judged, Err(TlsErrorKind::Expired), "another name's at {at}");
            }
            let judged = judge(private, &itself, "pbx.example.org", IN_2027_JANUARY);
            assert_eq!(judged, Err(TlsErrorKind::Handshake), "a CA as a server");
        }
    }

    #[test]
    fn a_chain_whose_certificate_was_altered_is_refused() {
        let mut chain = public_chain();
        let mut altered = chain[0].to_vec();
        *altered.last_mut().unwrap() ^= 1;
        chain[0] = CertificateDer::from(altered);
        judge(None, &chain, "www.iana.org", IN_2027_JANUARY).unwrap_err();
    }
}

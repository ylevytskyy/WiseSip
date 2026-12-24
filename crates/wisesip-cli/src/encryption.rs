//! The media encryption flags, and the client set up as they say.

use clap::{Args, ValueEnum};
use std::path::PathBuf;
use wisesip_core::Client;

#[derive(Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
enum MediaEncryptionArg {
    #[default]
    Off,
    Optional,
    Required,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
enum KeyExchangeArg {
    #[default]
    Sdes,
    Dtls,
}

#[derive(Args, Default)]
pub(crate) struct EncryptionArgs {
    /// `required`: calls are SRTP or refused, with a key for each stream. `optional`: calls are
    /// SRTP when the far end can, else plain RTP. Both need `--transport tls`.
    #[arg(long, value_enum, default_value_t)]
    media_encryption: MediaEncryptionArg,
    /// How our offers ask to agree on the SRTP keys: in the SDP (`sdes`), or by a DTLS handshake
    /// on the media path (`dtls`). Offers of the far end are answered either way.
    #[arg(long, value_enum, default_value_t)]
    key_exchange: KeyExchangeArg,
    /// For tests: write a line to this file for every RTP packet, before encryption and after
    /// decryption: SSRC, sequence number, size and the SHA-256 of its payload.
    #[arg(long, hide = true)]
    debug_plain_hashes: Option<PathBuf>,
}

impl EncryptionArgs {
    #[cfg(feature = "srtp")]
    pub(crate) fn apply(self, client: Client) -> Result<Client, String> {
        use std::sync::Arc;
        use wisesip_core::{DtlsProvider, KeyExchange, MediaEncryption, SrtpProvider};
        let encryption = match self.media_encryption {
            MediaEncryptionArg::Off => MediaEncryption::Off,
            MediaEncryptionArg::Optional => MediaEncryption::Optional,
            MediaEncryptionArg::Required => MediaEncryption::Required,
        };
        let key_exchange = match self.key_exchange {
            KeyExchangeArg::Sdes => KeyExchange::Sdes,
            KeyExchangeArg::Dtls => KeyExchange::Dtls,
        };
        let provider: Arc<dyn SrtpProvider> = match &self.debug_plain_hashes {
            Some(path) => Arc::new(
                hashes::Hashing::create(path).map_err(|e| format!("{}: {e}", path.display()))?,
            ),
            None => Arc::new(wisesip_srtp_rustcrypto::RustCryptoSrtp),
        };
        #[cfg(feature = "dtls")]
        let dtls: Option<Arc<dyn DtlsProvider>> = match encryption {
            MediaEncryption::Off => None,
            _ => Some(Arc::new(
                wisesip_dtls::OpensslDtls::new().map_err(|e| format!("DTLS: {e}"))?,
            )),
        };
        #[cfg(not(feature = "dtls"))]
        let dtls: Option<Arc<dyn DtlsProvider>> = None;
        client
            .with_media_encryption(encryption, key_exchange, provider, dtls)
            .map_err(|e| e.to_string())
    }

    #[cfg(not(feature = "srtp"))]
    pub(crate) fn apply(self, client: Client) -> Result<Client, String> {
        let asked = (self.key_exchange, self.debug_plain_hashes);
        if self.media_encryption == MediaEncryptionArg::Off && asked == Default::default() {
            Ok(client)
        } else {
            Err("no SRTP provider in this build".to_string())
        }
    }
}

#[cfg(all(test, feature = "srtp"))]
mod tests {
    use super::*;
    use clap::Parser;
    use wisesip_core::{Driver, UdpTransport};

    #[derive(Parser)]
    struct Flags {
        #[command(flatten)]
        encryption: EncryptionArgs,
    }

    async fn over_udp(flags: &[&str]) -> Result<(), String> {
        let flags = Flags::try_parse_from([&["test"], flags].concat()).unwrap();
        let any = "127.0.0.1:0".parse().unwrap();
        let client = Client::new(Driver::start(UdpTransport::bind(any).await.unwrap()));
        flags.encryption.apply(client).map(drop)
    }

    #[tokio::test]
    async fn required_reaches_the_client_and_off_is_the_default() {
        assert_eq!(over_udp(&[]).await, Ok(()));
        assert_eq!(over_udp(&["--media-encryption", "off"]).await, Ok(()));
        assert_eq!(
            over_udp(&["--media-encryption", "required"]).await,
            Err("media encryption needs SIP over TLS".to_string())
        );
    }
}

/// The SRTP provider with a record of the plain payloads: `scripts/verify-srtp.sh` looks for
/// them in a capture, where none may be.
#[cfg(feature = "srtp")]
mod hashes {
    use std::{
        fs::File,
        io::{self, Write},
        path::Path,
        sync::{Arc, Mutex},
    };
    use wisesip_core::{SrtpError, SrtpKeys, SrtpProvider, SrtpSession, SrtpSuite};
    use wisesip_srtp_rustcrypto::RustCryptoSrtp;

    /// Our packets have the fixed RTP header only.
    const RTP_HEADER: usize = 12;

    type Log = Arc<Mutex<File>>;

    pub(super) struct Hashing(Log);

    impl Hashing {
        pub(super) fn create(path: &Path) -> io::Result<Hashing> {
            Ok(Hashing(Arc::new(Mutex::new(File::create(path)?))))
        }
    }

    struct HashingSession(Box<dyn SrtpSession>, Log);

    impl HashingSession {
        fn log(&self, packet: &[u8]) {
            let Some((header, payload)) = packet.split_at_checked(RTP_HEADER) else {
                return;
            };
            let hex =
                |bytes: &[u8]| -> String { bytes.iter().map(|b| format!("{b:02x}")).collect() };
            let line = format!(
                "{} {} {} {}\n",
                hex(&header[8..12]),
                u16::from_be_bytes([header[2], header[3]]),
                packet.len(),
                hex(&wisesip_crypto::sha256(payload)),
            );
            if let Ok(mut file) = self.1.lock() {
                let _ = file.write_all(line.as_bytes());
            }
        }
    }

    impl SrtpProvider for Hashing {
        fn session(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(HashingSession(RustCryptoSrtp.session(keys), self.0.clone()))
        }
        fn generate_keys(&self, suite: SrtpSuite) -> io::Result<SrtpKeys> {
            RustCryptoSrtp.generate_keys(suite)
        }
    }

    impl SrtpSession for HashingSession {
        fn rekeyed(&self, keys: &SrtpKeys) -> Box<dyn SrtpSession> {
            Box::new(HashingSession(self.0.rekeyed(keys), self.1.clone()))
        }
        fn protect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
            self.log(packet);
            self.0.protect_rtp(packet)
        }
        fn unprotect_rtp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
            self.0.unprotect_rtp(packet)?;
            self.log(packet);
            Ok(())
        }
        fn protect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
            self.0.protect_rtcp(packet)
        }
        fn unprotect_rtcp(&mut self, packet: &mut Vec<u8>) -> Result<(), SrtpError> {
            self.0.unprotect_rtcp(packet)
        }
    }
}

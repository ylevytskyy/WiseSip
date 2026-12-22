//! The media encryption a phone was started with, and the plugins that do it.

use crate::types::*;
use wisesip_core::{Client, Transport};

#[cfg_attr(not(feature = "srtp"), allow(dead_code))]
#[derive(Clone, Copy)]
enum Policy {
    Optional,
    Required,
}

/// The settings of `WsPhoneConfig`, checked to be ones we know. `policy` is `None` for Off.
#[derive(Clone, Copy)]
pub(crate) struct Encryption {
    policy: Option<Policy>,
    #[cfg_attr(not(feature = "srtp"), allow(dead_code))]
    dtls: bool,
}

impl Encryption {
    pub(crate) fn new(media_encryption: i32, key_exchange: i32) -> Result<Encryption, WsStatus> {
        Ok(Encryption {
            policy: match media_encryption {
                WS_MEDIA_ENCRYPTION_OFF => None,
                WS_MEDIA_ENCRYPTION_OPTIONAL => Some(Policy::Optional),
                WS_MEDIA_ENCRYPTION_REQUIRED => Some(Policy::Required),
                _ => return Err(WS_ERR_UNSUPPORTED),
            },
            dtls: match key_exchange {
                WS_KEY_EXCHANGE_SDES => false,
                WS_KEY_EXCHANGE_DTLS => true,
                _ => return Err(WS_ERR_UNSUPPORTED),
            },
        })
    }

    /// Why a phone over `transport` cannot have it, if it cannot: known before it connects.
    #[cfg(feature = "srtp")]
    pub(crate) fn check(self, transport: Transport) -> Result<(), String> {
        use wisesip_core::MediaEncryptionError::{NeedsTls, NoDtls};
        match self.policy {
            None => Ok(()),
            Some(_) if transport != Transport::Tls => Err(NeedsTls.to_string()),
            Some(_) if self.dtls && !cfg!(feature = "dtls") => Err(NoDtls.to_string()),
            Some(_) => Ok(()),
        }
    }

    #[cfg(not(feature = "srtp"))]
    pub(crate) fn check(self, _: Transport) -> Result<(), String> {
        match self.policy {
            None => Ok(()),
            Some(_) => Err("no SRTP provider in this build".to_string()),
        }
    }

    /// `client` with the encryption on; the Core refuses what `check` does.
    #[cfg(feature = "srtp")]
    pub(crate) fn apply(self, client: Client) -> Result<Client, String> {
        use std::sync::Arc;
        use wisesip_core::{DtlsProvider, KeyExchange, MediaEncryption};
        let encryption = match self.policy {
            None => return Ok(client),
            Some(Policy::Optional) => MediaEncryption::Optional,
            Some(Policy::Required) => MediaEncryption::Required,
        };
        let key_exchange = if self.dtls {
            KeyExchange::Dtls
        } else {
            KeyExchange::Sdes
        };
        #[cfg(feature = "dtls")]
        let dtls: Option<Arc<dyn DtlsProvider>> = Some(Arc::new(
            wisesip_dtls::OpensslDtls::new().map_err(|e| format!("DTLS: {e}"))?,
        ));
        #[cfg(not(feature = "dtls"))]
        let dtls: Option<Arc<dyn DtlsProvider>> = None;
        let srtp = Arc::new(wisesip_srtp_rustcrypto::RustCryptoSrtp);
        client
            .with_media_encryption(encryption, key_exchange, srtp, dtls)
            .map_err(|e| e.to_string())
    }

    #[cfg(not(feature = "srtp"))]
    pub(crate) fn apply(self, client: Client) -> Result<Client, String> {
        // `check` has let only Off through.
        Ok(client)
    }
}

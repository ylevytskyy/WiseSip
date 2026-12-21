//! What the secure-phone tests share: phones on a `TestProxy`, a cipher that encrypts nothing (for
//! the perturbation), and the check that nothing the proxy relayed carries a text.

#![allow(dead_code)]

use std::{collections::HashSet, time::Duration};
use tokio::sync::mpsc;
use wisesip_core::{
    Account, AudioFeed, CipherError, Client, CommandError, Decrypted, Driver, E2E_MESSAGE_TYPES,
    E2eEngine, E2eEvent, IdentityKey, KeyBundle, MediaType, MessageCipher, Phone, PhoneConfig,
    PhoneEvent, PhoneHandle, PhoneMedia, SecureEvent, SecurePhone, Transport, UdpTransport,
    VideoFeed, default_message_types, envelope,
};
use wisesip_testproxy::TestProxy;

pub const DOMAIN: &str = "127.0.0.1";
/// How long a test waits for something it has told a phone to do.
pub const WAIT: Duration = Duration::from_secs(60);

/// A cipher with no crypto: plaintext in, plaintext out. Only for the perturbation tests.
pub struct NoopCipher {
    identity: IdentityKey,
    counter: u64,
    sessions: HashSet<(String, IdentityKey)>,
}

const BUNDLE_MAGIC: u8 = 0xB0;

impl NoopCipher {
    pub fn new(seed: u8) -> Self {
        Self {
            identity: IdentityKey([seed; 32]),
            counter: 0,
            sessions: HashSet::new(),
        }
    }
}

impl MessageCipher for NoopCipher {
    fn identity(&self) -> IdentityKey {
        self.identity
    }

    fn random(&mut self, out: &mut [u8]) {
        for byte in out.iter_mut() {
            self.counter += 1;
            *byte = self.counter.to_le_bytes()[0] ^ self.identity.0[0];
        }
    }

    fn new_bundle(&mut self, _peer: &str) -> KeyBundle {
        let mut bundle = vec![BUNDLE_MAGIC];
        bundle.extend_from_slice(&self.identity.0);
        KeyBundle(bundle)
    }

    fn bundle_identity(&self, bundle: &KeyBundle) -> Result<IdentityKey, CipherError> {
        match bundle.0.as_slice() {
            [BUNDLE_MAGIC, key @ ..] if key.len() == 32 => {
                Ok(IdentityKey(key.try_into().expect("32 bytes")))
            }
            _ => Err(CipherError::BadBundle),
        }
    }

    fn start_session(
        &mut self,
        peer: &str,
        bundle: &KeyBundle,
    ) -> Result<IdentityKey, CipherError> {
        let identity = self.bundle_identity(bundle)?;
        self.sessions.insert((peer.to_owned(), identity));
        Ok(identity)
    }

    fn has_session(&self, peer: &str, identity: &IdentityKey) -> bool {
        self.sessions.contains(&(peer.to_owned(), *identity))
    }

    fn encrypt(
        &mut self,
        peer: &str,
        identity: &IdentityKey,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, CipherError> {
        if !self.has_session(peer, identity) {
            return Err(CipherError::NoSession);
        }
        // Type byte 0 (pre-key framing), our identity, the plaintext as it is.
        let mut message = vec![0];
        message.extend_from_slice(&self.identity.0);
        message.extend_from_slice(plaintext);
        Ok(message)
    }

    fn decrypt(&mut self, peer: &str, message: &[u8]) -> Result<Decrypted, CipherError> {
        let (Some(0), Some(sender)) = (message.first(), message.get(1..33)) else {
            return Err(CipherError::Undecryptable);
        };
        let sender = IdentityKey(sender.try_into().expect("32 bytes"));
        self.sessions.insert((peer.to_owned(), sender));
        Ok(Decrypted {
            plaintext: message[33..].to_vec(),
            sender,
        })
    }

    fn forget(&mut self, peer: &str, identity: &IdentityKey) {
        self.sessions.remove(&(peer.to_owned(), *identity));
    }

    fn export(&self, _key: &[u8; 32], extra: &[u8]) -> Vec<u8> {
        extra.to_vec()
    }
}

/// The allowlist of a phone with E2E on: plain text and the two E2E types.
pub fn e2e_types() -> Vec<MediaType> {
    let mut types = default_message_types();
    types.extend(
        E2E_MESSAGE_TYPES
            .iter()
            .map(|t| MediaType::parse(t).expect("the E2E types parse")),
    );
    types
}

/// A phone for `user` on `proxy`, not yet secure.
pub async fn plain_phone(
    user: &str,
    proxy: &TestProxy,
    message_types: Vec<MediaType>,
) -> (PhoneHandle, mpsc::UnboundedReceiver<PhoneEvent>) {
    let transport = UdpTransport::bind("127.0.0.1:0".parse().unwrap())
        .await
        .unwrap();
    let client = Client::new(Driver::start(transport));
    let media = PhoneMedia {
        audio_feed: AudioFeed::new(),
        audio_tap: None,
        video_feed: VideoFeed::new(),
        video_tap: None,
    };
    Phone::start(
        client,
        PhoneConfig {
            account: Account {
                outbound_proxy: None,
                user: user.into(),
                password: "secret".into(),
                domain: DOMAIN.into(),
                port: proxy.addr().port(),
                transport: Transport::Udp,
            },
            media_timeout: wisesip_core::DEFAULT_MEDIA_TIMEOUT,
            answer_timeout: wisesip_core::DEFAULT_ANSWER_TIMEOUT,
            session_expires: None,
            message_types,
        },
        media,
    )
}

/// A secure phone and what it has told so far.
pub struct Side {
    pub handle: PhoneHandle,
    pub secure: SecurePhone,
    pub events: mpsc::UnboundedReceiver<SecureEvent>,
    pub log: Vec<SecureEvent>,
}

impl Side {
    /// Start a secure phone and wait for its registration.
    pub async fn start(
        user: &str,
        proxy: &TestProxy,
        cipher: Box<dyn MessageCipher>,
        save: Box<dyn FnMut(&E2eEngine) + Send>,
    ) -> Side {
        let (handle, events) = plain_phone(user, proxy, e2e_types()).await;
        let engine = E2eEngine::new(cipher, DOMAIN);
        let Ok((secure, rx)) = SecurePhone::start(handle.clone(), events, engine, save) else {
            panic!("the phone takes E2E");
        };
        let mut side = Side {
            handle,
            secure,
            events: rx,
            log: Vec::new(),
        };
        side.until(|log| {
            log.iter()
                .any(|e| matches!(e, SecureEvent::Phone(PhoneEvent::Registered { .. })))
        })
        .await;
        side
    }

    /// Take events until `done` holds for everything seen so far.
    pub async fn until(&mut self, done: impl Fn(&[SecureEvent]) -> bool) {
        while !done(&self.log) {
            let event = tokio::time::timeout(WAIT, self.events.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out; saw {} events", self.log.len()))
                .unwrap_or_else(|| panic!("closed; saw {} events", self.log.len()));
            self.log.push(event);
        }
    }

    /// The texts received so far, in order, as (from, text).
    pub fn texts(&self) -> Vec<String> {
        self.log
            .iter()
            .filter_map(|e| match e {
                SecureEvent::E2e(E2eEvent::TextReceived { text, .. }) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// Take what has already arrived, without waiting.
    pub fn take_pending(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            self.log.push(event);
        }
    }

    /// Panics if the app was shown the engine's traffic: an E2E MESSAGE, or the outcome of a
    /// MESSAGE the engine sent (only call it where the test sends nothing else).
    pub fn assert_traffic_hidden(&self) {
        for event in &self.log {
            match event {
                SecureEvent::Phone(PhoneEvent::MessageReceived { content_type, .. })
                    if E2E_MESSAGE_TYPES
                        .iter()
                        .any(|t| content_type.starts_with(t)) =>
                {
                    panic!("an E2E MESSAGE reached the app");
                }
                SecureEvent::Phone(
                    PhoneEvent::MessageSent { .. } | PhoneEvent::MessageFailed { .. },
                ) => panic!("the outcome of an engine MESSAGE reached the app"),
                _ => {}
            }
        }
    }

    pub fn state_changes(&self) -> usize {
        self.log
            .iter()
            .filter(|e| matches!(e, SecureEvent::E2e(E2eEvent::StateChanged)))
            .count()
    }

    pub fn delivered(&self) -> usize {
        self.log
            .iter()
            .filter(|e| matches!(e, SecureEvent::E2e(E2eEvent::Delivered { .. })))
            .count()
    }

    pub fn failed(&self) -> Vec<&SecureEvent> {
        self.log
            .iter()
            .filter(|e| matches!(e, SecureEvent::E2e(E2eEvent::Failed { .. })))
            .collect()
    }
}

/// Fails unless every MESSAGE the proxy relayed is an enveloped E2E type whose inside holds none
/// of `texts`.
pub fn check_relayed(proxy: &TestProxy, texts: &[String]) -> Result<usize, String> {
    let relayed = proxy.relayed_messages();
    for (n, message) in relayed.iter().enumerate() {
        let Some(Ok((inner, data))) = envelope::unwrap(&message.body) else {
            return Err(format!(
                "message {n} ({}) is not an enveloped body",
                message.content_type
            ));
        };
        if !E2E_MESSAGE_TYPES.contains(&inner.essence().as_str()) {
            return Err(format!("message {n} is of type {}", inner.essence()));
        }
        for text in texts {
            let needle = text.as_bytes();
            if data.windows(needle.len()).any(|w| w == needle) {
                return Err(format!("message {n} carries a sent text"));
            }
        }
    }
    Ok(relayed.len())
}

pub fn error_is_invalid(e: &CommandError) -> bool {
    *e == CommandError::InvalidArgument
}

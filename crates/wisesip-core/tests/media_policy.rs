//! What becomes of a call for each media encryption setting, role and kind of far end: one test
//! for each.

mod scripted;

use scripted::*;
use std::time::Duration;
use tokio::sync::mpsc;
use wisesip_core::{CallError, CallOptions, Client, KeyExchange, MediaEncryption};
use wisesip_sip::Method;

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Offerer,
    Answerer,
}
use Role::{Answerer, Offerer};

/// How we can agree on keys: only in the description; or by DTLS as well, offering one of them.
#[derive(Clone, Copy, PartialEq)]
enum Ours {
    Sdes,
    Dtls,
    SdesFirst,
}

/// The far end: without SRTP, with SRTP when both can, or with nothing but SRTP; with keys in the
/// description or by DTLS.
#[derive(Clone, Copy, PartialEq)]
enum Peer {
    Plain,
    Willing,
    Insisting,
    DtlsWilling,
    DtlsInsisting,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    /// Plain RTP both ways.
    Plain,
    /// SRTP both ways, under the profile named.
    Encrypted(&'static str),
    Refused,
}
use Outcome::{Encrypted, Refused};

const AVP: &str = "RTP/AVP";
const SAVP: &str = "RTP/SAVP";
const DTLS: &str = "UDP/TLS/RTP/SAVP";
const THEIRS: u8 = 21;

fn audio(profile: &str, encrypted: bool) -> Vec<String> {
    let mut lines = vec![format!("m=audio PORT {profile} 0")];
    lines.extend(encrypted.then(|| crypto(THEIRS)));
    lines
}

fn dtls_audio(profile: &str, setup: &str) -> Vec<String> {
    let mut lines = vec![format!("m=audio PORT {profile} 0")];
    lines.extend(dtls_lines(setup, THEIR_PRINT));
    lines
}

/// The far end's answer to `offer`.
fn answer_of(peer: Peer, offer: &str) -> (u16, Vec<String>) {
    let (secure, keys) = (offer.contains(" RTP/SAVP "), offer.contains("a=crypto:"));
    if let Peer::DtlsWilling | Peer::DtlsInsisting = peer {
        return match (offer.contains(DTLS), offer.contains("a=fingerprint:")) {
            (true, true) => (200, dtls_audio(DTLS, "active")),
            (false, true) if peer == Peer::DtlsWilling => (200, dtls_audio(AVP, "active")),
            (false, false) if peer == Peer::DtlsWilling && !secure => (200, audio(AVP, false)),
            _ => (488, Vec::new()),
        };
    }
    if offer.contains(DTLS) {
        return (488, Vec::new());
    }
    match (peer, secure) {
        (Peer::Plain, false) => (200, audio(AVP, false)),
        (Peer::Willing, false) => (200, audio(AVP, keys)),
        (Peer::Willing | Peer::Insisting, true) => (200, audio(SAVP, true)),
        _ => (488, Vec::new()),
    }
}

/// Exchange media with a client whose RTP comes from where its first packet does, and say how it
/// was protected. Every packet must be of the same kind. `keys` are the client's and ours.
async fn media(server: &Server, keys: (u8, u8)) -> Option<Outcome> {
    let mut buf = [0u8; 2048];
    let mut kinds = Vec::new();
    for seq in 0..10 {
        let heard = async {
            loop {
                let (n, from) = server.media.recv_from(&mut buf).await.unwrap();
                // With DTLS the client's reports come here too.
                if !(192..=223).contains(&buf[1]) {
                    return (n, from);
                }
            }
        };
        let (n, from) = tokio::time::timeout(Duration::from_secs(1), heard)
            .await
            .ok()?;
        let encrypted = n == 172 + TAG && buf[172..n] == [keys.0; TAG];
        assert!(encrypted || n == 172, "{n} bytes: {:02x?}", &buf[..16]);
        kinds.push(encrypted);
        let packet = audio_packet(seq, encrypted.then_some(keys.1));
        server.media.send_to(&packet, from).await.unwrap();
    }
    assert!(kinds.iter().all(|kind| *kind == kinds[0]), "{kinds:?}");
    Some(if kinds[0] {
        Encrypted("")
    } else {
        Outcome::Plain
    })
}

/// `heard` with the profile that `description`, the client's, has.
fn with_profile(heard: Option<Outcome>, description: &str) -> Outcome {
    let profile = if description.contains(DTLS) {
        DTLS
    } else if description.contains(SAVP) {
        SAVP
    } else {
        AVP
    };
    match heard.expect("no media") {
        Encrypted(_) => Encrypted(profile),
        other => other,
    }
}

async fn cell(ours: Ours, encryption: MediaEncryption, role: Role, peer: Peer, expected: Outcome) {
    let by_dtls =
        matches!(peer, Peer::DtlsWilling | Peer::DtlsInsisting) && matches!(expected, Encrypted(_));
    // By DTLS the far end begins when we called it, and we when it called us.
    let keys = match (by_dtls, role) {
        (false, _) => (1, THEIRS),
        (true, Offerer) => (server_key(9), client_key(9)),
        (true, Answerer) => (client_key(1), server_key(1)),
    };
    let outcome = match role {
        Offerer => {
            let answer = Box::new(move |offer: &str| answer_of(peer, offer));
            let server = server_that(Some(answer), None).await;
            let client = client_of(&server, ours, encryption).await;
            let (progress, _kept) = mpsc::unbounded_channel();
            let options = CallOptions {
                duration: Duration::from_millis(600),
                ..call_options()
            };
            let call = client.call(server.account(), options, progress);
            let far = async {
                if by_dtls {
                    let to = server.answered_offer("audio").await;
                    shake_as_client(&server.media, to, 9).await;
                }
                media(&server, keys).await
            };
            let (report, heard) = tokio::join!(call, far);
            let invites = server.requests(Method::Invite);
            let last = String::from_utf8(invites.last().unwrap().body.to_vec()).unwrap();
            // Only a far end that insists gets a second offer, and only from Optional.
            let retried = encryption == MediaEncryption::Optional
                && matches!(peer, Peer::Insisting | Peer::DtlsInsisting);
            assert_eq!(invites.len(), 1 + usize::from(retried));
            match report {
                Ok(report) => {
                    assert_eq!(report.stats.received, 10, "their media was not heard");
                    with_profile(heard, &last)
                }
                Err(CallError::Rejected { status: 488, .. }) => {
                    assert_eq!(heard, None);
                    Refused
                }
                Err(e) => panic!("{e}"),
            }
        }
        Answerer => {
            let offer = match peer {
                Peer::Plain => audio(AVP, false),
                Peer::Willing => audio(AVP, true),
                Peer::Insisting => audio(SAVP, true),
                Peer::DtlsWilling => dtls_audio(AVP, "actpass"),
                Peer::DtlsInsisting => dtls_audio(DTLS, "actpass"),
            };
            let offer: Vec<&str> = offer.iter().map(String::as_str).collect();
            let server = server(None, Some(&offer)).await;
            let client = client_of(&server, ours, encryption).await;
            let (progress, _kept) = mpsc::unbounded_channel();
            let script = async {
                let response = server.final_response().await;
                let answer = String::from_utf8(response.body.to_vec()).unwrap();
                match response.status {
                    200 => {
                        if by_dtls {
                            shake_as_server(&server.media).await;
                        }
                        with_profile(media(&server, keys).await, &answer)
                    }
                    488 => {
                        assert!(!server.heard_media().await);
                        Refused
                    }
                    other => panic!("{other}"),
                }
            };
            listen_with(&server, client, progress, script).await
        }
    };
    assert_eq!(outcome, expected);
}

async fn client_of(server: &Server, ours: Ours, encryption: MediaEncryption) -> Client {
    match ours {
        Ours::Sdes => server.client_with(encryption).await.0,
        Ours::Dtls => server.dtls_client(encryption, KeyExchange::Dtls).await.0,
        Ours::SdesFirst => server.dtls_client(encryption, KeyExchange::Sdes).await.0,
    }
}

macro_rules! cells {
    ($ours:ident; $($name:ident: $setting:ident, $role:ident, $peer:ident => $expected:expr;)*) => {$(
        #[tokio::test]
        async fn $name() {
            cell(Ours::$ours, MediaEncryption::$setting, $role, Peer::$peer, $expected).await;
        }
    )*};
}

cells! {
    Sdes;
    policy_off_offerer_plain: Off, Offerer, Plain => Outcome::Plain;
    policy_off_offerer_willing: Off, Offerer, Willing => Outcome::Plain;
    policy_off_offerer_insisting: Off, Offerer, Insisting => Refused;
    policy_off_answerer_plain: Off, Answerer, Plain => Outcome::Plain;
    policy_off_answerer_willing: Off, Answerer, Willing => Outcome::Plain;
    policy_off_answerer_insisting: Off, Answerer, Insisting => Refused;
    policy_optional_offerer_plain: Optional, Offerer, Plain => Outcome::Plain;
    policy_optional_offerer_willing: Optional, Offerer, Willing => Encrypted(AVP);
    policy_optional_offerer_insisting: Optional, Offerer, Insisting => Encrypted(SAVP);
    policy_optional_answerer_plain: Optional, Answerer, Plain => Outcome::Plain;
    policy_optional_answerer_willing: Optional, Answerer, Willing => Encrypted(AVP);
    policy_optional_answerer_insisting: Optional, Answerer, Insisting => Encrypted(SAVP);
    policy_required_offerer_plain: Required, Offerer, Plain => Refused;
    policy_required_offerer_willing: Required, Offerer, Willing => Encrypted(SAVP);
    policy_required_offerer_insisting: Required, Offerer, Insisting => Encrypted(SAVP);
    policy_required_answerer_plain: Required, Answerer, Plain => Refused;
    policy_required_answerer_willing: Required, Answerer, Willing => Encrypted(AVP);
    policy_required_answerer_insisting: Required, Answerer, Insisting => Encrypted(SAVP);
}

cells! {
    Dtls;
    policy_dtls_off_offerer_willing: Off, Offerer, DtlsWilling => Outcome::Plain;
    policy_dtls_off_offerer_insisting: Off, Offerer, DtlsInsisting => Refused;
    policy_dtls_off_answerer_willing: Off, Answerer, DtlsWilling => Outcome::Plain;
    policy_dtls_off_answerer_insisting: Off, Answerer, DtlsInsisting => Refused;
    policy_dtls_optional_offerer_willing: Optional, Offerer, DtlsWilling => Encrypted(AVP);
    policy_dtls_optional_offerer_insisting: Optional, Offerer, DtlsInsisting => Encrypted(DTLS);
    policy_dtls_optional_answerer_willing: Optional, Answerer, DtlsWilling => Encrypted(AVP);
    policy_dtls_optional_answerer_insisting: Optional, Answerer, DtlsInsisting => Encrypted(DTLS);
    policy_dtls_required_offerer_willing: Required, Offerer, DtlsWilling => Encrypted(DTLS);
    policy_dtls_required_offerer_insisting: Required, Offerer, DtlsInsisting => Encrypted(DTLS);
    policy_dtls_required_answerer_willing: Required, Answerer, DtlsWilling => Encrypted(AVP);
    policy_dtls_required_answerer_insisting: Required, Answerer, DtlsInsisting => Encrypted(DTLS);
    // Far ends without DTLS, which we offer.
    policy_dtls_optional_offerer_without: Optional, Offerer, Plain => Outcome::Plain;
    policy_dtls_optional_offerer_sdes_willing: Optional, Offerer, Willing => Outcome::Plain;
    policy_dtls_optional_offerer_sdes_insisting: Optional, Offerer, Insisting => Refused;
    policy_dtls_required_offerer_without: Required, Offerer, Plain => Refused;
    policy_dtls_required_offerer_sdes_willing: Required, Offerer, Willing => Refused;
    policy_dtls_required_offerer_sdes_insisting: Required, Offerer, Insisting => Refused;
    policy_dtls_required_answerer_plain: Required, Answerer, Plain => Refused;
    policy_dtls_optional_answerer_plain: Optional, Answerer, Plain => Outcome::Plain;
    // Keys in the description are taken from a caller all the same.
    policy_dtls_optional_answerer_sdes_willing: Optional, Answerer, Willing => Encrypted(AVP);
    policy_dtls_optional_answerer_sdes_insisting: Optional, Answerer, Insisting => Encrypted(SAVP);
    policy_dtls_required_answerer_sdes_willing: Required, Answerer, Willing => Encrypted(AVP);
    policy_dtls_required_answerer_sdes_insisting: Required, Answerer, Insisting => Encrypted(SAVP);
}

cells! {
    SdesFirst;
    policy_sdes_first_optional_answerer_willing: Optional, Answerer, DtlsWilling => Encrypted(AVP);
    policy_sdes_first_optional_answerer_insisting: Optional, Answerer, DtlsInsisting => Encrypted(DTLS);
    policy_sdes_first_required_answerer_willing: Required, Answerer, DtlsWilling => Encrypted(AVP);
    policy_sdes_first_required_answerer_insisting: Required, Answerer, DtlsInsisting => Encrypted(DTLS);
}

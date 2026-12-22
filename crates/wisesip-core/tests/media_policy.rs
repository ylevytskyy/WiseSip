//! What becomes of a call for each media encryption setting, role and kind of far end: one test
//! for each. DTLS far ends come with DTLS.

mod scripted;

use scripted::*;
use std::time::Duration;
use tokio::sync::mpsc;
use wisesip_core::{CallError, CallOptions, MediaEncryption};
use wisesip_sip::Method;

#[derive(Clone, Copy, PartialEq)]
enum Role {
    Offerer,
    Answerer,
}
use Role::{Answerer, Offerer};

/// The far end: without SRTP, with SRTP when both can, or with nothing but SRTP.
#[derive(Clone, Copy)]
enum Peer {
    Plain,
    Willing,
    Insisting,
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
const THEIRS: u8 = 21;

fn audio(profile: &str, encrypted: bool) -> Vec<String> {
    let mut lines = vec![format!("m=audio PORT {profile} 0")];
    lines.extend(encrypted.then(|| crypto(THEIRS)));
    lines
}

/// The far end's answer to `offer`.
fn answer_of(peer: Peer, offer: &str) -> (u16, Vec<String>) {
    let (secure, keys) = (offer.contains(SAVP), offer.contains("a=crypto:"));
    match (peer, secure) {
        (Peer::Plain, false) => (200, audio(AVP, false)),
        (Peer::Willing, false) => (200, audio(AVP, keys)),
        (Peer::Willing | Peer::Insisting, true) => (200, audio(SAVP, true)),
        (Peer::Plain, true) | (Peer::Insisting, false) => (488, Vec::new()),
    }
}

/// Exchange media with a client whose RTP comes from where its first packet does, and say how it
/// was protected. Every packet must be of the same kind.
async fn media(server: &Server) -> Option<Outcome> {
    let mut buf = [0u8; 2048];
    let mut kinds = Vec::new();
    for seq in 0..10 {
        let heard = server.media.recv_from(&mut buf);
        let (n, from) = tokio::time::timeout(Duration::from_secs(1), heard)
            .await
            .ok()?
            .ok()?;
        let encrypted = n == 172 + TAG && buf[172..n] == [1; TAG];
        assert!(encrypted || n == 172, "{n} bytes");
        kinds.push(encrypted);
        let packet = audio_packet(seq, encrypted.then_some(THEIRS));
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
    let profile = if description.contains(SAVP) {
        SAVP
    } else {
        AVP
    };
    match heard.expect("no media") {
        Encrypted(_) => Encrypted(profile),
        other => other,
    }
}

async fn cell(encryption: MediaEncryption, role: Role, peer: Peer, expected: Outcome) {
    let outcome = match role {
        Offerer => {
            let answer = Box::new(move |offer: &str| answer_of(peer, offer));
            let server = server_that(Some(answer), None).await;
            let (client, _) = server.client_with(encryption).await;
            let (progress, _kept) = mpsc::unbounded_channel();
            let options = CallOptions {
                duration: Duration::from_millis(600),
                ..call_options()
            };
            let call = client.call(server.account(), options, progress);
            let (report, heard) = tokio::join!(call, media(&server));
            let invites = server.requests(Method::Invite);
            let last = String::from_utf8(invites.last().unwrap().body.to_vec()).unwrap();
            // Only a far end that insists gets a second offer, and only from Optional.
            let retried =
                encryption == MediaEncryption::Optional && matches!(peer, Peer::Insisting);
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
            };
            let offer: Vec<&str> = offer.iter().map(String::as_str).collect();
            let server = server(None, Some(&offer)).await;
            let (client, _) = server.client_with(encryption).await;
            let (progress, _kept) = mpsc::unbounded_channel();
            let script = async {
                let response = server.final_response().await;
                let answer = String::from_utf8(response.body.to_vec()).unwrap();
                match response.status {
                    200 => with_profile(media(&server).await, &answer),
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

macro_rules! cells {
    ($($name:ident: $setting:ident, $role:ident, $peer:ident => $expected:expr;)*) => {$(
        #[tokio::test]
        async fn $name() {
            cell(MediaEncryption::$setting, $role, Peer::$peer, $expected).await;
        }
    )*};
}

cells! {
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

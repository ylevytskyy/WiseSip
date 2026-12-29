//! The media encryption settings of `WsPhoneConfig`, through the C functions only. What a phone
//! was told to do is seen in the offer it sends to a TLS registrar.

mod common;

#[cfg(feature = "tls")]
use common::registrar::Registrar;
use common::*;
use std::{
    ffi::{CString, c_void},
    mem::offset_of,
    ptr,
    sync::Arc,
};
use wisesip::types::*;
use wisesip::*;

const OFF: i32 = WS_MEDIA_ENCRYPTION_OFF;
const OPTIONAL: i32 = WS_MEDIA_ENCRYPTION_OPTIONAL;
const REQUIRED: i32 = WS_MEDIA_ENCRYPTION_REQUIRED;
const SDES: i32 = WS_KEY_EXCHANGE_SDES;
const DTLS: i32 = WS_KEY_EXCHANGE_DTLS;

/// Start a phone with a struct of `struct_size` bytes: the status, and the phone when there is one.
fn start(
    transport: i32,
    port: u16,
    ca_file: &str,
    (media_encryption, key_exchange): (i32, i32),
    struct_size: usize,
) -> (WsStatus, Option<Side>) {
    let ca_file = CString::new(ca_file).unwrap();
    let config = WsPhoneConfig {
        struct_size: struct_size as u32,
        transport,
        user: c"1001".as_ptr(),
        password: c"secret".as_ptr(),
        domain: c"127.0.0.1".as_ptr(),
        port,
        reserved: 0,
        playback_rate: 0,
        outbound_proxy: ptr::null(),
        ca_file: ca_file.as_ptr(),
        bridge: ptr::null_mut(),
        tone_hz: 0,
        message_types: ptr::null(),
        e2e_key: ptr::null(),
        e2e_state: ptr::null(),
        e2e_state_len: 0,
        media_encryption,
        key_exchange,
        ice: 0,
        ice_reserved: 0,
        ice_servers: ptr::null(),
        ice_server_count: 0,
        network_changes: 0,
        network_reserved: 0,
    };
    let seen: Arc<Seen> = Arc::default();
    let callbacks = WsCallbacks {
        struct_size: size_of::<WsCallbacks>() as u32,
        reserved: 0,
        context: Arc::as_ptr(&seen) as *mut c_void,
        on_event: Some(on_event),
        on_audio: None,
        on_video: None,
    };
    let mut phone: *mut WsPhone = ptr::null_mut();
    let status = unsafe { ws_phone_start(&config, &callbacks, &mut phone) };
    let side = (!phone.is_null()).then_some(Side { phone, seen });
    (status, side)
}

const WHOLE: usize = size_of::<WsPhoneConfig>();

/// The reason of the failed registration of a phone over `transport`, which has stopped then.
fn failure(transport: i32, port: u16, settings: (i32, i32)) -> String {
    let (status, side) = start(transport, port, "", settings, WHOLE);
    assert_eq!(status, WS_OK);
    let side = side.unwrap();
    side.wait_stopped();
    let failed: Vec<_> = side
        .log()
        .into_iter()
        .filter(|e| e.kind == WS_EVENT_REGISTRATION && e.registration.state == WS_REG_FAILED)
        .map(|e| e.registration.reason)
        .collect();
    assert_eq!(failed.len(), 1, "{failed:?}");
    failed.into_iter().next().unwrap()
}

/// The offer of a call dialled over TLS by a phone with `settings`.
#[cfg(feature = "tls")]
fn offer(settings: (i32, i32), struct_size: usize) -> String {
    let registrar = Registrar::start("offer");
    let (status, side) = start(
        WS_TRANSPORT_TLS,
        registrar.port,
        &registrar.ca_file(),
        settings,
        struct_size,
    );
    assert_eq!(status, WS_OK);
    let side = side.unwrap();
    side.wait_registered();
    assert_eq!(side.dial("1002", true).0, WS_OK);
    registrar.first_offer()
}

/// What an offer says of each of its media lines: the profile, and whether it has SDES keys and
/// a DTLS fingerprint.
#[cfg(feature = "tls")]
fn lines(offer: &str) -> Vec<(String, bool, bool)> {
    offer
        .split("\r\nm=")
        .skip(1)
        .map(|media| {
            (
                media.split(' ').nth(2).unwrap().to_string(),
                media.contains("\r\na=crypto:"),
                media.contains("\r\na=fingerprint:sha-256 "),
            )
        })
        .collect()
}

#[cfg(feature = "tls")]
fn audio_and_video(profile: &str, sdes: bool, dtls: bool) -> Vec<(String, bool, bool)> {
    vec![(profile.to_string(), sdes, dtls); 2]
}

#[cfg(feature = "tls")]
#[test]
fn a_phone_without_encryption_offers_plain_media_whatever_its_key_exchange_is() {
    for key_exchange in [SDES, DTLS] {
        assert_eq!(
            lines(&offer((OFF, key_exchange), WHOLE)),
            audio_and_video("RTP/AVP", false, false)
        );
    }
}

#[cfg(all(feature = "tls", feature = "srtp"))]
#[test]
fn an_encrypted_phone_with_sdes_offers_a_key_for_each_stream() {
    assert_eq!(
        lines(&offer((REQUIRED, SDES), WHOLE)),
        audio_and_video("RTP/SAVP", true, false)
    );
    assert_eq!(
        lines(&offer((OPTIONAL, SDES), WHOLE)),
        audio_and_video("RTP/AVP", true, false)
    );
}

#[cfg(all(feature = "tls", feature = "dtls"))]
#[test]
fn an_encrypted_phone_with_dtls_offers_a_fingerprint_for_each_stream() {
    assert_eq!(
        lines(&offer((REQUIRED, DTLS), WHOLE)),
        audio_and_video("UDP/TLS/RTP/SAVP", false, true)
    );
    assert_eq!(
        lines(&offer((OPTIONAL, DTLS), WHOLE)),
        audio_and_video("RTP/AVP", false, true)
    );
}

/// What a phone with `settings` answers a call with one audio line of `profile` and `lines`.
#[cfg(all(feature = "tls", feature = "srtp"))]
fn answer(settings: (i32, i32), profile: &str, lines: &str) -> (u16, String) {
    let registrar = Registrar::start("answer");
    registrar.will_call(&format!(
        "v=0\r\no=- 1 1 IN IP4 127.0.0.1\r\ns=-\r\nc=IN IP4 127.0.0.1\r\nt=0 0\r\n\
         m=audio 40000 {profile} 0\r\na=rtpmap:0 PCMU/8000\r\n{lines}"
    ));
    let (status, side) = start(
        WS_TRANSPORT_TLS,
        registrar.port,
        &registrar.ca_file(),
        settings,
        WHOLE,
    );
    assert_eq!(status, WS_OK);
    let side = side.unwrap();
    side.wait_registered();
    // A refused call is never told of; a good one waits to be answered.
    let deadline = std::time::Instant::now() + WAIT;
    let mut answered = false;
    loop {
        if let Some(answer) = registrar.answer() {
            return answer;
        }
        if let Some(call) = side.call_events().first().and_then(|e| e.call.clone())
            && !answered
        {
            let status = unsafe { ws_call_answer(side.phone, call.id, false) };
            assert_eq!(status, WS_OK);
            answered = true;
        }
        assert!(std::time::Instant::now() < deadline, "no final response");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(all(feature = "tls", feature = "srtp"))]
const SDES_KEY: &str =
    "a=crypto:1 AES_CM_128_HMAC_SHA1_80 inline:WVNfX19zZW1jdGwgKCkgewkyMjA7fQp9CnVubGVz\r\n";

#[cfg(all(feature = "tls", feature = "srtp"))]
#[test]
fn an_offer_with_sdes_keys_is_answered_with_a_key_whatever_our_own_offers_have() {
    let exchanges: &[i32] = if cfg!(feature = "dtls") {
        &[SDES, DTLS]
    } else {
        &[SDES]
    };
    for &key_exchange in exchanges {
        for encryption in [OPTIONAL, REQUIRED] {
            let (status, sdp) = answer((encryption, key_exchange), "RTP/SAVP", SDES_KEY);
            assert_eq!(status, 200, "{encryption} {key_exchange}");
            assert_eq!(lines(&sdp), [("RTP/SAVP".to_string(), true, false)]);
        }
    }
}

#[cfg(all(feature = "tls", feature = "dtls"))]
#[test]
fn an_offer_with_a_dtls_fingerprint_is_answered_with_one_whatever_our_own_offers_have() {
    let fingerprint = ["AB"; 32].join(":");
    let dtls = format!("a=fingerprint:sha-256 {fingerprint}\r\na=setup:actpass\r\na=rtcp-mux\r\n");
    for key_exchange in [SDES, DTLS] {
        for encryption in [OPTIONAL, REQUIRED] {
            let (status, sdp) = answer((encryption, key_exchange), "UDP/TLS/RTP/SAVP", &dtls);
            assert_eq!(status, 200, "{encryption} {key_exchange}");
            assert_eq!(lines(&sdp), [("UDP/TLS/RTP/SAVP".to_string(), false, true)]);
        }
    }
}

#[cfg(all(feature = "tls", feature = "srtp"))]
#[test]
fn a_plain_call_is_refused_only_by_a_phone_that_requires_encryption() {
    assert_eq!(answer((REQUIRED, SDES), "RTP/AVP", "").0, 488);
    let (status, sdp) = answer((OPTIONAL, SDES), "RTP/AVP", "");
    assert_eq!(status, 200);
    assert_eq!(lines(&sdp), [("RTP/AVP".to_string(), false, false)]);
    // And a call with encrypted media only, by one that has none.
    assert_eq!(answer((OFF, SDES), "RTP/SAVP", SDES_KEY).0, 488);
}

#[test]
fn a_struct_that_ends_before_the_encryption_is_off_whatever_lies_behind_it() {
    // Were it read, the phone would be refused: this is not TLS.
    let registrar = TcpRegistrar::start("127.0.0.1:0").unwrap();
    let old = offset_of!(WsPhoneConfig, media_encryption);
    let settings = (REQUIRED, DTLS);
    let (status, side) = start(WS_TRANSPORT_TCP, registrar.addr.port(), "", settings, old);
    assert_eq!(status, WS_OK);
    side.unwrap().wait_registered();
    // A value that no library knows is not looked at either.
    let (status, side) = start(WS_TRANSPORT_UDP, 9, "", (-1, -1), old);
    assert_eq!((status, side.is_some()), (WS_OK, true));
}

#[cfg(all(feature = "tls", feature = "srtp"))]
#[test]
fn a_struct_that_ends_before_the_key_exchange_is_sdes_whatever_lies_behind_it() {
    let short = offset_of!(WsPhoneConfig, key_exchange);
    assert_eq!(
        lines(&offer((REQUIRED, DTLS), short)),
        audio_and_video("RTP/SAVP", true, false)
    );
}

#[test]
fn an_unknown_value_is_unsupported() {
    for settings in [(3, SDES), (-1, SDES), (OFF, 2), (REQUIRED, 2), (OFF, -1)] {
        let (status, side) = start(WS_TRANSPORT_UDP, 9, "", settings, WHOLE);
        assert_eq!(status, WS_ERR_UNSUPPORTED, "{settings:?}");
        assert!(side.is_none());
    }
}

#[cfg(feature = "srtp")]
#[test]
fn encryption_without_tls_fails_the_registration_before_anything_is_sent() {
    // Were it to connect, the TCP connection would be there to accept.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    for settings in [
        (OPTIONAL, SDES),
        (REQUIRED, SDES),
        (OPTIONAL, DTLS),
        (REQUIRED, DTLS),
    ] {
        for transport in [WS_TRANSPORT_UDP, WS_TRANSPORT_TCP] {
            assert_eq!(
                failure(transport, port, settings),
                "media encryption needs SIP over TLS",
                "{settings:?}"
            );
        }
    }
    listener.set_nonblocking(true).unwrap();
    let accepted = listener.accept().map(drop).map_err(|e| e.kind());
    assert_eq!(accepted, Err(std::io::ErrorKind::WouldBlock));
}

#[cfg(all(feature = "srtp", not(feature = "dtls")))]
#[test]
fn a_build_without_dtls_fails_the_registration_of_a_dtls_phone_with_the_reason() {
    for encryption in [OPTIONAL, REQUIRED] {
        assert_eq!(
            failure(WS_TRANSPORT_TLS, 9, (encryption, DTLS)),
            "no DTLS provider for DTLS-SRTP"
        );
    }
}

#[cfg(not(feature = "srtp"))]
#[test]
fn a_build_without_srtp_fails_the_registration_of_an_encrypted_phone_with_the_reason() {
    for settings in [
        (OPTIONAL, SDES),
        (REQUIRED, SDES),
        (OPTIONAL, DTLS),
        (REQUIRED, DTLS),
    ] {
        assert_eq!(
            failure(WS_TRANSPORT_TLS, 9, settings),
            "no SRTP provider in this build",
            "{settings:?}"
        );
    }
}

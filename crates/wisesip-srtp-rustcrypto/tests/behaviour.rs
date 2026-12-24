//! Refusal and state rules of RFC 3711: tamper (§3.3, §3.4), replay and too old (§3.3.2), ROC
//! wrap (§3.3.1), the SRTCP E-bit and index (§3.4), for both suites.

use wisesip_core::{SrtpError, SrtpKeys, SrtpProvider, SrtpSession, SrtpSuite};
use wisesip_srtp_rustcrypto::RustCryptoSrtp;

const SUITES: [SrtpSuite; 2] = [
    SrtpSuite::AesCm128HmacSha1_80,
    SrtpSuite::AesCm128HmacSha1_32,
];
const SSRC: u32 = 0x1122_3344;

fn keys(suite: SrtpSuite) -> SrtpKeys {
    SrtpKeys {
        suite,
        master_key: [0x5a; 16],
        master_salt: [0xa5; 14],
    }
}

fn pair(suite: SrtpSuite) -> (Box<dyn SrtpSession>, Box<dyn SrtpSession>) {
    (
        RustCryptoSrtp.session(&keys(suite)),
        RustCryptoSrtp.session(&keys(suite)),
    )
}

fn rtp(seq: u16) -> Vec<u8> {
    let mut p = vec![0x80, 0x00];
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&[0, 0, 0, 0]);
    p.extend_from_slice(&SSRC.to_be_bytes());
    p.extend_from_slice(&[seq as u8; 20]);
    p
}

fn rtcp() -> Vec<u8> {
    let mut p = vec![0x81, 0xc8, 0x00, 0x06];
    p.extend_from_slice(&SSRC.to_be_bytes());
    p.extend_from_slice(&[0x42; 20]);
    p
}

fn protected_rtp(tx: &mut Box<dyn SrtpSession>, seq: u16) -> Vec<u8> {
    let mut p = rtp(seq);
    tx.protect_rtp(&mut p).unwrap();
    p
}

fn protected_rtcp(tx: &mut Box<dyn SrtpSession>) -> Vec<u8> {
    let mut p = rtcp();
    tx.protect_rtcp(&mut p).unwrap();
    p
}

#[test]
fn tag_lengths_are_10_or_4_on_rtp_and_10_on_rtcp() {
    for (suite, rtp_tag) in [(SUITES[0], 10), (SUITES[1], 4)] {
        let (mut tx, _) = pair(suite);
        assert_eq!(
            protected_rtp(&mut tx, 1).len(),
            rtp(1).len() + rtp_tag,
            "{suite:?}"
        );
        assert_eq!(
            protected_rtcp(&mut tx).len(),
            rtcp().len() + 4 + 10,
            "{suite:?}"
        );
    }
}

#[test]
fn tamper_rejected_rtp() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        let good = protected_rtp(&mut tx, 7);
        for at in [good.len() - 1, 14, 2] {
            let mut bad = good.clone();
            bad[at] ^= 0x01;
            assert_eq!(
                rx.unprotect_rtp(&mut bad),
                Err(SrtpError::AuthFailed),
                "{suite:?} byte {at}"
            );
        }
        let mut ok = good.clone();
        rx.unprotect_rtp(&mut ok).unwrap();
        assert_eq!(
            ok,
            rtp(7),
            "{suite:?}: a refused forgery leaves the state unchanged"
        );
    }
}

#[test]
fn tamper_rejected_rtcp() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        let good = protected_rtcp(&mut tx);
        let trailer = good.len() - 10 - 4;
        for at in [good.len() - 1, 9, trailer + 3] {
            let mut bad = good.clone();
            bad[at] ^= 0x01;
            assert_eq!(
                rx.unprotect_rtcp(&mut bad),
                Err(SrtpError::AuthFailed),
                "{suite:?} byte {at}"
            );
        }
        let mut ok = good.clone();
        rx.unprotect_rtcp(&mut ok).unwrap();
        assert_eq!(ok, rtcp(), "{suite:?}");
    }
}

#[test]
fn replay_rejected() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        let p = protected_rtp(&mut tx, 100);
        rx.unprotect_rtp(&mut p.clone()).unwrap();
        assert_eq!(
            rx.unprotect_rtp(&mut p.clone()),
            Err(SrtpError::Replayed),
            "{suite:?} RTP"
        );

        let c = protected_rtcp(&mut tx);
        rx.unprotect_rtcp(&mut c.clone()).unwrap();
        assert_eq!(
            rx.unprotect_rtcp(&mut c.clone()),
            Err(SrtpError::Replayed),
            "{suite:?} RTCP"
        );
    }
}

#[test]
fn too_old_rejected() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        let sent: Vec<Vec<u8>> = (1000..1100).map(|s| protected_rtp(&mut tx, s)).collect();
        rx.unprotect_rtp(&mut sent[99].clone()).unwrap(); // index 1099
        // 1099 - 1035 = 64: just behind the 64-packet window.
        assert_eq!(
            rx.unprotect_rtp(&mut sent[35].clone()),
            Err(SrtpError::TooOld),
            "{suite:?}"
        );
        // 1099 - 1036 = 63: the oldest index inside it, never seen, so accepted.
        let mut late = sent[36].clone();
        rx.unprotect_rtp(&mut late).unwrap();
        assert_eq!(late, rtp(1036), "{suite:?}");

        let rtcp_sent: Vec<Vec<u8>> = (0..100).map(|_| protected_rtcp(&mut tx)).collect();
        rx.unprotect_rtcp(&mut rtcp_sent[99].clone()).unwrap();
        assert_eq!(
            rx.unprotect_rtcp(&mut rtcp_sent[35].clone()),
            Err(SrtpError::TooOld),
            "{suite:?}"
        );
        rx.unprotect_rtcp(&mut rtcp_sent[36].clone()).unwrap();
    }
}

#[test]
fn roc_wraps_at_seq_65535() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        for seq in [65534, 65535, 0, 1] {
            let mut p = protected_rtp(&mut tx, seq);
            rx.unprotect_rtp(&mut p).unwrap();
            assert_eq!(p, rtp(seq), "{suite:?} seq {seq}");
        }
        // After the wrap, seq 0 is index 65536 (ROC 1): it is not the packet a fresh sender
        // makes for seq 0 (ROC 0), and a fresh receiver (ROC 0) refuses it.
        let (mut tx, _) = pair(suite);
        protected_rtp(&mut tx, 65535);
        let wrapped = protected_rtp(&mut tx, 0);
        let (mut fresh, mut fresh_rx) = pair(suite);
        assert_ne!(wrapped, protected_rtp(&mut fresh, 0), "{suite:?}");
        assert_eq!(
            fresh_rx.unprotect_rtp(&mut wrapped.clone()),
            Err(SrtpError::AuthFailed)
        );
    }
}

#[test]
fn srtcp_round_trip_and_e_bit() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        for expected_index in [0u32, 1, 2] {
            let mut p = protected_rtcp(&mut tx);
            let trailer_at = p.len() - 10 - 4;
            let trailer = u32::from_be_bytes(p[trailer_at..trailer_at + 4].try_into().unwrap());
            assert_eq!(
                trailer,
                0x8000_0000 | expected_index,
                "{suite:?}: E set, index counts from 0"
            );
            assert_ne!(&p[8..trailer_at], &rtcp()[8..], "{suite:?}: body encrypted");

            let mut cleared = p.clone();
            cleared[trailer_at] &= 0x7f;
            assert_eq!(
                rx.unprotect_rtcp(&mut cleared),
                Err(SrtpError::AuthFailed),
                "{suite:?}"
            );

            rx.unprotect_rtcp(&mut p).unwrap();
            assert_eq!(p, rtcp(), "{suite:?}");
        }
    }
}

#[test]
fn malformed_rejected() {
    let (mut tx, mut rx) = pair(SUITES[0]);
    assert_eq!(
        tx.protect_rtp(&mut vec![0x80; 11]),
        Err(SrtpError::Malformed)
    );
    assert_eq!(
        tx.protect_rtp(&mut vec![0x00; 20]),
        Err(SrtpError::Malformed),
        "version 0"
    );
    // CSRC count 15 needs 72 header bytes.
    assert_eq!(
        tx.protect_rtp(&mut vec![0x8f; 40]),
        Err(SrtpError::Malformed)
    );
    assert_eq!(
        rx.unprotect_rtp(&mut vec![0x80; 21]),
        Err(SrtpError::Malformed)
    );
    assert_eq!(
        tx.protect_rtcp(&mut vec![0x81; 7]),
        Err(SrtpError::Malformed)
    );
    assert_eq!(
        rx.unprotect_rtcp(&mut vec![0x81; 21]),
        Err(SrtpError::Malformed)
    );
}

/// Two packets under one index would share keystream (a two-time pad, RFC 3711 §9.1).
#[test]
fn protect_refuses_an_index_already_sent() {
    for suite in SUITES {
        let (mut tx, _) = pair(suite);
        protected_rtp(&mut tx, 500);
        protected_rtp(&mut tx, 501);
        for seq in [501, 500] {
            let mut p = rtp(seq);
            assert_eq!(
                tx.protect_rtp(&mut p),
                Err(SrtpError::IndexReused),
                "{suite:?} seq {seq}"
            );
            assert_eq!(p, rtp(seq), "{suite:?}: a refused packet is left as it was");
        }
        protected_rtp(&mut tx, 502);
    }
}

/// A packet from before the wrap arriving after it: with s_l = 0 (ROC 1), seq 65534 is
/// estimated with ROC - 1 (RFC 3711 §3.3.1, Appendix A).
#[test]
fn a_late_packet_from_before_the_wrap_is_accepted() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        let sent: Vec<Vec<u8>> = [65534, 65535, 0]
            .into_iter()
            .map(|s| protected_rtp(&mut tx, s))
            .collect();
        for (i, seq) in [(1, 65535), (2, 0), (0, 65534)] {
            let mut p = sent[i].clone();
            rx.unprotect_rtp(&mut p).unwrap();
            assert_eq!(p, rtp(seq), "{suite:?} seq {seq}");
        }
    }
}

fn other_keys(suite: SrtpSuite) -> SrtpKeys {
    SrtpKeys {
        master_key: [0x3c; 16],
        ..keys(suite)
    }
}

/// A sender and a receiver whose packet numbers have wrapped once: the rollover counter is 1.
fn wrapped(suite: SrtpSuite) -> (Box<dyn SrtpSession>, Box<dyn SrtpSession>) {
    let (mut tx, mut rx) = pair(suite);
    for seq in [65534, 65535, 0, 1] {
        rx.unprotect_rtp(&mut protected_rtp(&mut tx, seq)).unwrap();
        rx.unprotect_rtcp(&mut protected_rtcp(&mut tx)).unwrap();
    }
    (tx, rx)
}

/// RFC 3711 §3.3.1 and §3.4: neither counter begins again with other keys.
#[test]
fn a_change_of_keys_keeps_the_counters() {
    for suite in SUITES {
        let (tx, rx) = wrapped(suite);
        let keys = other_keys(suite);
        let (mut tx, mut rx) = (tx.rekeyed(&keys), rx.rekeyed(&keys));
        let packet = protected_rtp(&mut tx, 2);
        // A receiver whose counter is 0 cannot read it: the sender's is not.
        let mut fresh = RustCryptoSrtp.session(&keys);
        assert_eq!(
            fresh.unprotect_rtp(&mut packet.clone()),
            Err(SrtpError::AuthFailed)
        );
        let mut opened = packet.clone();
        rx.unprotect_rtp(&mut opened).unwrap();
        assert_eq!(opened, rtp(2));
        assert_eq!(
            rx.unprotect_rtp(&mut packet.clone()),
            Err(SrtpError::Replayed)
        );
        // Four reports went out before.
        let report = protected_rtcp(&mut tx);
        let trailer = &report[rtcp().len()..rtcp().len() + 4];
        assert_eq!(trailer, 0x8000_0004u32.to_be_bytes());
        rx.unprotect_rtcp(&mut report.clone()).unwrap();
        // Twice before a packet is no different.
        let (mut tx, mut rx) = (
            tx.rekeyed(&self::keys(suite)).rekeyed(&keys),
            rx.rekeyed(&self::keys(suite)).rekeyed(&keys),
        );
        rx.unprotect_rtp(&mut protected_rtp(&mut tx, 3)).unwrap();
    }
}

/// A sender that begins its rollover counter again is heard too, and then held to it.
#[test]
fn a_sender_that_resets_its_rollover_counter_with_new_keys_is_heard() {
    for suite in SUITES {
        let keys = other_keys(suite);
        let mut rx = wrapped(suite).1.rekeyed(&keys);
        let mut tx = RustCryptoSrtp.session(&keys);
        for seq in [2, 3] {
            let mut packet = protected_rtp(&mut tx, seq);
            rx.unprotect_rtp(&mut packet).unwrap();
            assert_eq!(packet, rtp(seq));
        }
        let mut went_on = wrapped(suite).0.rekeyed(&keys);
        assert_eq!(
            rx.unprotect_rtp(&mut protected_rtp(&mut went_on, 4)),
            Err(SrtpError::AuthFailed)
        );
    }
}

/// The old key says nothing about the packets of the new one.
#[test]
fn a_packet_under_the_old_keys_is_refused_by_the_session_that_follows() {
    for suite in SUITES {
        let (mut tx, rx) = wrapped(suite);
        let mut rx = rx.rekeyed(&other_keys(suite));
        let old = protected_rtp(&mut tx, 2);
        let mut packet = old.clone();
        assert_eq!(rx.unprotect_rtp(&mut packet), Err(SrtpError::AuthFailed));
        assert_eq!(packet, old);
    }
}

/// The packet numbers wrap as the keys change, and again between two changes.
#[test]
fn the_rollover_counter_is_right_across_a_wrap_at_or_between_changes_of_keys() {
    for suite in SUITES {
        let (mut tx, mut rx) = pair(suite);
        for seq in [65534, 65535] {
            rx.unprotect_rtp(&mut protected_rtp(&mut tx, seq)).unwrap();
        }
        // The first packet under the new keys is the first after the wrap.
        let keys = other_keys(suite);
        let (mut tx, mut rx) = (tx.rekeyed(&keys), rx.rekeyed(&keys));
        for seq in [0, 30000, 60000, 65535, 0, 1] {
            let mut packet = protected_rtp(&mut tx, seq);
            rx.unprotect_rtp(&mut packet).unwrap();
            assert_eq!(packet, rtp(seq));
        }
        let keys = self::keys(suite);
        let (mut tx, mut rx) = (tx.rekeyed(&keys), rx.rekeyed(&keys));
        let mut packet = protected_rtp(&mut tx, 2);
        rx.unprotect_rtp(&mut packet).unwrap();
        assert_eq!(packet, rtp(2));
    }
}

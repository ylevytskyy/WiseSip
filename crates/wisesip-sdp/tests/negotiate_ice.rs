//! ICE in the offer and the answer (RFC 8839).

use wisesip_sdp::*;

const PASSWORD: &str = "asd88fgpdd777uzjYhagZg";

fn ice(ip: &str, port: u16) -> IceDescription {
    let candidate = |component: u8| IceCandidate {
        foundation: "1".into(),
        component,
        priority: 2_130_706_432 - u32::from(component),
        address: format!("{ip}:{}", port + u16::from(component) - 1)
            .parse()
            .unwrap(),
        kind: IceKind::Host,
        related: None,
    };
    IceDescription {
        ufrag: "8hhY".into(),
        password: PASSWORD.into(),
        candidates: vec![candidate(1), candidate(2)],
        lite: false,
    }
}

fn local(ip: &str, port: u16) -> LocalAudio {
    LocalAudio {
        address: ip.parse().unwrap(),
        port,
        session_id: 7,
        formats: vec![AudioFormat::Pcmu],
        crypto: None,
        ice: Some(ice(ip, port)),
    }
}

fn text(session: &SessionDescription) -> String {
    String::from_utf8(session.to_bytes()).unwrap()
}

/// The description after a trip over the wire, with `from` replaced by `to`.
fn sent(session: &SessionDescription, from: &str, to: &str) -> SessionDescription {
    let before = text(session);
    let after = before.replace(from, to);
    assert!(from == to || before != after, "no {from:?} in {before}");
    parse(after.as_bytes()).unwrap()
}

fn whole(session: &SessionDescription) -> SessionDescription {
    sent(session, "", "")
}

fn has_ice(session: &SessionDescription) -> bool {
    [
        "ice-ufrag",
        "ice-pwd",
        "ice-options",
        "candidate",
        "a=rtcp:",
    ]
    .iter()
    .any(|name| text(session).contains(name))
}

#[test]
fn both_sides_learn_the_others_candidates() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let offer = audio_offer(&caller);
    let on_wire = text(&offer);
    for line in [
        "a=ice-ufrag:8hhY\r\n",
        "a=ice-pwd:asd88fgpdd777uzjYhagZg\r\n",
        "a=ice-options:ice2\r\n",
        "a=candidate:1 1 UDP 2130706431 192.0.2.1 4000 typ host\r\n",
        "a=candidate:1 2 UDP 2130706430 192.0.2.1 4001 typ host\r\n",
        "a=rtcp-mux\r\n",
        "a=rtcp:4001\r\n",
    ] {
        assert!(on_wire.contains(line), "{line:?} in {on_wire}");
    }
    let (answer, agreed) = answer_audio(&whole(&offer), &callee).unwrap();
    // One port for both was offered: RTCP needs no candidate of its own.
    let mut of_caller = ice("192.0.2.1", 4000);
    of_caller.candidates.truncate(1);
    assert_eq!((agreed.ice, agreed.rtcp_mux), (Some(of_caller), true));
    let mut of_callee = ice("192.0.2.2", 5000);
    of_callee.candidates.truncate(1);
    let taken = accept_answer(&offer, &whole(&answer)).unwrap();
    assert_eq!((taken.ice, taken.rtcp_mux), (Some(of_callee), true));
    assert!(!text(&answer).contains("a=rtcp:"), "{}", text(&answer));
}

#[test]
fn rtcp_keeps_its_own_candidate_without_mux() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let offer = audio_offer(&caller);
    let (answer, agreed) = answer_audio(&sent(&offer, "a=rtcp-mux\r\n", ""), &callee).unwrap();
    assert_eq!(agreed.ice, Some(ice("192.0.2.1", 4000)));
    assert!(!agreed.rtcp_mux);
    assert!(text(&answer).contains("a=rtcp:5001\r\n"));
    let taken = accept_answer(&offer, &whole(&answer)).unwrap();
    assert_eq!(taken.ice, Some(ice("192.0.2.2", 5000)));
    assert!(!taken.rtcp_mux);
}

#[test]
fn a_side_without_ice_leaves_it_out() {
    let (with, mut without) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    without.ice = None;
    let offer = audio_offer(&with);
    let (answer, agreed) = answer_audio(&whole(&offer), &without).unwrap();
    assert!(agreed.ice.is_none() && !has_ice(&answer) && !text(&answer).contains("mux"));
    assert_eq!(accept_answer(&offer, &whole(&answer)).unwrap().ice, None);

    let offer = audio_offer(&without);
    assert!(!has_ice(&offer) && !text(&offer).contains("mux"));
    let (answer, agreed) = answer_audio(&whole(&offer), &with).unwrap();
    assert!(agreed.ice.is_none() && !has_ice(&answer));
    assert!(!text(&answer).contains("ice-mismatch"));
}

#[test]
fn a_rewritten_offer_is_answered_with_a_mismatch() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let offer = audio_offer(&caller);
    for (from, to) in [
        ("c=IN IP4 192.0.2.1", "c=IN IP4 203.0.113.9"),
        ("m=audio 4000", "m=audio 4010"),
    ] {
        let (answer, agreed) = answer_audio(&sent(&offer, from, to), &callee).unwrap();
        assert_eq!(agreed.ice, None, "{to}");
        assert!(text(&answer).contains("a=ice-mismatch\r\n"), "{to}");
        assert!(!has_ice(&answer), "{to}");
        let taken = accept_answer(&offer, &whole(&answer)).unwrap();
        assert_eq!(taken.ice, None);
        // Our next offer does not repeat what only an answer may say.
        assert!(!text(&reoffer(&answer, Direction::SendOnly, None)).contains("mismatch"));
    }
    // The port of RTCP counts too, when it has one.
    let own_port = sent(&offer, "a=rtcp-mux\r\n", "");
    let (answer, _) =
        answer_audio(&sent(&own_port, "a=rtcp:4001", "a=rtcp:4011"), &callee).unwrap();
    assert!(text(&answer).contains("a=ice-mismatch"));
}

#[test]
fn a_rewritten_answer_ends_ice_too() {
    let offer = audio_offer(&local("192.0.2.1", 4000));
    let (answer, _) = answer_audio(&whole(&offer), &local("192.0.2.2", 5000)).unwrap();
    let answer = sent(&answer, "c=IN IP4 192.0.2.2", "c=IN IP4 203.0.113.9");
    let taken = accept_answer(&offer, &answer).unwrap();
    assert_eq!(taken.ice, None);
    assert_eq!(taken.remote, "203.0.113.9:5000".parse().unwrap());
}

#[test]
fn an_address_still_to_come_is_no_mismatch() {
    let callee = local("192.0.2.2", 5000);
    let offer = audio_offer(&local("192.0.2.1", 4000));
    let unknown = sent(&offer, "c=IN IP4 192.0.2.1", "c=IN IP4 0.0.0.0");
    let unknown = sent(&unknown, "m=audio 4000", "m=audio 9");
    assert!(answer_audio(&unknown, &callee).unwrap().1.ice.is_some());
}

#[test]
fn candidates_we_cannot_use_are_passed_over() {
    let callee = local("192.0.2.2", 5000);
    let offer = audio_offer(&local("192.0.2.1", 4000));
    let more = concat!(
        "a=candidate:2 1 TCP 2105458943 192.0.2.1 9 typ host tcptype active\r\n",
        "a=candidate:3 1 UDP 1 host.example 4000 typ host\r\n",
        "a=candidate:4 1 UDP 1 192.0.2.1 4000 typ other\r\n",
        "a=candidate:5 1 UDP 99999999999 192.0.2.1 4000 typ host\r\n",
        "a=candidate:6 3 UDP 1 192.0.2.1 4000 typ host\r\n",
        "a=candidate:7 1 UDP 1 192.0.2.1 0 typ host\r\n",
        "a=candidate:\r\n",
        "a=candidate:8 1 udp 1694498815 198.51.100.3 45664 typ srflx raddr 192.0.2.1 rport 4000 generation 0\r\n",
        "a=ice-options:ice2\r\n",
    );
    let offer = sent(&offer, "a=ice-options:ice2\r\n", more);
    let candidates = answer_audio(&offer, &callee)
        .unwrap()
        .1
        .ice
        .unwrap()
        .candidates;
    let foundations: Vec<&str> = candidates.iter().map(|c| c.foundation.as_str()).collect();
    assert_eq!(foundations, ["8", "1"]);
    assert_eq!(candidates[0].kind, IceKind::ServerReflexive);
    assert_eq!(
        candidates[0].related,
        Some("192.0.2.1:4000".parse().unwrap())
    );
}

#[test]
fn credentials_may_stand_for_the_whole_session_but_must_be_sound() {
    let callee = local("192.0.2.2", 5000);
    let offer = audio_offer(&local("192.0.2.1", 4000));
    let moved = sent(&offer, "a=ice-ufrag:8hhY\r\n", "");
    let moved = sent(
        &moved,
        "t=0 0\r\n",
        "t=0 0\r\na=ice-lite\r\na=ice-ufrag:8hhY\r\n",
    );
    let agreed = answer_audio(&moved, &callee).unwrap().1.ice.unwrap();
    assert_eq!((agreed.ufrag.as_str(), agreed.lite), ("8hhY", true));
    for (from, to) in [
        ("ufrag:8hhY", "ufrag:8hh"),
        ("ufrag:8hhY", "ufrag:8hh:"),
        (PASSWORD, "tooshort"),
    ] {
        let (answer, agreed) = answer_audio(&sent(&offer, from, to), &callee).unwrap();
        assert!(agreed.ice.is_none() && !has_ice(&answer), "{to}");
    }
}

#[test]
fn the_session_repeats_only_what_was_agreed() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let offer = audio_offer(&caller);
    let settled = |callee: &LocalAudio, offered: &SessionDescription| {
        let (answer, _) = answer_audio(offered, callee).unwrap();
        let agreed = accept_call_answer(&offer, &whole(&answer)).unwrap();
        text(&agreed_offer(&offer, &agreed))
    };
    let muxed = settled(&callee, &whole(&offer));
    assert!(muxed.contains("a=candidate:1 1 ") && muxed.contains("a=rtcp-mux"));
    assert!(!muxed.contains("a=candidate:1 2 ") && !muxed.contains("a=rtcp:"));
    let own_port = settled(&callee, &sent(&offer, "a=rtcp-mux\r\n", ""));
    assert!(own_port.contains("a=candidate:1 2 ") && own_port.contains("a=rtcp:4001"));
    let without = LocalAudio {
        ice: None,
        ..callee
    };
    let plain = settled(&without, &whole(&offer));
    assert!(!plain.contains("ice-") && !plain.contains("candidate") && !plain.contains("a=rtcp"));
}

/// Until video and DTLS go through ICE too, a call with one of them has none.
#[test]
fn video_and_dtls_go_without_ice() {
    let video = LocalVideo {
        port: 6000,
        crypto: None,
    };
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let offer = call_offer(&caller, &video);
    assert!(!has_ice(&offer));
    let mut lines = whole(&audio_offer(&caller));
    lines.media.push(offer.media[1].clone());
    let (answer, agreed) = answer_call(&lines, &callee, Some(&video)).unwrap();
    assert!(agreed.video.is_some() && agreed.audio.ice.is_none() && !has_ice(&answer));
    // Audio only: the video is declined, and nothing stands in the way.
    assert!(
        answer_call(&lines, &callee, None)
            .unwrap()
            .1
            .audio
            .ice
            .is_some()
    );

    let key = LocalKey {
        key: InlineKey {
            master_key: [1; 16],
            master_salt: [2; 14],
        },
        optional: false,
        dtls: Some(LocalDtls {
            fingerprint: [3; 32],
            offered: true,
            active: true,
            video_active: true,
        }),
    };
    let secured = |local: LocalAudio| LocalAudio {
        crypto: Some(key.clone()),
        ..local
    };
    let offer = audio_offer(&secured(caller.clone()));
    assert!(!has_ice(&offer));
    let mut lines = whole(&offer);
    let ice_lines = audio_offer(&caller).media[0].attributes.clone();
    lines.media[0].attributes.extend(ice_lines);
    let (answer, agreed) = answer_audio(&lines, &secured(callee)).unwrap();
    assert!(agreed.crypto.is_some() && agreed.ice.is_none() && !has_ice(&answer));
}

#[test]
fn the_password_is_not_in_debug_output() {
    assert!(!format!("{:?}", local("192.0.2.1", 4000)).contains(PASSWORD));
}

/// `local`, seen from the internet as `rtp` and `rtcp` of 203.0.113.5.
fn behind_a_router(ip: &str, port: u16, rtp: u16, rtcp: u16) -> LocalAudio {
    let mut local = local(ip, port);
    let ice = local.ice.as_mut().unwrap();
    for (component, public) in [(1, rtp), (2, rtcp)] {
        ice.candidates.push(IceCandidate {
            foundation: "2".into(),
            component,
            priority: 1_694_498_816 - u32::from(component),
            address: format!("203.0.113.5:{public}").parse().unwrap(),
            kind: IceKind::ServerReflexive,
            related: Some(ice.candidates[usize::from(component) - 1].address),
        });
    }
    local
}

#[test]
fn the_public_address_is_the_one_named_first() {
    let caller = behind_a_router("192.168.1.2", 4000, 61000, 62000);
    let offer = audio_offer(&caller);
    let on_wire = text(&offer);
    for line in [
        "c=IN IP4 203.0.113.5\r\n",
        "m=audio 61000 ",
        "a=rtcp:62000\r\n",
        "a=candidate:1 1 UDP 2130706431 192.168.1.2 4000 typ host\r\n",
        "a=candidate:2 1 UDP 1694498815 203.0.113.5 61000 typ srflx raddr 192.168.1.2 rport 4000\r\n",
        "a=candidate:2 2 UDP 1694498814 203.0.113.5 62000 typ srflx raddr 192.168.1.2 rport 4001\r\n",
    ] {
        assert!(on_wire.contains(line), "{line:?} in {on_wire}");
    }
    // The far end finds that address among the candidates: nobody has rewritten it.
    for mux in ["a=rtcp-mux\r\n", ""] {
        let offer = sent(&offer, "a=rtcp-mux\r\n", mux);
        let callee = behind_a_router("192.168.7.7", 5000, 51000, 52000);
        let (answer, agreed) = answer_audio(&offer, &callee).unwrap();
        assert!(agreed.ice.is_some());
        assert_eq!(agreed.remote, "203.0.113.5:61000".parse().unwrap());
        let on_wire = text(&answer);
        assert!(on_wire.contains("m=audio 51000 ") && on_wire.contains("c=IN IP4 203.0.113.5"));
        assert_eq!(on_wire.contains("a=rtcp:52000\r\n"), mux.is_empty());
        let taken = accept_answer(&audio_offer(&caller), &whole(&answer)).unwrap();
        assert!(taken.ice.is_some());
    }
}

/// The far end takes RTCP to be on the next port unless told.
#[test]
fn a_far_end_without_ice_is_told_where_the_public_rtcp_is() {
    let mut plain = local("192.0.2.1", 4000);
    plain.ice = None;
    for (rtcp, told) in [(51001, false), (52000, true)] {
        let callee = behind_a_router("192.168.7.7", 5000, 51000, rtcp);
        let (answer, agreed) = answer_audio(&audio_offer(&plain), &callee).unwrap();
        assert_eq!(agreed.ice, None);
        let on_wire = text(&answer);
        assert!(on_wire.contains("c=IN IP4 203.0.113.5\r\n") && on_wire.contains("m=audio 51000 "));
        assert_eq!(
            on_wire.contains(&format!("a=rtcp:{rtcp}\r\n")),
            told,
            "{on_wire}"
        );
        assert!(!on_wire.contains("candidate") && !on_wire.contains("ice-"));

        // As the one that called: what is repeated later says it too.
        let offer = audio_offer(&callee);
        let (answer, _) = answer_audio(&whole(&offer), &plain).unwrap();
        let audio = accept_answer(&offer, &whole(&answer)).unwrap();
        let agreed = CallNegotiated { audio, video: None };
        let again = text(&reoffer(
            &agreed_offer(&offer, &agreed),
            Direction::SendOnly,
            None,
        ));
        assert!(again.contains("c=IN IP4 203.0.113.5\r\n") && again.contains("m=audio 51000 "));
        assert_eq!(
            again.contains(&format!("a=rtcp:{rtcp}\r\n")),
            told,
            "{again}"
        );
        assert!(!again.contains("candidate") && !again.contains("ice-"));
    }
}

#[test]
fn an_rtcp_mapping_on_another_address_is_named_whole() {
    let mut caller = behind_a_router("192.168.1.2", 4000, 61000, 62000);
    caller.ice.as_mut().unwrap().candidates[3].address = "203.0.113.6:62000".parse().unwrap();
    let offer = audio_offer(&caller);
    assert!(text(&offer).contains("a=rtcp:62000 IN IP4 203.0.113.6\r\n"));
    let offer = sent(&offer, "a=rtcp-mux\r\n", "");
    let (_, agreed) = answer_audio(&offer, &local("192.0.2.2", 5000)).unwrap();
    assert!(agreed.ice.is_some(), "taken for a rewritten one");
}

/// When ICE begins again it is answered without, and the public address stays.
#[test]
fn an_offer_taken_without_its_ice_gets_the_public_address() {
    let offer = whole(&audio_offer(&local("192.0.2.1", 4000)));
    let callee = behind_a_router("192.168.7.7", 5000, 51000, 51001);
    let (answer, agreed) = answer_audio(&without_ice(&offer), &callee).unwrap();
    assert_eq!(agreed.ice, None);
    let on_wire = text(&answer);
    assert!(
        on_wire.contains("m=audio 51000 ") && !on_wire.contains("candidate"),
        "{on_wire}"
    );
    assert!(!on_wire.contains("ice-mismatch"));
}

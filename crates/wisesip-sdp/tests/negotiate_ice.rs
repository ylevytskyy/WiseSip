//! ICE in the offer and the answer (RFC 8839).

use wisesip_sdp::*;

const PASSWORD: &str = "asd88fgpdd777uzjYhagZg";

fn ice(ip: &str, port: u16) -> IceDescription {
    let candidate = |component: u8| IceCandidate {
        foundation: "1".into(),
        component,
        priority: 2_130_706_432 - u32::from(component),
        address: (
            ip.parse::<std::net::IpAddr>().unwrap(),
            port + u16::from(component) - 1,
        )
            .into(),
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

fn camera(ip: Option<&str>, port: u16) -> LocalVideo {
    LocalVideo {
        port,
        crypto: None,
        ice: Some(IceDescription {
            ufrag: format!("v{port}"),
            ..ice(ip.unwrap_or("192.0.2.1"), port)
        }),
    }
}

/// One line of `session`, as the far end reads it.
fn line(session: &SessionDescription, index: usize) -> String {
    let whole = text(session);
    let at: Vec<_> = whole.match_indices("m=").map(|(at, _)| at).collect();
    let end = at.get(index + 1).copied().unwrap_or(whole.len());
    whole[at[index]..end].to_string()
}

#[test]
fn audio_and_video_each_have_an_ice_of_their_own() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let (ours, theirs) = (camera(None, 6000), camera(Some("192.0.2.2"), 7000));
    let offer = whole(&call_offer(&caller, &ours));
    assert!(line(&offer, 0).contains("a=candidate:1 2 ") && line(&offer, 1).contains(" 6000 typ"));
    let (answer, taken) = answer_call(&offer, &callee, Some(&theirs)).unwrap();
    let agreed = accept_call_answer(&offer, &whole(&answer)).unwrap();
    for (call, audio, video) in [(&taken, 4000, 6000), (&agreed, 5000, 7000)] {
        let of = |ice: &Option<IceDescription>| {
            let ice = ice.clone().expect("ICE");
            (
                ice.ufrag,
                ice.candidates.len(),
                ice.candidates[0].address.port(),
            )
        };
        assert_eq!(of(&call.audio.ice).2, audio);
        let video_of = call.video.as_ref().unwrap();
        assert_eq!(of(&video_of.ice), (format!("v{video}"), 1, video));
        assert!(video_of.rtcp_mux);
    }
    // What holds the session keeps both, each with one port for RTP and RTCP.
    let settled = agreed_offer(&offer, &agreed);
    for index in [0, 1] {
        let line = line(&settled, index);
        assert!(line.contains("a=ice-ufrag:") && line.contains("a=candidate:1 1 "));
        assert!(!line.contains("a=candidate:1 2 ") && !line.contains("a=rtcp:"));
    }
}

#[test]
fn a_far_end_may_have_ice_for_one_stream_only() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let (ours, theirs) = (camera(None, 6000), camera(Some("192.0.2.2"), 7000));
    let offer = whole(&call_offer(&caller, &ours));
    let audio_only = LocalAudio {
        ice: None,
        ..callee.clone()
    };
    let video_only = LocalVideo {
        ice: None,
        ..theirs.clone()
    };
    for (callee, theirs, has) in [
        (&callee, &video_only, [true, false]),
        (&audio_only, &theirs, [false, true]),
    ] {
        let (answer, taken) = answer_call(&offer, callee, Some(theirs)).unwrap();
        let agreed = accept_call_answer(&offer, &whole(&answer)).unwrap();
        for call in [taken, agreed.clone()] {
            let video = call.video.unwrap();
            assert_eq!([call.audio.ice.is_some(), video.ice.is_some()], has);
        }
        let settled = agreed_offer(&offer, &agreed);
        for index in [0, 1] {
            assert_eq!(line(&answer, index).contains("a=ice-"), has[index]);
            assert_eq!(line(&settled, index).contains("a=ice-"), has[index]);
        }
    }
}

#[test]
fn a_video_line_that_was_rewritten_goes_without_ice_by_itself() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let (ours, theirs) = (camera(None, 6000), camera(Some("192.0.2.2"), 7000));
    let offer = call_offer(&caller, &ours);
    let rewritten = sent(&offer, "m=video 6000", "m=video 6500");
    let (answer, agreed) = answer_call(&rewritten, &callee, Some(&theirs)).unwrap();
    assert!(agreed.audio.ice.is_some() && agreed.video.unwrap().ice.is_none());
    assert!(line(&answer, 1).contains("a=ice-mismatch") && !line(&answer, 0).contains("mismatch"));
}

/// The relay or the router may have another address for the video than for the audio.
#[test]
fn a_video_on_another_address_says_so_on_its_line() {
    let (caller, callee) = (local("192.0.2.1", 4000), local("192.0.2.2", 5000));
    let (ours, theirs) = (
        camera(Some("192.0.2.9"), 6000),
        camera(Some("192.0.2.8"), 7000),
    );
    let offer = whole(&call_offer(&caller, &ours));
    assert!(text(&offer).contains("c=IN IP4 192.0.2.1\r\nt="));
    assert!(line(&offer, 1).contains("c=IN IP4 192.0.2.9\r\n"));
    assert!(!line(&offer, 0).contains("c="));
    let (answer, taken) = answer_call(&offer, &callee, Some(&theirs)).unwrap();
    assert_eq!(
        taken.video.unwrap().remote,
        "192.0.2.9:6000".parse().unwrap()
    );
    let agreed = accept_call_answer(&offer, &whole(&answer)).unwrap();
    assert_eq!(
        agreed.video.unwrap().remote,
        "192.0.2.8:7000".parse().unwrap()
    );
    // On the audio's address nothing is said twice.
    assert!(!line(&call_offer(&caller, &camera(None, 6000)), 1).contains("c="));
}

/// The far end may take the call without ICE: it needs the video's public address too.
#[test]
fn the_videos_public_address_is_the_one_named_first() {
    let caller = behind_a_router("192.168.1.2", 4000, 61000, 61001);
    let behind = behind_a_router("192.168.1.2", 6000, 62000, 62007);
    let ours = LocalVideo {
        port: 6000,
        crypto: None,
        ice: behind.ice,
    };
    let offer = call_offer(&caller, &ours);
    assert!(line(&offer, 1).starts_with("m=video 62000 ") && !line(&offer, 1).contains("c="));
    let plain = LocalAudio {
        ice: None,
        ..local("192.0.2.2", 5000)
    };
    let theirs = LocalVideo {
        ice: None,
        ..camera(None, 7000)
    };
    let (answer, _) = answer_call(&whole(&offer), &plain, Some(&theirs)).unwrap();
    let agreed = accept_call_answer(&offer, &whole(&answer)).unwrap();
    // The session that a hold repeats still says where the video's RTCP comes.
    let settled = agreed_offer(&offer, &agreed);
    assert!(line(&settled, 1).starts_with("m=video 62000 "));
    assert!(line(&settled, 1).contains("a=rtcp:62007"));
    assert!(!line(&settled, 1).contains("a=ice-") && !line(&settled, 1).contains("candidate"));
}

#[test]
fn dtls_goes_through_ice() {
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
    let secured_video = |video: LocalVideo| LocalVideo {
        crypto: Some(key.key.clone()),
        ..video
    };
    let caller = secured(local("192.0.2.1", 4000));
    let callee = secured(local("192.0.2.2", 5000));
    let (ours, theirs) = (camera(None, 6000), camera(Some("192.0.2.2"), 7000));
    let offer = whole(&call_offer(&caller, &secured_video(ours)));
    let (answer, taken) = answer_call(&offer, &callee, Some(&secured_video(theirs))).unwrap();
    let agreed = accept_call_answer(&offer, &whole(&answer)).unwrap();
    for call in [taken, agreed] {
        let video = call.video.unwrap();
        for (keys, ice, muxed) in [
            (call.audio.crypto, call.audio.ice, call.audio.rtcp_mux),
            (video.crypto, video.ice, video.rtcp_mux),
        ] {
            assert!(matches!(keys, Some(AgreedKeys::Dtls(_))) && muxed);
            // RTCP has no port of its own with DTLS.
            assert!(ice.unwrap().candidates.iter().all(|c| c.component == 1) || !muxed);
        }
    }
    for index in [0, 1] {
        assert_eq!(line(&offer, index).matches("a=rtcp-mux").count(), 1);
        assert_eq!(line(&answer, index).matches("a=rtcp-mux").count(), 1);
    }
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

/// `kinds` and addresses for RTP, `h`osts first, and one port on for RTCP.
fn with_addresses(all: &[(IceKind, &str)]) -> LocalAudio {
    let first: std::net::SocketAddr = all[0].1.parse().unwrap();
    let mut local = local("192.0.2.1", 4000);
    (local.address, local.port) = (first.ip(), first.port());
    let candidates = all.iter().zip(1u32..).flat_map(|((kind, address), n)| {
        let address: std::net::SocketAddr = address.parse().unwrap();
        [1u8, 2].map(|component| IceCandidate {
            foundation: n.to_string(),
            component,
            priority: 1000 - 10 * n - u32::from(component),
            address: (address.ip(), address.port() + u16::from(component) - 1).into(),
            kind: *kind,
            related: (*kind != IceKind::Host).then_some(first),
        })
    });
    local.ice.as_mut().unwrap().candidates = candidates.collect();
    local
}

/// The address and port of the audio, and where RTCP is said to be.
fn named(session: &SessionDescription) -> (String, String) {
    let text = text(session);
    let of = |start: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(start));
        line.unwrap_or_default().to_string()
    };
    let port = of("m=audio ");
    let port = port.split(' ').next().unwrap();
    let address = of("c=IN ").split_once(' ').unwrap().1.to_string();
    (format!("{address} {port}"), of("a=rtcp:"))
}

const HOST_4: (IceKind, &str) = (IceKind::Host, "192.168.1.2:4000");
const HOST_6: (IceKind, &str) = (IceKind::Host, "[2001:db8::2]:6000");
const PUBLIC_4: (IceKind, &str) = (IceKind::ServerReflexive, "203.0.113.5:61000");
const PUBLIC_6: (IceKind, &str) = (IceKind::ServerReflexive, "[2001:db8::5]:62000");
const RELAYED: (IceKind, &str) = (IceKind::Relayed, "198.51.100.9:50000");
const RELAYED_6: (IceKind, &str) = (IceKind::Relayed, "[2001:db8::9]:51000");

/// Our first address is that of SIP. An answer goes by where the far end is.
#[test]
fn the_address_named_is_one_that_the_far_end_can_use() {
    let (host_4, host_6) = ("192.168.1.2 4000", "2001:db8::2 6000");
    let (public_4, public_6) = ("203.0.113.5 61000", "2001:db8::5 62000");
    let (relayed, relayed_6) = ("198.51.100.9 50000", "2001:db8::9 51000");
    for (ours, offered, to_ipv4, to_ipv6) in [
        (&[HOST_4, HOST_6][..], host_4, host_4, host_6),
        (&[HOST_6, HOST_4], host_6, host_4, host_6),
        (&[HOST_4, HOST_6, PUBLIC_4], public_4, public_4, host_6),
        // Any address of the family is better than a public one of the other.
        (&[HOST_4, HOST_6, PUBLIC_6], host_4, host_4, public_6),
        (&[HOST_4, HOST_6, RELAYED], host_4, host_4, host_6),
        // Without IPv4 of our own it is the relay's, or what a server saw behind the NAT64.
        (&[HOST_6, RELAYED], relayed, relayed, host_6),
        (&[HOST_6, PUBLIC_4, RELAYED], relayed, relayed, host_6),
        (&[HOST_6, PUBLIC_4], public_4, public_4, host_6),
        (&[HOST_6, PUBLIC_6], public_6, public_6, public_6),
        (&[HOST_6], host_6, host_6, host_6),
        // The relay's of IPv6 is for those whose own is not.
        (&[HOST_4, RELAYED, RELAYED_6], host_4, host_4, relayed_6),
        (
            &[HOST_4, PUBLIC_4, RELAYED, RELAYED_6],
            public_4,
            public_4,
            relayed_6,
        ),
        (&[HOST_6, RELAYED, RELAYED_6], relayed, relayed, host_6),
        (
            &[HOST_4, HOST_6, RELAYED, RELAYED_6],
            host_4,
            host_4,
            host_6,
        ),
        // Nothing may be known but the relay.
        (&[RELAYED], relayed, relayed, relayed),
        (&[RELAYED, RELAYED_6], relayed, relayed, relayed_6),
    ] {
        let ours = with_addresses(ours);
        assert_eq!(named(&audio_offer(&ours)).0, offered, "{ours:?}");
        for (at, expected) in [("192.0.2.7", to_ipv4), ("2001:db8::7", to_ipv6)] {
            for has_ice in [true, false] {
                let mut far = local(at, 7000);
                far.ice = far.ice.filter(|_| has_ice);
                let mux = if has_ice { "a=rtcp-mux\r\n" } else { "" };
                let offer = sent(&audio_offer(&far), mux, "");
                let (answer, agreed) = answer_audio(&offer, &ours).unwrap();
                assert_eq!(agreed.ice.is_some(), has_ice);
                let (audio, rtcp) = named(&answer);
                assert_eq!(audio, expected, "{at} {ours:?}");
                // Where nothing is said it is on the next port.
                let next = expected.split(' ').nth(1).unwrap().parse::<u16>().unwrap() + 1;
                let next = if has_ice {
                    next.to_string()
                } else {
                    String::new()
                };
                assert_eq!(rtcp, next, "{at} {ours:?}");
            }
        }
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
    let (answer, agreed) = answer_audio(&without_ice(&offer, |_| false), &callee).unwrap();
    assert_eq!(agreed.ice, None);
    let on_wire = text(&answer);
    assert!(
        on_wire.contains("m=audio 51000 ") && !on_wire.contains("candidate"),
        "{on_wire}"
    );
    assert!(!on_wire.contains("ice-mismatch"));
}

/// ICE that goes on for one line and begins again for the other. What was said for all lines at once
/// goes with the one that keeps it.
#[test]
fn an_offer_may_be_taken_without_the_ice_of_one_line() {
    let offer = call_offer(&local("192.0.2.1", 4000), &camera(None, 6000));
    let offer = text(&offer);
    let ufrag = offer
        .lines()
        .find(|l| l.starts_with("a=ice-ufrag"))
        .unwrap();
    let password = offer.lines().find(|l| l.starts_with("a=ice-pwd")).unwrap();
    let for_all = offer
        .replacen(&format!("{ufrag}\r\n"), "", 1)
        .replacen(&format!("{password}\r\n"), "", 1)
        .replacen("m=audio", &format!("{ufrag}\r\n{password}\r\nm=audio"), 1);
    let for_all = parse(for_all.as_bytes()).unwrap();
    let callee = local("192.0.2.2", 5000);
    let theirs = camera(None, 7000);
    for (kept, has) in [
        (MediaKind::Audio, [true, false]),
        (MediaKind::Video, [false, true]),
    ] {
        let taken = without_ice(&for_all, |line| line.kind == kept);
        let (_, agreed) = answer_call(&taken, &callee, Some(&theirs)).unwrap();
        let video = agreed.video.unwrap();
        assert_eq!([agreed.audio.ice.is_some(), video.ice.is_some()], has);
    }
}

/// The pairs that ICE chose: ours on `ports` of `ip`, the public address of 10.0.0.1.
fn chosen(ip: &str, ports: &[u16], remote: Option<&[&str]>) -> IceChosen {
    let ours = (1..).zip(ports).map(|(component, port)| IceCandidate {
        foundation: "2".into(),
        component,
        priority: 1_694_498_816 - u32::from(component),
        address: format!("{ip}:{port}").parse().unwrap(),
        kind: IceKind::ServerReflexive,
        related: Some("10.0.0.1:4000".parse().unwrap()),
    });
    IceChosen {
        ours: ours.collect(),
        remote: remote.map(|all| all.iter().map(|a| a.parse().unwrap()).collect()),
    }
}

/// The lines of ICE and of the address in `session`, in order.
fn ice_lines(session: &SessionDescription) -> Vec<String> {
    let of_ice = ["c=", "m=", "a=rtcp:", "a=ice-", "a=candidate", "a=remote-"];
    let all = text(session);
    let lines = all.lines().map(str::to_string);
    lines
        .filter(|line| of_ice.iter().any(|start| line.starts_with(start)))
        .collect()
}

#[test]
fn an_offer_after_the_choice_names_the_chosen_pairs_only() {
    let first = audio_offer(&local("10.0.0.1", 4000));
    let chose = chosen(
        "198.51.100.7",
        &[6000, 6003],
        Some(&["192.0.2.9:7000", "192.0.2.9:7005"]),
    );
    let mut offer = reoffer(&first, Direction::SendOnly, None);
    say_chosen(&mut offer, MediaKind::Audio, &chose);
    assert_eq!(
        ice_lines(&offer),
        [
            "c=IN IP4 10.0.0.1",
            "m=audio 6000 RTP/AVP 0 101",
            "c=IN IP4 198.51.100.7",
            "a=rtcp:6003",
            "a=ice-ufrag:8hhY",
            &format!("a=ice-pwd:{PASSWORD}"),
            "a=ice-options:ice2",
            "a=candidate:2 1 UDP 1694498815 198.51.100.7 6000 typ srflx raddr 10.0.0.1 rport 4000",
            "a=candidate:2 2 UDP 1694498814 198.51.100.7 6003 typ srflx raddr 10.0.0.1 rport 4000",
            "a=remote-candidates:1 192.0.2.9 7000 2 192.0.2.9 7005",
        ]
    );
    assert_eq!(offer.origin.address, first.origin.address);
    // Said once more, it is the same.
    let mut again = offer.clone();
    say_chosen(&mut again, MediaKind::Audio, &chose);
    assert_eq!(text(&again), text(&offer));
    // The far end takes it as what it is.
    let (_, agreed) = answer_audio(&whole(&offer), &local("192.0.2.9", 7000)).unwrap();
    let candidates = agreed.ice.unwrap().candidates;
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].address, agreed.remote);
    // On the address of the session there is no need to say it again.
    say_chosen(
        &mut offer,
        MediaKind::Audio,
        &chosen("10.0.0.1", &[4000], None),
    );
    let lines = ice_lines(&offer);
    assert_eq!(
        lines[..2],
        ["c=IN IP4 10.0.0.1", "m=audio 4000 RTP/AVP 0 101"]
    );
    assert_eq!(lines.iter().filter(|l| l.contains("candidate")).count(), 1);
}

#[test]
fn an_answer_after_the_choice_names_our_side_of_it_only() {
    let offer = audio_offer(&local("192.0.2.9", 7000));
    let (mut answer, _) = answer_audio(&whole(&offer), &local("10.0.0.1", 4000)).unwrap();
    say_chosen(
        &mut answer,
        MediaKind::Audio,
        &chosen("198.51.100.7", &[6000], None),
    );
    let lines = ice_lines(&answer);
    assert_eq!(
        lines[1..3],
        ["m=audio 6000 RTP/AVP 0 101", "c=IN IP4 198.51.100.7"]
    );
    assert_eq!(lines.iter().filter(|l| l.contains("candidate")).count(), 1);
    assert!(
        accept_answer(&offer, &whole(&answer))
            .unwrap()
            .ice
            .is_some()
    );
}

#[test]
fn a_choice_is_said_on_a_live_line_with_ice_of_its_kind_only() {
    let mut plain = local("10.0.0.1", 4000);
    plain.ice = None;
    let mut declined = audio_offer(&local("10.0.0.1", 4000));
    declined.media[0].port = 0;
    let video = audio_offer(&local("10.0.0.1", 4000));
    for (session, kind) in [
        (audio_offer(&plain), MediaKind::Audio),
        (declined, MediaKind::Audio),
        (video, MediaKind::Video),
    ] {
        let mut said = session.clone();
        say_chosen(&mut said, kind, &chosen("198.51.100.7", &[6000], None));
        assert_eq!(said, session);
    }
}

#[test]
fn the_far_ends_side_of_a_choice_goes_with_its_ice() {
    let mut offer = audio_offer(&local("10.0.0.1", 4000));
    let chose = chosen("10.0.0.1", &[4000, 4001], Some(&["192.0.2.9:7000"]));
    say_chosen(&mut offer, MediaKind::Audio, &chose);
    assert!(text(&offer).contains("a=remote-candidates:1 192.0.2.9 7000\r\n"));
    assert!(!text(&without_ice(&offer, |_| false)).contains("candidate"));
}

/// `session` with one audio line and one video line, both with ICE.
fn with_video(ip: &str, port: u16) -> (LocalAudio, LocalVideo) {
    let video = LocalVideo {
        port: port + 10,
        crypto: None,
        ice: Some(ice(ip, port + 10)),
    };
    (local(ip, port), video)
}

#[test]
fn a_description_at_another_place_differs_in_nothing_else() {
    let (audio, video) = with_video("192.0.2.1", 4000);
    let before = call_offer(&audio, &video);
    let (mut audio, mut video) = with_video("203.0.113.9", 6000);
    for ice in [audio.ice.as_mut(), video.ice.as_mut()] {
        ice.unwrap().ufrag = "nEw1".into();
    }
    let mut moved = before.clone();
    move_to(&mut moved, &audio, Some(&video), [None; 2]);
    let mut lines: Vec<_> = text(&moved).lines().map(str::to_string).collect();
    let mut expected: Vec<_> = text(&call_offer(&audio, &video))
        .lines()
        .map(str::to_string)
        .collect();
    // The origin names the session, and that is the old one still.
    assert_eq!(moved.origin, before.origin);
    for all in [&mut lines, &mut expected] {
        all.retain(|line| !line.starts_with("o="));
        all.sort();
    }
    assert_eq!(lines, expected);
}

#[test]
fn a_line_without_ice_moves_to_the_address_that_its_far_end_can_use() {
    let (audio, video) = with_video("192.0.2.1", 4000);
    let before = call_offer(&audio, &video);
    let mut moved = without_ice(&before, |line| line.kind == MediaKind::Video);
    let far = "198.51.100.7".parse().unwrap();
    let (mut audio, video) = with_video("203.0.113.9", 6000);
    // What a STUN server said: the far end can use nothing else.
    let mut public = audio.ice.as_ref().unwrap().candidates.clone();
    for candidate in &mut public {
        candidate.related = Some(candidate.address);
        candidate.address.set_ip("198.51.100.99".parse().unwrap());
        candidate.kind = IceKind::ServerReflexive;
    }
    audio.ice.as_mut().unwrap().candidates.extend(public);
    move_to(&mut moved, &audio, Some(&video), [Some(far), None]);
    let [line, of_video] = &moved.media[..] else {
        panic!("{}", text(&moved));
    };
    assert_eq!((line.port, of_video.port), (6000, 6010));
    let names = |line: &Media, name: &str| line.attributes.iter().any(|a| a.name == name);
    for name in ["ice-ufrag", "ice-pwd", "ice-options", "candidate"] {
        assert!(!names(line, name), "{name}: {}", text(&moved));
        assert!(names(of_video, name), "{name}: {}", text(&moved));
    }
    assert!(text(&moved).contains("c=IN IP4 198.51.100.99\r\n"));
    assert!(!text(&moved).contains(" 192.0.2.1 4"), "{}", text(&moved));
}

#[test]
fn a_declined_line_stays_declined_after_a_move() {
    let (audio, video) = with_video("192.0.2.1", 4000);
    let mut moved = call_offer(&audio, &video);
    moved.media[1].port = 0;
    moved.media[1].attributes.clear();
    let (audio, video) = with_video("203.0.113.9", 6000);
    move_to(&mut moved, &audio, Some(&video), [None; 2]);
    assert_eq!((moved.media[0].port, moved.media[1].port), (6000, 0));
    assert!(moved.media[1].attributes.is_empty());
}

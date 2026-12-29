#![no_main]

use libfuzzer_sys::fuzz_target;
use wisesip_sdp::{
    AudioFormat, IceCandidate, IceDescription, IceKind, LocalAudio, LocalVideo, accept_answer,
    accept_call_answer, agreed_offer, answer_audio, answer_call, audio_offer, call_offer, parse,
};

fuzz_target!(|data: &[u8]| {
    let Ok(first) = parse(data) else {
        return;
    };
    // Accessors and negotiation must not panic on whatever the parser let through.
    for m in &first.media {
        let _ = (first.direction(m), first.connection_of(m).map(|c| c.ip()));
        for pt in [0u8, 8, 96, 127, 255] {
            let _ = m.rtpmap(pt);
        }
    }
    let local = LocalAudio {
        address: [192, 0, 2, 1].into(),
        port: 4000,
        session_id: 1,
        formats: vec![AudioFormat::Pcmu, AudioFormat::Pcma],
        crypto: None,
        ice: Some(IceDescription {
            ufrag: "ours".into(),
            password: "a/password/of/ours/22+".into(),
            candidates: vec![IceCandidate {
                foundation: "1".into(),
                component: 1,
                priority: 1,
                address: ([192, 0, 2, 1], 4000).into(),
                kind: IceKind::Host,
                related: None,
            }],
            lite: false,
        }),
    };
    if let Ok((answer, _)) = answer_audio(&first, &local) {
        assert_eq!(answer.media.len(), first.media.len());
    }
    let offer = audio_offer(&local);
    let _ = accept_answer(&offer, &first);
    if let Ok(agreed) = accept_call_answer(&offer, &first) {
        let again = agreed_offer(&offer, &agreed);
        assert_eq!(parse(&again.to_bytes()).unwrap(), again);
    }
    let video = LocalVideo {
        port: 4002,
        crypto: None,
    };
    if let Ok((answer, _)) = answer_call(&first, &local, Some(&video)) {
        assert_eq!(answer.media.len(), first.media.len());
    }
    let _ = answer_call(&first, &local, None);
    let _ = accept_call_answer(&call_offer(&local, &video), &first);
    // Anything that parses must survive serialize and parse unchanged.
    let second = parse(&first.to_bytes()).expect("serialized description must parse");
    assert_eq!(first, second);
});

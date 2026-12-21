#![no_main]

use libfuzzer_sys::fuzz_target;
use wisesip_sdp::{
    AudioFormat, LocalAudio, LocalVideo, accept_answer, accept_call_answer, answer_audio,
    answer_call, audio_offer, call_offer, parse,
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
    };
    if let Ok((answer, _)) = answer_audio(&first, &local) {
        assert_eq!(answer.media.len(), first.media.len());
    }
    let _ = accept_answer(&audio_offer(&local), &first);
    let video = LocalVideo { port: 4002 };
    if let Ok((answer, _)) = answer_call(&first, &local, Some(&video)) {
        assert_eq!(answer.media.len(), first.media.len());
    }
    let _ = answer_call(&first, &local, None);
    let _ = accept_call_answer(&call_offer(&local, &video), &first);
    // Anything that parses must survive serialize and parse unchanged.
    let second = parse(&first.to_bytes()).expect("serialized description must parse");
    assert_eq!(first, second);
});

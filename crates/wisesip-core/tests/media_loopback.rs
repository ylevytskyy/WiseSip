//! Media sessions over real loopback UDP sockets: pacing, what goes on the wire, and audio
//! sources and sinks.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};
use tokio::net::UdpSocket;
use wisesip_audio::{
    tone::{Tone, analyze},
    wav,
};
use wisesip_core::{AudioSink, AudioSinkSpec, AudioSource, AudioSourceSpec, MediaSession};
use wisesip_rtp::RtpPacket;
use wisesip_sdp::{AudioFormat, Direction, Negotiated};

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// A fresh file path in the system's temporary directory.
fn temp(name: &str) -> PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("wisesip-{unique}-{name}"))
}

fn negotiated(remote_port: u16, format: AudioFormat) -> Negotiated {
    Negotiated {
        format,
        payload_type: format.payload_type(),
        remote: SocketAddr::new(LOCAL, remote_port),
        direction: Direction::SendRecv,
        event_payload_type: None,
        crypto: None,
        rtcp_mux: false,
        ice: None,
    }
}

fn source(spec: &str) -> AudioSource {
    AudioSource::open(&spec.parse().unwrap()).unwrap()
}

fn sink(path: &std::path::Path) -> AudioSink {
    AudioSink::create(&AudioSinkSpec::File(path.to_path_buf())).unwrap()
}

fn recorded(path: &std::path::Path) -> wav::Wav {
    let wav = wav::parse(&std::fs::read(path).unwrap()).unwrap();
    std::fs::remove_file(path).unwrap();
    wav
}

#[test]
fn source_and_sink_specs_parse_from_the_command_line_forms() {
    assert_eq!("null".parse(), Ok(AudioSourceSpec::Null));
    assert_eq!("tone:440".parse(), Ok(AudioSourceSpec::Tone(440)));
    assert_eq!(
        "file:/tmp/a b.wav".parse(),
        Ok(AudioSourceSpec::File("/tmp/a b.wav".into()))
    );
    assert_eq!("null".parse(), Ok(AudioSinkSpec::Null));
    assert_eq!(
        "file:out.wav".parse(),
        Ok(AudioSinkSpec::File("out.wav".into()))
    );
    for bad in [
        "",
        "mic",
        "tone:",
        "tone:abc",
        "tone:0",
        "tone:4000",
        "file:",
    ] {
        assert!(bad.parse::<AudioSourceSpec>().is_err(), "{bad:?}");
    }
    for bad in ["", "tone:440", "speaker", "file:"] {
        assert!(bad.parse::<AudioSinkSpec>().is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn a_session_binds_an_even_rtp_port() {
    for _ in 0..5 {
        let session = MediaSession::bind(LOCAL).await.unwrap();
        assert_eq!(session.local_port() % 2, 0);
        assert_ne!(session.local_port(), 0);
    }
}

#[tokio::test]
async fn packets_go_out_every_20_ms_with_the_negotiated_identity() {
    let peer = UdpSocket::bind((LOCAL, 0)).await.unwrap();
    let session = MediaSession::bind(LOCAL).await.unwrap();
    let handle = session.start(
        &negotiated(peer.local_addr().unwrap().port(), AudioFormat::Pcma),
        source("tone:440"),
        AudioSink::create(&AudioSinkSpec::Null).unwrap(),
        "test@localhost".into(),
    );
    let mut buf = [0u8; 2048];
    let mut seen: Vec<(bool, u8, u16, u32, u32, usize)> = Vec::new();
    let started = std::time::Instant::now();
    while seen.len() < 50 {
        let (n, _) = tokio::time::timeout(Duration::from_secs(3), peer.recv_from(&mut buf))
            .await
            .expect("an RTP packet")
            .unwrap();
        let p = RtpPacket::parse(&buf[..n]).unwrap();
        seen.push((
            p.marker,
            p.payload_type,
            p.sequence,
            p.timestamp,
            p.ssrc,
            p.payload.len(),
        ));
    }
    let elapsed = started.elapsed();
    let stats = handle.stop().await;
    // 50 packets are one second of audio.
    assert!(
        (Duration::from_millis(850)..Duration::from_millis(1400)).contains(&elapsed),
        "50 packets took {elapsed:?}"
    );
    assert!(stats.sent >= 50, "{stats:?}");
    for (i, packet) in seen.iter().enumerate() {
        let (marker, payload_type, sequence, timestamp, ssrc, len) = *packet;
        assert_eq!(marker, i == 0, "packet {i}");
        assert_eq!(payload_type, 8);
        assert_eq!(len, 160);
        assert_eq!(ssrc, seen[0].4);
        assert_eq!(sequence, seen[0].2.wrapping_add(i as u16));
        assert_eq!(timestamp, seen[0].3.wrapping_add(i as u32 * 160));
    }
}

#[tokio::test]
async fn two_sessions_record_each_others_tone() {
    let (a_file, b_file) = (temp("a.wav"), temp("b.wav"));
    let a = MediaSession::bind(LOCAL).await.unwrap();
    let b = MediaSession::bind(LOCAL).await.unwrap();
    let (a_port, b_port) = (a.local_port(), b.local_port());
    let a = a.start(
        &negotiated(b_port, AudioFormat::Pcmu),
        source("tone:440"),
        sink(&a_file),
        "a@localhost".into(),
    );
    let b = b.start(
        &negotiated(a_port, AudioFormat::Pcmu),
        source("tone:880"),
        sink(&b_file),
        "b@localhost".into(),
    );
    tokio::time::sleep(Duration::from_millis(2000)).await;
    let (a_stats, b_stats) = (a.stop().await, b.stop().await);

    for (file, heard, stats) in [(&a_file, 880, a_stats), (&b_file, 440, b_stats)] {
        let wav = recorded(file);
        assert_eq!(wav.sample_rate, 8000);
        let report = analyze(&wav.samples, 8000);
        assert_eq!(report.dominant_hz, heard, "{report:?}");
        assert!(report.active_ms >= 1500, "{report:?}");
        // About two seconds were recorded, whether or not anything arrived.
        assert!(
            (14_000..=18_000).contains(&wav.samples.len()),
            "{}",
            wav.samples.len()
        );
        assert!((85..=115).contains(&stats.sent), "{stats:?}");
        assert!(stats.received >= 80 && stats.lost.abs() <= 2, "{stats:?}");
    }
}

#[tokio::test]
async fn a_wav_file_plays_once_and_then_the_source_is_silent() {
    let (clip, heard) = (temp("clip.wav"), temp("heard.wav"));
    let mut samples = vec![0i16; 4000];
    Tone::new(1000, 8000, 8000).fill(&mut samples);
    std::fs::write(&clip, wav::write(8000, &samples)).unwrap();

    let a = MediaSession::bind(LOCAL).await.unwrap();
    let b = MediaSession::bind(LOCAL).await.unwrap();
    let (a_port, b_port) = (a.local_port(), b.local_port());
    let a = a.start(
        &negotiated(b_port, AudioFormat::Pcmu),
        source(&format!("file:{}", clip.display())),
        AudioSink::create(&AudioSinkSpec::Null).unwrap(),
        "a@localhost".into(),
    );
    let b = b.start(
        &negotiated(a_port, AudioFormat::Pcmu),
        source("null"),
        sink(&heard),
        "b@localhost".into(),
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    a.stop().await;
    b.stop().await;
    std::fs::remove_file(&clip).unwrap();

    let report = analyze(&recorded(&heard).samples, 8000);
    assert_eq!(report.dominant_hz, 1000, "{report:?}");
    // Half a second of sound, give or take a frame at each end; silence after.
    assert!((440..=520).contains(&report.active_ms), "{report:?}");
}

#[tokio::test]
async fn a_null_source_is_recorded_as_silence() {
    let heard = temp("silence.wav");
    let a = MediaSession::bind(LOCAL).await.unwrap();
    let b = MediaSession::bind(LOCAL).await.unwrap();
    let (a_port, b_port) = (a.local_port(), b.local_port());
    let a = a.start(
        &negotiated(b_port, AudioFormat::Pcmu),
        source("null"),
        AudioSink::create(&AudioSinkSpec::Null).unwrap(),
        "a@localhost".into(),
    );
    let b = b.start(
        &negotiated(a_port, AudioFormat::Pcmu),
        source("null"),
        sink(&heard),
        "b@localhost".into(),
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    a.stop().await;
    let stats = b.stop().await;
    assert!(stats.received >= 20, "{stats:?}");
    assert_eq!(analyze(&recorded(&heard).samples, 8000).active_ms, 0);
}

#[test]
fn sources_and_sinks_that_cannot_work_are_refused_when_opened() {
    // A missing file, a file that is not WAV, and a WAV at another sample rate.
    let missing = AudioSourceSpec::File(temp("missing.wav"));
    assert!(AudioSource::open(&missing).is_err());

    let text = temp("text.wav");
    std::fs::write(&text, b"not a wav file").unwrap();
    let error = AudioSource::open(&AudioSourceSpec::File(text.clone())).unwrap_err();
    assert!(error.to_string().contains("not a WAV file"), "{error}");
    std::fs::remove_file(&text).unwrap();

    let cd = temp("cd.wav");
    std::fs::write(&cd, wav::write(44_100, &[0; 100])).unwrap();
    let error = AudioSource::open(&AudioSourceSpec::File(cd.clone())).unwrap_err();
    assert!(error.to_string().contains("44100 Hz"), "{error}");
    assert!(error.to_string().contains("8000 Hz"), "{error}");
    std::fs::remove_file(&cd).unwrap();

    // A sink in a directory that does not exist.
    let nowhere = AudioSinkSpec::File(temp("no-such-dir").join("out.wav"));
    assert!(AudioSink::create(&nowhere).is_err());
}

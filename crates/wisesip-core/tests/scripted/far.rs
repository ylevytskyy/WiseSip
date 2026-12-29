//! A far end that does ICE with the client.

use super::{
    H264, OUR_PRINT, TAG, THEIR_PRINT, Way, audio_packet, client_key, dtls_lines, hello, pair_at,
    port_of, server_key,
};
use std::{net::SocketAddr, ops::Range, sync::Mutex, time::Duration};
use tokio::{net::UdpSocket, time::Instant};
use wisesip_ice::{
    Agent, AgentStep, Candidate, Config, Credentials, Kind, Remote, Role, TransactionId,
};
use wisesip_sdp::{AudioFormat, IceDescription, LocalAudio, answer_audio, parse};

pub const PASSWORD: &str = "the/far/ends/password+22";

/// The working address of the far end.
pub struct Far {
    pub rtp: UdpSocket,
    pub rtcp: UdpSocket,
    pub muxed: bool,
    /// When set, nothing gets through to it but from these.
    pub hears_only: Vec<SocketAddr>,
    /// `audio` or `video`.
    pub kind: &'static str,
    /// The keys come from a handshake with it.
    pub shake: Option<Shake>,
    /// Its ICE user name in [`Far::talk`], another for each stream.
    pub ufrag: &'static str,
    /// Then it takes no check and no answer to one, but talks on.
    pub deaf: Range<Duration>,
    /// Nothing gets through to its RTCP port, or from there.
    pub rtcp_blocked: bool,
    /// When the latest RTP came.
    pub last_media: Mutex<Option<std::time::Instant>>,
}

/// Which side of the DTLS handshake it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shake {
    Server,
    /// It says one hello, of handshake 5, as soon as it may, or before it hears anything.
    Client {
        early: bool,
    },
}

/// What came to the far end's working address.
#[derive(Debug, Default)]
pub struct Heard {
    pub rtp: u32,
    pub rtcp: u32,
    /// Media that came before our agent had a pair for its component.
    pub early: u32,
    /// What did not get through.
    pub blocked: u32,
    /// DTLS that came.
    pub hellos: u32,
    /// The handshake that gave the keys, and after how long.
    pub shaken: Option<(u8, Duration)>,
}

pub fn port(socket: &UdpSocket) -> u16 {
    socket.local_addr().unwrap().port()
}

impl Far {
    pub async fn new(muxed: bool) -> Far {
        Far::on(Way::Ipv4, muxed).await
    }

    /// One that is reached this way.
    pub async fn on(way: Way, muxed: bool) -> Far {
        let (rtp, rtcp) = pair_at(way.works()).await;
        Far {
            rtp,
            rtcp,
            muxed,
            hears_only: Vec::new(),
            kind: "audio",
            shake: None,
            ufrag: "farend",
            deaf: Duration::ZERO..Duration::ZERO,
            rtcp_blocked: false,
            last_media: Mutex::default(),
        }
    }

    pub async fn video(muxed: bool) -> Far {
        Far::video_on(Way::Ipv4, muxed).await
    }

    pub async fn video_on(way: Way, muxed: bool) -> Far {
        Far {
            kind: "video",
            ufrag: "farcam",
            ..Far::on(way, muxed).await
        }
    }

    /// The lines of [`Far::lines`] with a fingerprint, for its side of the handshake.
    pub fn dtls_lines(&self, ufrag: &str) -> Vec<String> {
        let mut lines = self.lines(ufrag, true);
        lines[0] = lines[0].replace("RTP/AVP", "UDP/TLS/RTP/SAVP");
        lines.retain(|line| line != "a=rtcp-mux");
        lines.extend(dtls_lines(self.setup(), THEIR_PRINT));
        lines
    }

    fn setup(&self) -> &'static str {
        match self.shake {
            Some(Shake::Client { .. }) => "active",
            _ => "passive",
        }
    }

    /// The media lines; `PORT` is the silent address. `with_default`: that one is a candidate.
    pub fn lines(&self, ufrag: &str, with_default: bool) -> Vec<String> {
        let at = self.rtp.local_addr().unwrap().ip();
        let mut lines = vec![
            match self.kind {
                "video" => "m=video PORT RTP/AVP 96".to_string(),
                _ => "m=audio PORT RTP/AVP 0".to_string(),
            },
            format!("a=ice-ufrag:{ufrag}"),
            format!("a=ice-pwd:{PASSWORD}"),
            "a=ice-options:ice2".to_string(),
            format!("a=candidate:2 1 UDP 1000 {at} {} typ host", port(&self.rtp)),
        ];
        if self.kind == "video" {
            lines.extend(H264.map(String::from));
        }
        if with_default {
            lines.push("a=candidate:1 1 UDP 2000 HOST PORT typ host".to_string());
        }
        if self.muxed {
            lines.push("a=rtcp-mux".to_string());
        } else {
            let rtcp = port(&self.rtcp);
            let family = if at.is_ipv4() { "IP4" } else { "IP6" };
            lines.push(format!("a=rtcp:{rtcp} IN {family} {at}"));
            lines.push(format!("a=candidate:2 2 UDP 999 {at} {rtcp} typ host"));
        }
        lines
    }

    /// Do ICE with the client, whose side is `client`, then the handshake if there is one, and send
    /// and receive media for `time`, under `key` or that of the handshake.
    pub async fn talk(
        &self,
        role: Role,
        client: IceDescription,
        mut key: Option<u8>,
        time: Duration,
    ) -> Heard {
        let candidate = |component: u8, socket: &UdpSocket| Candidate {
            foundation: "2".into(),
            component,
            priority: 1001 - u32::from(component),
            address: socket.local_addr().unwrap(),
            kind: Kind::Host,
            related: None,
        };
        let mut candidates = vec![candidate(1, &self.rtp)];
        if !self.muxed {
            candidates.push(candidate(2, &self.rtcp));
        }
        let mut id = 0u32;
        let config = Config {
            role,
            credentials: Credentials {
                ufrag: self.ufrag.into(),
                password: PASSWORD.into(),
            },
            tie_breaker: 1,
            candidates,
            transactions: Box::new(move || {
                id += 1;
                let mut bytes = [9; 12];
                bytes[..4].copy_from_slice(&id.to_be_bytes());
                TransactionId(bytes)
            }),
        };
        let client_at = client.candidates.iter().find(|c| c.component == 1);
        let client_at = client_at.map(|c| c.address);
        let remote = Remote {
            candidates: client
                .candidates
                .iter()
                .map(|c| Candidate {
                    foundation: c.foundation.clone(),
                    component: c.component,
                    priority: c.priority,
                    address: c.address,
                    kind: Kind::Host,
                    related: None,
                })
                .collect(),
            credentials: Credentials {
                ufrag: client.ufrag,
                password: client.password,
            },
            lite: false,
        };
        let now = std::time::Instant::now;
        let mut theirs = None;
        // Until a new handshake is over, media still comes under the keys of the last one.
        let mut before: Option<(u8, std::time::Instant)> = None;
        let mut agent = Agent::new(config, remote, now());
        let mut heard = Heard::default();
        let (mut one, mut two) = ([0u8; 2048], [0u8; 2048]);
        let (ours, reports) = (
            self.rtp.local_addr().unwrap(),
            self.rtcp.local_addr().unwrap(),
        );
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        let (start, mut sequence) = (Instant::now(), 0u16);
        let (end, mut said) = (start + time, false);
        while Instant::now() < end {
            // One hello, and no second: the answer to it must come all the same.
            if let Some(Shake::Client { early }) = self.shake
                && !said
                && let Some(to) = agent
                    .selected(1)
                    .map(|p| p.remote)
                    .or(client_at.filter(|_| early))
            {
                said = true;
                let hello = hello(b'C', 5, THEIR_PRINT);
                self.rtp.send_to(&hello, to).await.unwrap();
            }
            while let AgentStep::Send { from, to, datagram } = agent.poll(now()) {
                let socket = match from == ours {
                    true => &self.rtp,
                    false if self.rtcp_blocked => continue,
                    false => &self.rtcp,
                };
                socket.send_to(&datagram, to).await.unwrap();
            }
            let (packet, base, from) = tokio::select! {
                read = self.rtp.recv_from(&mut one) => {
                    let (n, from) = read.unwrap();
                    (&one[..n], ours, from)
                }
                read = self.rtcp.recv_from(&mut two) => {
                    let (n, from) = read.unwrap();
                    if self.rtcp_blocked {
                        continue;
                    }
                    (&two[..n], reports, from)
                }
                _ = tick.tick() => {
                    if let Some(pair) = agent.selected(1)
                        && (self.shake.is_none() || key.is_some())
                    {
                        sequence += 1;
                        let mut packet = audio_packet(sequence, key);
                        if self.kind == "video" {
                            packet[1] = 96;
                        }
                        self.rtp.send_to(&packet, pair.remote).await.unwrap();
                    }
                    continue;
                }
            };
            if !self.hears_only.is_empty() && !self.hears_only.contains(&from) {
                heard.blocked += 1;
                continue;
            }
            if packet[0] < 4 {
                if !self.deaf.contains(&start.elapsed()) {
                    agent.receive(base, from, packet, now());
                }
                continue;
            }
            let component = if base == ours { 1 } else { 2 };
            heard.early += u32::from(agent.selected(component).is_none());
            if packet[0] == 22 {
                heard.hellos += 1;
                let (n, side) = (packet[2], packet[1]);
                assert_eq!((base, &packet[3..]), (ours, &OUR_PRINT[..]));
                if side == b'C' {
                    let answer = hello(b'S', n, THEIR_PRINT);
                    self.rtp.send_to(&answer, from).await.unwrap();
                }
                let keys = [client_key(n), server_key(n)];
                let [our_key, their_key] = match side {
                    b'C' => [keys[1], keys[0]],
                    _ => keys,
                };
                if theirs != Some(their_key) {
                    before = theirs.map(|key| (key, now() + Duration::from_millis(500)));
                }
                (key, theirs) = (Some(our_key), Some(their_key));
                heard.shaken.get_or_insert((n, start.elapsed()));
                continue;
            }
            if self.shake.is_some() {
                let tag = theirs.expect("media before the keys");
                let has = |tag| packet[packet.len() - TAG..] == [tag; TAG];
                if !before.is_some_and(|(key, until)| has(key) && now() < until) {
                    assert_eq!(packet[packet.len() - TAG..], [tag; TAG]);
                    before = None;
                }
            }
            if (200..=204).contains(&packet[1]) {
                heard.rtcp += 1;
                assert_eq!(base, if self.muxed { ours } else { reports });
            } else {
                heard.rtp += 1;
                *self.last_media.lock().unwrap() = Some(now());
                assert_eq!(base, ours);
            }
        }
        heard
    }
}

/// The ICE part of the audio, in a description of the client.
pub fn ice_in(description: &[u8]) -> IceDescription {
    ice_of(description, "audio")
}

/// The ICE part of its line of this `kind`.
pub fn ice_of(description: &[u8], kind: &str) -> IceDescription {
    let anyone = LocalAudio {
        address: "127.0.0.1".parse().unwrap(),
        port: 9,
        session_id: 1,
        formats: vec![AudioFormat::Pcmu],
        crypto: None,
        ice: Some(IceDescription {
            ufrag: "none".into(),
            password: PASSWORD.into(),
            candidates: Vec::new(),
            lite: false,
        }),
    };
    let text = String::from_utf8(description.to_vec()).unwrap();
    let text = text.replace("UDP/TLS/", "").replace("RTP/SAVP", "RTP/AVP");
    let (session, media) = text.split_at(text.find("m=").unwrap());
    let mut media = media.split_inclusive("\r\n").collect::<Vec<_>>();
    let start = media
        .iter()
        .position(|l| l.starts_with(&format!("m={kind} ")));
    media.drain(..start.unwrap_or_else(|| panic!("no {kind} in {text}")));
    let next = media.iter().skip(1).position(|l| l.starts_with("m="));
    media.truncate(next.map_or(media.len(), |at| at + 1));
    let line = media
        .concat()
        .replace("m=video", "m=audio")
        .replace(" 96\r\n", " 0\r\n");
    let text = format!("{session}{line}");
    let agreed = answer_audio(&parse(text.as_bytes()).unwrap(), &anyone)
        .unwrap()
        .1;
    agreed.ice.unwrap_or_else(|| panic!("no ICE in {text}"))
}

/// `description` says of its line of this `kind` what RFC 8839 (section 4.4) wants once the pairs are
/// chosen: the user name and password of `first`, and only our side of the pair for RTP, which is the
/// address of the line too. In an offer of the controlling side also where it sends to, `remote`.
pub fn says_the_pair(
    description: &[u8],
    kind: &str,
    first: &IceDescription,
    remote: Option<&UdpSocket>,
) {
    let ours = first.candidates[0].address;
    says_the_pair_of(ours, description, kind, first, remote);
}

/// The same when our side of the pair is `local`.
pub fn says_the_pair_of(
    local: SocketAddr,
    description: &[u8],
    kind: &str,
    first: &IceDescription,
    remote: Option<&UdpSocket>,
) {
    let text = String::from_utf8(description.to_vec()).unwrap();
    let ours = ice_of(description, kind);
    let credentials = |ice: &IceDescription| (ice.ufrag.clone(), ice.password.clone());
    assert_eq!(credentials(&ours), credentials(first));
    let named = ours.candidates.iter().map(|c| (c.component, c.address));
    let named: Vec<_> = named.collect();
    assert_eq!(named, [(1, local)], "{text}");
    assert_eq!(port_of(&text, kind), local.port(), "{text}");
    let line = &text[text.find(&format!("m={kind}")).unwrap()..];
    let line = line[2..].find("m=").map_or(line, |end| &line[..end + 2]);
    let says = line.lines().find(|line| line.starts_with("a=remote-cand"));
    let to = remote.map(|far| far.local_addr().unwrap());
    let to = to.map(|far| format!("a=remote-candidates:1 {} {}", far.ip(), far.port()));
    assert_eq!(says, to.as_deref(), "{text}");
}

/// Each stream of these lines only receives.
pub fn hold(lines: &mut Vec<String>) {
    let of_one = |line: String| {
        let held = line.starts_with("m=").then(|| "a=recvonly".to_string());
        std::iter::once(line).chain(held)
    };
    *lines = std::mem::take(lines).into_iter().flat_map(of_one).collect();
}

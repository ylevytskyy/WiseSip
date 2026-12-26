//! A far end that does ICE with the client.

use super::{audio_packet, pair};
use std::{net::SocketAddr, time::Duration};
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
}

/// What came to the far end's working address.
#[derive(Debug, Default)]
pub struct Heard {
    pub rtp: u32,
    pub rtcp: u32,
    /// Media that came before our agent had its pairs.
    pub early: u32,
    /// What did not get through.
    pub blocked: u32,
}

pub fn port(socket: &UdpSocket) -> u16 {
    socket.local_addr().unwrap().port()
}

impl Far {
    pub async fn new(muxed: bool) -> Far {
        let (rtp, rtcp) = pair().await;
        Far {
            rtp,
            rtcp,
            muxed,
            hears_only: Vec::new(),
        }
    }

    /// The media lines; `PORT` is the silent address. `with_default`: that one is a candidate.
    pub fn lines(&self, ufrag: &str, with_default: bool) -> Vec<String> {
        let mut lines = vec![
            "m=audio PORT RTP/AVP 0".to_string(),
            format!("a=ice-ufrag:{ufrag}"),
            format!("a=ice-pwd:{PASSWORD}"),
            "a=ice-options:ice2".to_string(),
            format!(
                "a=candidate:2 1 UDP 1000 127.0.0.1 {} typ host",
                port(&self.rtp)
            ),
        ];
        if with_default {
            lines.push("a=candidate:1 1 UDP 2000 127.0.0.1 PORT typ host".to_string());
        }
        if self.muxed {
            lines.push("a=rtcp-mux".to_string());
        } else {
            let rtcp = port(&self.rtcp);
            lines.push(format!("a=rtcp:{rtcp}"));
            lines.push(format!("a=candidate:2 2 UDP 999 127.0.0.1 {rtcp} typ host"));
        }
        lines
    }

    /// Do ICE with the client, whose side is `client`, and then send and receive audio for `time`.
    pub async fn talk(
        &self,
        role: Role,
        client: IceDescription,
        key: Option<u8>,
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
                ufrag: "farend".into(),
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
        let mut agent = Agent::new(config, remote, now());
        let mut heard = Heard::default();
        let (mut one, mut two) = ([0u8; 2048], [0u8; 2048]);
        let (ours, reports) = (
            self.rtp.local_addr().unwrap(),
            self.rtcp.local_addr().unwrap(),
        );
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        let (end, mut sequence) = (Instant::now() + time, 0u16);
        while Instant::now() < end {
            while let AgentStep::Send { from, to, datagram } = agent.poll(now()) {
                let socket = if from == ours { &self.rtp } else { &self.rtcp };
                socket.send_to(&datagram, to).await.unwrap();
            }
            let connected =
                agent.selected(1).is_some() && (self.muxed || agent.selected(2).is_some());
            let (packet, base, from) = tokio::select! {
                read = self.rtp.recv_from(&mut one) => {
                    let (n, from) = read.unwrap();
                    (&one[..n], ours, from)
                }
                read = self.rtcp.recv_from(&mut two) => {
                    let (n, from) = read.unwrap();
                    (&two[..n], reports, from)
                }
                _ = tick.tick() => {
                    if let Some(pair) = agent.selected(1) {
                        sequence += 1;
                        let packet = audio_packet(sequence, key);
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
                agent.receive(base, from, packet, now());
                continue;
            }
            heard.early += u32::from(!connected);
            if (200..=204).contains(&packet[1]) {
                heard.rtcp += 1;
                assert_eq!(base, if self.muxed { ours } else { reports });
            } else {
                heard.rtp += 1;
                assert_eq!(base, ours);
            }
        }
        heard
    }
}

/// The ICE part of a description of the client.
pub fn ice_in(description: &[u8]) -> IceDescription {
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
    let text = text.replace("RTP/SAVP", "RTP/AVP");
    let agreed = answer_audio(&parse(text.as_bytes()).unwrap(), &anyone)
        .unwrap()
        .1;
    agreed.ice.unwrap_or_else(|| panic!("no ICE in {text}"))
}

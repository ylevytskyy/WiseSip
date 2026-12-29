//! Video offer/answer (RFC 3264) for H.264 in packetization mode 1 (RFC 6184), beside audio.

use crate::crypto::{
    AgreedKeys, InlineKey, KeyLines, LocalDtls, OurKeys, accept_keys, answer_keys,
    asks_for_encryption, has_mux, remove_keys,
};
use crate::ice::{self, IceDescription};
use crate::negotiate::{
    LocalAudio, NegotiateError, Negotiated, accept_answer, answer_audio_at, answer_direction,
    audio_offer, is_known_profile, is_live_audio, offered_profile, remote_of, set_version,
};
use crate::session::{Attribute, Connection, Direction, Media, MediaKind, SessionDescription};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

const CLOCK_RATE: u32 = 90_000;

/// The payload type we offer H.264 on.
const OFFERED_PAYLOAD_TYPE: u8 = 96;
/// Our profile and level: Constrained Baseline, level 3.0.
const PROFILE_LEVEL_ID: &str = "42C01E";

/// Our side of the video stream: where we receive. The address is the audio's, or one of its `ice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalVideo {
    pub port: u16,
    /// The key we encrypt this stream with, never the audio's. There is video only when both
    /// streams have a key or neither has, and it is encrypted only when the audio is. For DTLS the
    /// audio's side of it counts.
    pub crypto: Option<InlineKey>,
    /// Our side of ICE for this stream, as [`LocalAudio::ice`] is the audio's. Each has its own.
    pub ice: Option<IceDescription>,
}

impl LocalVideo {
    /// Where a far end without ICE, `at` this address if that is known, sends this stream.
    fn receives_at(&self, audio: &LocalAudio, at: Option<IpAddr>) -> SocketAddr {
        let named = self.ice.as_ref().and_then(|ice| ice::named(ice, 1, at));
        named.unwrap_or_else(|| SocketAddr::new(audio.address, self.port))
    }
}

/// Our offer: the audio stream of [`crate::audio_offer`], then one H.264 video stream, both
/// encrypted or both plain. A key for one of them only leaves the video out.
pub fn call_offer(local: &LocalAudio, video: &LocalVideo) -> SessionDescription {
    if local.crypto.is_some() != video.crypto.is_some() {
        return audio_offer(local);
    }
    let mut offer = audio_offer(local);
    let dtls = local.crypto.as_ref().and_then(|c| c.dtls.as_ref());
    let ours = video.receives_at(local, None);
    let mut line = video_line(
        ours,
        &offer,
        OFFERED_PAYLOAD_TYPE,
        Direction::SendRecv,
        offered_profile(local),
        video
            .crypto
            .as_ref()
            .map(|key| KeyLines::offered(key, dtls))
            .as_ref(),
    );
    if let Some(ice) = &video.ice {
        ice::offer(&mut line, ice);
    }
    offer.media.push(line);
    offer
}

/// Say in `description`, ours, that we receive at `audio` and `video` now, each at the address that
/// suits a far end `far`, if that is known. A line with ICE gets their part of it, and one without
/// stays so. Nothing else changes: the formats, directions, keys and the name of the session.
pub fn move_to(
    description: &mut SessionDescription,
    audio: &LocalAudio,
    video: Option<&LocalVideo>,
    far: [Option<IpAddr>; 2],
) {
    let session = audio.receives_at(far[0]);
    let sound = description.media.iter().position(is_live_audio);
    description.connection = Some(Connection::new(session.ip()));
    for (index, line) in description.media.iter_mut().enumerate() {
        let (ours, part, at) = match (&line.kind, video) {
            _ if Some(index) == sound => (session, &audio.ice, far[0]),
            (MediaKind::Video, Some(video)) if line.port != 0 => {
                (video.receives_at(audio, far[1]), &video.ice, far[1])
            }
            _ => continue,
        };
        line.port = ours.port();
        line.connection = (ours.ip() != session.ip()).then(|| Connection::new(ours.ip()));
        ice::move_to(line, part.as_ref(), at);
    }
}

/// Our video line in `session`, which has the audio's address.
fn video_line(
    ours: SocketAddr,
    session: &SessionDescription,
    payload_type: u8,
    direction: Direction,
    profile: &str,
    keys: Option<&KeyLines>,
) -> Media {
    let attribute = |name: &str, value: Option<String>| Attribute {
        name: name.to_string(),
        value,
    };
    let address = Some(Connection::new(ours.ip()));
    let mut media = Media {
        kind: MediaKind::Video,
        port: ours.port(),
        protocol: profile.to_string(),
        formats: vec![payload_type.to_string()],
        connection: address.filter(|ours| session.connection.as_ref() != Some(ours)),
        attributes: vec![
            attribute("rtpmap", Some(format!("{payload_type} H264/90000"))),
            attribute(
                "fmtp",
                Some(format!(
                    "{payload_type} profile-level-id={PROFILE_LEVEL_ID};packetization-mode=1"
                )),
            ),
            attribute(direction.as_str(), None),
        ],
    };
    media
        .attributes
        .extend(keys.map(KeyLines::attributes).unwrap_or_default());
    media
}

/// The agreed video stream, from our side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoNegotiated {
    /// The payload type number both sides use for H.264.
    pub payload_type: u8,
    /// Where the peer receives RTP.
    pub remote: SocketAddr,
    /// `SendOnly` means we send and do not expect to receive.
    pub direction: Direction,
    /// The RFC 6184 packetization mode; always 1, the only one we accept.
    pub packetization_mode: u8,
    /// The keys of an encrypted stream; `None` means plain RTP was agreed.
    pub crypto: Option<AgreedKeys>,
    /// RTCP goes over the port of RTP too (RFC 5761), as it always does with DTLS.
    pub rtcp_mux: bool,
    /// The far end's side of ICE for this stream, when both have it.
    pub ice: Option<IceDescription>,
}

/// The agreed streams: audio, and video unless it was declined or is unusable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallNegotiated {
    pub audio: Negotiated,
    pub video: Option<VideoNegotiated>,
}

/// Answer `offer` as [`crate::answer_audio`] does, and also accept its first video line that
/// carries H.264 we can use, on the payload type the offerer chose. Without `video`, or
/// without a usable video line, every video line is declined with port 0 and the result is
/// audio only.
pub fn answer_call(
    offer: &SessionDescription,
    local: &LocalAudio,
    video: Option<&LocalVideo>,
) -> Result<(SessionDescription, CallNegotiated), NegotiateError> {
    answer_at(offer, local, video, Direction::SendRecv)
}

/// [`answer_call`] limited by our own direction on every accepted line, and versioned against
/// the last description we sent, as [`crate::answer_audio_limited`] does.
pub fn answer_call_limited(
    offer: &SessionDescription,
    local: &LocalAudio,
    video: Option<&LocalVideo>,
    local_direction: Direction,
    last_sent: Option<&SessionDescription>,
) -> Result<(SessionDescription, CallNegotiated), NegotiateError> {
    let (mut answer, negotiated) = answer_at(offer, local, video, local_direction)?;
    set_version(&mut answer, last_sent);
    Ok((answer, negotiated))
}

fn answer_at(
    offer: &SessionDescription,
    local: &LocalAudio,
    video: Option<&LocalVideo>,
    local_direction: Direction,
) -> Result<(SessionDescription, CallNegotiated), NegotiateError> {
    let (mut answer, audio) = answer_audio_at(offer, local, local_direction)?;
    // Both streams are encrypted or neither is (see `call_offer`).
    let video = video.filter(|video| video.crypto.is_some() == local.crypto.is_some());
    let accepted = video.and_then(|local_video| {
        offer.media.iter().enumerate().find_map(|(index, media)| {
            // As the audio is, encrypted or plain, and never the other.
            let ours = local_video
                .crypto
                .as_ref()
                .filter(|_| audio.crypto.is_some())
                .map(|key| OurKeys {
                    key,
                    dtls: local
                        .crypto
                        .as_ref()
                        .and_then(|c| c.dtls)
                        .map(LocalDtls::for_video),
                    optional: false,
                });
            let (payload_type, remote) = usable_video(offer, media)?;
            let (keys, crypto) = answer_keys(offer, media, ours)?.unzip();
            Some((
                index,
                local_video,
                media,
                payload_type,
                remote,
                keys,
                crypto,
            ))
        })
    });
    let Some((index, local_video, media, payload_type, remote, keys, crypto)) = accepted else {
        return Ok((answer, CallNegotiated { audio, video: None }));
    };
    let direction = answer_direction(offer.direction(media), local_direction);
    let mut line = video_line(
        local_video.receives_at(local, Some(remote.ip())),
        &answer,
        payload_type,
        direction,
        &media.protocol,
        keys.as_ref(),
    );
    let ours = local_video.ice.as_ref();
    let ice = ours.and_then(|ours| ice::answer(offer, media, &mut line, ours));
    let rtcp_mux = has_mux(&line);
    answer.media[index] = line;
    Ok((
        answer,
        CallNegotiated {
            audio,
            video: Some(VideoNegotiated {
                payload_type,
                remote,
                direction,
                packetization_mode: 1,
                crypto,
                rtcp_mux,
                ice,
            }),
        },
    ))
}

/// Read the answer to an offer made with [`call_offer`]. Video that the answer declines, omits
/// or describes in a way we cannot use gives an audio-only result; audio errors as in
/// [`crate::accept_answer`].
pub fn accept_call_answer(
    offer: &SessionDescription,
    answer: &SessionDescription,
) -> Result<CallNegotiated, NegotiateError> {
    let audio = accept_answer(offer, answer)?;
    // The answer has one media line for each of the offer's, in the same order.
    let video = offer
        .media
        .iter()
        .position(|m| m.kind == MediaKind::Video && m.port != 0)
        .and_then(|index| {
            let media = answer.media.get(index)?;
            let offered_line = &offer.media[index];
            let (payload_type, remote) = usable_video(answer, media)?;
            let crypto = accept_keys(offered_line, answer, media)?;
            if crypto.is_some() != audio.crypto.is_some() {
                return None;
            }
            let offered = offered_line
                .formats
                .iter()
                .any(|f| f.parse() == Ok(payload_type));
            let rtcp_mux = has_mux(offered_line) && has_mux(media);
            offered.then(|| VideoNegotiated {
                payload_type,
                remote,
                direction: answer.direction(media).reversed(),
                packetization_mode: 1,
                crypto,
                rtcp_mux,
                ice: ice::accept(offered_line, answer, media, rtcp_mux),
            })
        });
    Ok(CallNegotiated { audio, video })
}

/// `offer`, our offer, reduced to the session that `agreed` settled (RFC 3264 section 8: a
/// re-offer keeps every media line of the session). The audio line the answer took keeps only
/// the payload types that were agreed: the audio format and the events type, if there is one.
/// The video line keeps only the agreed type, or is declined with port 0 when the answer
/// declined it. A line keeps `a=rtcp-mux` and ICE if that was agreed for it. Every other line is
/// declined. The origin is the offer's.
pub fn agreed_offer(offer: &SessionDescription, agreed: &CallNegotiated) -> SessionDescription {
    let audio = offer.media.iter().position(is_live_audio);
    let video = offer
        .media
        .iter()
        .position(|m| m.kind == MediaKind::Video && m.port != 0);
    let mut session = offer.clone();
    for (index, media) in session.media.iter_mut().enumerate() {
        let keep: Option<(Vec<u8>, bool, bool)> = if Some(index) == audio {
            let mut keep = vec![agreed.audio.payload_type];
            keep.extend(agreed.audio.event_payload_type);
            Some((keep, agreed.audio.rtcp_mux, agreed.audio.ice.is_some()))
        } else if Some(index) == video {
            agreed
                .video
                .as_ref()
                .map(|v| (vec![v.payload_type], v.rtcp_mux, v.ice.is_some()))
        } else {
            None
        };
        match keep {
            Some((keep, rtcp_mux, has_ice)) => {
                if !has_ice {
                    ice::remove(media, rtcp_mux);
                } else if rtcp_mux {
                    ice::remove_rtcp(media);
                }
                keep_payload_types(media, &keep);
                // A session that is plain has no use for the key that was offered.
                if agreed.audio.crypto.is_none() {
                    remove_keys(media);
                }
                if !rtcp_mux {
                    media.attributes.retain(|a| a.name != "rtcp-mux");
                }
            }
            // RFC 3264 section 6: a declined stream keeps its place, with port 0.
            None => {
                media.port = 0;
                media.connection = None;
                media.attributes.clear();
            }
        }
    }
    session
}

/// Drop from `media` every payload type but `keep`, with its `rtpmap` and `fmtp` lines.
fn keep_payload_types(media: &mut Media, keep: &[u8]) {
    media
        .formats
        .retain(|f| f.parse::<u8>().is_ok_and(|pt| keep.contains(&pt)));
    media.attributes.retain(|a| {
        let per_type = matches!(a.name.as_str(), "rtpmap" | "fmtp");
        let type_of = a
            .value
            .as_deref()
            .and_then(|v| v.split_whitespace().next())
            .and_then(|pt| pt.parse::<u8>().ok());
        !per_type || type_of.is_some_and(|pt| keep.contains(&pt))
    });
}

/// Whether `offer` has an encrypted video line that `local` and `video`, our side, could take but
/// for its keys: none is of a kind we use.
pub fn has_unusable_video_keys(
    offer: &SessionDescription,
    local: &LocalAudio,
    video: &LocalVideo,
) -> bool {
    let (Some(audio), Some(key)) = (&local.crypto, &video.crypto) else {
        return false;
    };
    let ours = OurKeys {
        key,
        dtls: audio.dtls.map(LocalDtls::for_video),
        optional: false,
    };
    offer.media.iter().any(|media| {
        asks_for_encryption(offer, media, audio.dtls.is_some())
            && usable_video(offer, media).is_some()
            && answer_keys(offer, media, Some(ours)).is_none()
    })
}

/// The first payload type of a live video line that carries H.264 we can use, and where the peer
/// receives it, whether it is encrypted or not.
fn usable_video(session: &SessionDescription, media: &Media) -> Option<(u8, SocketAddr)> {
    if media.kind != MediaKind::Video || media.port == 0 || !is_known_profile(media) {
        return None;
    }
    let payload_type = h264_payload_types(media).next()?;
    Some((payload_type, remote_of(session, media).ok()?))
}

/// The payload types of `media` that are H.264 at 90 kHz in packetization mode 1 and in the
/// Baseline profile, in listed order.
///
/// A type without an `fmtp` line is mode 0 by RFC 6184, so it is not usable; neither is a
/// mode we do not implement, nor a profile other than Baseline (profile_idc 0x42; the
/// constraint flags and the level may differ, as the level is each side's own).
fn h264_payload_types(media: &Media) -> impl Iterator<Item = u8> + '_ {
    // Read once, as in `negotiate::formats_of`: the first line for a payload type counts.
    let mut h264: HashMap<u8, bool> = HashMap::new();
    for map in media.rtpmaps() {
        h264.entry(map.payload_type).or_insert_with(|| {
            map.encoding.eq_ignore_ascii_case("H264") && map.clock_rate == CLOCK_RATE
        });
    }
    let mut fmtps: HashMap<u8, &str> = HashMap::new();
    for attribute in media.attributes.iter().filter(|a| a.name == "fmtp") {
        let parsed = attribute.value.as_deref().and_then(|v| v.split_once(' '));
        if let Some((pt, params)) = parsed
            && let Ok(pt) = pt.parse::<u8>()
        {
            fmtps.entry(pt).or_insert(params);
        }
    }
    media.formats.iter().filter_map(move |f| {
        let payload_type: u8 = f.parse().ok()?;
        h264.get(&payload_type)?.then_some(())?;
        fmtp_usable(fmtps.get(&payload_type)?).then_some(payload_type)
    })
}

fn fmtp_usable(params: &str) -> bool {
    let param = |name: &str| {
        params.split(';').find_map(|p| {
            let (key, value) = p.split_once('=')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
        })
    };
    let baseline = match param("profile-level-id") {
        // RFC 6184: absent means 42000A, Baseline.
        None => true,
        Some(id) => {
            id.len() == 6
                && id.bytes().all(|b| b.is_ascii_hexdigit())
                && id[..2].eq_ignore_ascii_case("42")
        }
    };
    baseline && param("packetization-mode") == Some("1")
}

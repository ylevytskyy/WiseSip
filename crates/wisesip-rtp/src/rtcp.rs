//! RTCP packets (RFC 3550 section 6): sender and receiver reports, SDES with a CNAME, BYE.

const SR: u8 = 200;
const RR: u8 = 201;
const SDES: u8 = 202;
const BYE: u8 = 203;
const PSFB: u8 = 206;
/// Payload-specific feedback formats (RFC 4585 section 6.3.1, RFC 5104 section 4.3.1).
const FMT_PLI: u8 = 1;
const FMT_FIR: u8 = 4;
/// The SDES item type of a canonical name.
const CNAME: u8 = 1;
const BLOCK: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RtcpError {
    #[error("the datagram is shorter than an RTCP header")]
    TooShort,
    #[error("RTCP version {0}, expected 2")]
    BadVersion(u8),
    #[error("a length field does not fit the datagram")]
    BadLength,
    #[error("a count field announces more than the packet holds")]
    BadCount,
}

/// One packet of a compound RTCP datagram.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RtcpPacket {
    SenderReport {
        ssrc: u32,
        /// The 64-bit NTP timestamp: seconds since 1900 in the high half, fraction in the low.
        ntp: u64,
        rtp_timestamp: u32,
        packets: u32,
        octets: u32,
        reports: Vec<ReportBlock>,
    },
    ReceiverReport {
        ssrc: u32,
        reports: Vec<ReportBlock>,
    },
    /// One source's canonical name. Other SDES items are not kept.
    Sdes {
        ssrc: u32,
        cname: String,
    },
    Bye {
        ssrcs: Vec<u32>,
    },
    /// Picture loss indication: the receiver asks for a new decodable picture.
    PictureLossIndication {
        sender_ssrc: u32,
        media_ssrc: u32,
    },
    /// Full intra request: one entry of a FIR packet. A packet with several entries parses
    /// to one variant per entry, and each is written as its own packet.
    FullIntraRequest {
        sender_ssrc: u32,
        /// The media source field of the common header (0 in practice).
        media_ssrc: u32,
        /// The source asked to send an intra picture.
        entry_ssrc: u32,
        /// The request's sequence number; a repeat of a request keeps it.
        sequence: u8,
    },
    /// A packet type we do not interpret (APP, other feedback, extended reports).
    Other {
        packet_type: u8,
    },
}

/// How one source is being received (section 6.4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportBlock {
    pub ssrc: u32,
    /// Lost fraction since the previous report, in 1/256.
    pub fraction_lost: u8,
    /// Packets lost since the start; 24 bits on the wire, negative when duplicates arrived.
    pub cumulative_lost: i32,
    /// Sequence number cycles in the high 16 bits, highest sequence number in the low 16.
    pub highest_sequence: u32,
    /// Interarrival jitter in timestamp units.
    pub jitter: u32,
    /// The middle 32 bits of the NTP timestamp of the last sender report received, or 0.
    pub last_sr: u32,
    /// Time since that report, in 1/65536 s, or 0.
    pub delay_since_last_sr: u32,
}

fn be32(bytes: &[u8]) -> u32 {
    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn read_blocks(bytes: &[u8], count: usize) -> Result<Vec<ReportBlock>, RtcpError> {
    let blocks = bytes.get(..count * BLOCK).ok_or(RtcpError::BadCount)?;
    Ok(blocks
        .as_chunks::<BLOCK>()
        .0
        .iter()
        .map(|b| {
            // Sign-extend the 24-bit count.
            let lost = i32::from_be_bytes([b[5], b[5], b[6], b[7]]) << 8 >> 8;
            ReportBlock {
                ssrc: be32(&b[0..4]),
                fraction_lost: b[4],
                cumulative_lost: lost,
                highest_sequence: be32(&b[8..12]),
                jitter: be32(&b[12..16]),
                last_sr: be32(&b[16..20]),
                delay_since_last_sr: be32(&b[20..24]),
            }
        })
        .collect())
}

/// Every source with a CNAME in one SDES packet body.
fn read_sdes(mut body: &[u8], chunks: usize, out: &mut Vec<RtcpPacket>) -> Result<(), RtcpError> {
    for _ in 0..chunks {
        let ssrc = be32(body.get(..4).ok_or(RtcpError::BadCount)?);
        let mut at = 4;
        loop {
            // Items end with a zero byte; the chunk is then padded to a word boundary.
            let kind = *body.get(at).ok_or(RtcpError::BadLength)?;
            if kind == 0 {
                at = (at + 4) & !3;
                break;
            }
            let len = usize::from(*body.get(at + 1).ok_or(RtcpError::BadLength)?);
            let text = body.get(at + 2..at + 2 + len).ok_or(RtcpError::BadLength)?;
            if kind == CNAME {
                out.push(RtcpPacket::Sdes {
                    ssrc,
                    cname: String::from_utf8_lossy(text).into_owned(),
                });
            }
            at += 2 + len;
        }
        body = body.get(at..).ok_or(RtcpError::BadLength)?;
    }
    Ok(())
}

/// Read a compound RTCP datagram: one packet after another until the end.
pub fn parse_rtcp(mut bytes: &[u8]) -> Result<Vec<RtcpPacket>, RtcpError> {
    if bytes.len() < 4 {
        return Err(RtcpError::TooShort);
    }
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let head = bytes.get(..4).ok_or(RtcpError::BadLength)?;
        let version = head[0] >> 6;
        if version != 2 {
            return Err(RtcpError::BadVersion(version));
        }
        let padded = head[0] & 0x20 != 0;
        let count = usize::from(head[0] & 0x1f);
        let packet_type = head[1];
        // The length counts 32-bit words, not including the header word.
        let len = (usize::from(u16::from_be_bytes([head[2], head[3]])) + 1) * 4;
        let packet = bytes.get(..len).ok_or(RtcpError::BadLength)?;
        bytes = &bytes[len..];
        let mut body = &packet[4..];
        if padded {
            let pad = usize::from(*body.last().ok_or(RtcpError::BadLength)?);
            if pad == 0 || pad > body.len() {
                return Err(RtcpError::BadLength);
            }
            body = &body[..body.len() - pad];
        }
        match packet_type {
            SR => {
                let fixed = body.get(..24).ok_or(RtcpError::BadLength)?;
                out.push(RtcpPacket::SenderReport {
                    ssrc: be32(&fixed[0..4]),
                    ntp: u64::from(be32(&fixed[4..8])) << 32 | u64::from(be32(&fixed[8..12])),
                    rtp_timestamp: be32(&fixed[12..16]),
                    packets: be32(&fixed[16..20]),
                    octets: be32(&fixed[20..24]),
                    reports: read_blocks(&body[24..], count)?,
                });
            }
            RR => {
                let ssrc = be32(body.get(..4).ok_or(RtcpError::BadLength)?);
                out.push(RtcpPacket::ReceiverReport {
                    ssrc,
                    reports: read_blocks(&body[4..], count)?,
                });
            }
            SDES => read_sdes(body, count, &mut out)?,
            BYE => {
                let ssrcs = body.get(..count * 4).ok_or(RtcpError::BadCount)?;
                out.push(RtcpPacket::Bye {
                    ssrcs: ssrcs
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| u32::from_be_bytes(*c))
                        .collect(),
                });
            }
            PSFB if count == usize::from(FMT_PLI) => {
                if body.len() != 8 {
                    return Err(RtcpError::BadLength);
                }
                out.push(RtcpPacket::PictureLossIndication {
                    sender_ssrc: be32(&body[0..4]),
                    media_ssrc: be32(&body[4..8]),
                });
            }
            PSFB if count == usize::from(FMT_FIR) => {
                // Two SSRCs, then entries of 8 bytes: SSRC, sequence number, 3 reserved.
                if body.len() < 16 || body.len() % 8 != 0 {
                    return Err(RtcpError::BadLength);
                }
                for entry in body[8..].as_chunks::<8>().0 {
                    out.push(RtcpPacket::FullIntraRequest {
                        sender_ssrc: be32(&body[0..4]),
                        media_ssrc: be32(&body[4..8]),
                        entry_ssrc: be32(&entry[0..4]),
                        sequence: entry[4],
                    });
                }
            }
            other => out.push(RtcpPacket::Other { packet_type: other }),
        }
    }
    Ok(out)
}

fn write_blocks(out: &mut Vec<u8>, reports: &[ReportBlock]) {
    for r in reports {
        out.extend_from_slice(&r.ssrc.to_be_bytes());
        out.push(r.fraction_lost);
        out.extend_from_slice(&r.cumulative_lost.to_be_bytes()[1..]);
        out.extend_from_slice(&r.highest_sequence.to_be_bytes());
        out.extend_from_slice(&r.jitter.to_be_bytes());
        out.extend_from_slice(&r.last_sr.to_be_bytes());
        out.extend_from_slice(&r.delay_since_last_sr.to_be_bytes());
    }
}

/// Build a compound datagram. At most 31 report blocks or sources fit one packet; more are
/// left out. `Other` packets are not written.
pub fn write_rtcp(packets: &[RtcpPacket]) -> Vec<u8> {
    let mut out = Vec::new();
    for packet in packets {
        let start = out.len();
        // The header word; count and length are filled in below.
        let (packet_type, count) = match packet {
            RtcpPacket::SenderReport {
                ssrc,
                ntp,
                rtp_timestamp,
                packets,
                octets,
                reports,
            } => {
                let reports = &reports[..reports.len().min(31)];
                out.extend_from_slice(&[0; 4]);
                out.extend_from_slice(&ssrc.to_be_bytes());
                out.extend_from_slice(&ntp.to_be_bytes());
                out.extend_from_slice(&rtp_timestamp.to_be_bytes());
                out.extend_from_slice(&packets.to_be_bytes());
                out.extend_from_slice(&octets.to_be_bytes());
                write_blocks(&mut out, reports);
                (SR, reports.len())
            }
            RtcpPacket::ReceiverReport { ssrc, reports } => {
                let reports = &reports[..reports.len().min(31)];
                out.extend_from_slice(&[0; 4]);
                out.extend_from_slice(&ssrc.to_be_bytes());
                write_blocks(&mut out, reports);
                (RR, reports.len())
            }
            RtcpPacket::Sdes { ssrc, cname } => {
                let text = &cname.as_bytes()[..cname.len().min(255)];
                out.extend_from_slice(&[0; 4]);
                out.extend_from_slice(&ssrc.to_be_bytes());
                out.push(CNAME);
                out.push(text.len() as u8);
                out.extend_from_slice(text);
                // The end marker, then padding to a word boundary.
                out.push(0);
                while (out.len() - start) % 4 != 0 {
                    out.push(0);
                }
                (SDES, 1)
            }
            RtcpPacket::Bye { ssrcs } => {
                let ssrcs = &ssrcs[..ssrcs.len().min(31)];
                out.extend_from_slice(&[0; 4]);
                for ssrc in ssrcs {
                    out.extend_from_slice(&ssrc.to_be_bytes());
                }
                (BYE, ssrcs.len())
            }
            RtcpPacket::PictureLossIndication {
                sender_ssrc,
                media_ssrc,
            } => {
                out.extend_from_slice(&[0; 4]);
                out.extend_from_slice(&sender_ssrc.to_be_bytes());
                out.extend_from_slice(&media_ssrc.to_be_bytes());
                (PSFB, usize::from(FMT_PLI))
            }
            RtcpPacket::FullIntraRequest {
                sender_ssrc,
                media_ssrc,
                entry_ssrc,
                sequence,
            } => {
                out.extend_from_slice(&[0; 4]);
                out.extend_from_slice(&sender_ssrc.to_be_bytes());
                out.extend_from_slice(&media_ssrc.to_be_bytes());
                out.extend_from_slice(&entry_ssrc.to_be_bytes());
                out.extend_from_slice(&[*sequence, 0, 0, 0]);
                (PSFB, usize::from(FMT_FIR))
            }
            RtcpPacket::Other { .. } => continue,
        };
        let words = (out.len() - start) / 4 - 1;
        out[start] = 0x80 | count as u8;
        out[start + 1] = packet_type;
        out[start + 2..start + 4].copy_from_slice(&(words as u16).to_be_bytes());
    }
    out
}

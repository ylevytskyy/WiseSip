//! WAV files holding 16-bit mono PCM: the only audio file format the headless client reads and
//! writes.

/// RIFF chunk header: four bytes of id and a little-endian length.
const CHUNK_HEADER: usize = 8;
/// WAVE format tag of integer PCM.
const PCM: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WavError {
    #[error("not a WAV file")]
    NotWav,
    #[error("the WAV file is cut short")]
    Truncated,
    #[error("unsupported WAV file: {0} (16-bit mono PCM is required)")]
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wav {
    pub sample_rate: u32,
    pub samples: Vec<i16>,
}

fn le16(bytes: &[u8]) -> u16 {
    u16::from_le_bytes([bytes[0], bytes[1]])
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

/// Read a WAV file. Chunks other than `fmt ` and `data` are skipped.
pub fn parse(bytes: &[u8]) -> Result<Wav, WavError> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WavError::NotWav);
    }
    let mut rest = &bytes[12..];
    let mut sample_rate = None;
    while rest.len() >= CHUNK_HEADER {
        let id = &rest[..4];
        let len = le32(&rest[4..8]) as usize;
        let body = rest
            .get(CHUNK_HEADER..CHUNK_HEADER + len)
            .ok_or(WavError::Truncated)?;
        match id {
            b"fmt " => {
                if body.len() < 16 {
                    return Err(WavError::Truncated);
                }
                let (format, channels, bits) =
                    (le16(&body[0..2]), le16(&body[2..4]), le16(&body[14..16]));
                if format != PCM {
                    return Err(WavError::Unsupported(format!("format {format}")));
                }
                if channels != 1 {
                    return Err(WavError::Unsupported(format!("{channels} channels")));
                }
                if bits != 16 {
                    return Err(WavError::Unsupported(format!("{bits} bits per sample")));
                }
                sample_rate = Some(le32(&body[4..8]));
            }
            b"data" => {
                // The format has to come first, and samples are whole.
                let sample_rate = sample_rate.ok_or(WavError::Truncated)?;
                if body.len() % 2 != 0 {
                    return Err(WavError::Truncated);
                }
                let (pairs, _) = body.as_chunks::<2>();
                let samples = pairs.iter().map(|b| i16::from_le_bytes(*b)).collect();
                return Ok(Wav {
                    sample_rate,
                    samples,
                });
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        rest = rest.get(CHUNK_HEADER + len + (len & 1)..).unwrap_or(&[]);
    }
    Err(WavError::Truncated)
}

/// Write a canonical WAV file: a 44-byte header and the samples.
pub fn write(sample_rate: u32, samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&PCM.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

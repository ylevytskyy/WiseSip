//! The envelope for a message body that is not `text/plain`.
use crate::pager::MediaType;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EnvelopeError {
    #[error("malformed envelope")]
    Malformed,
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64 (RFC 4648, standard alphabet) with padding.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Decode strict base64: padded to a multiple of 4, the standard alphabet, no whitespace, and
/// padding only at the end.
pub fn base64_decode(text: &str) -> Result<Vec<u8>, EnvelopeError> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err(EnvelopeError::Malformed);
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let last = bytes.len().saturating_sub(4);
    for (at, quad) in bytes.chunks(4).enumerate() {
        let padding = if at * 4 == last {
            quad.iter().rev().take_while(|b| **b == b'=').count()
        } else {
            0
        };
        if padding > 2 {
            return Err(EnvelopeError::Malformed);
        }
        let mut n = 0u32;
        for b in &quad[..4 - padding] {
            let v = ALPHABET
                .iter()
                .position(|a| a == b)
                .ok_or(EnvelopeError::Malformed)?;
            n = n << 6 | v as u32;
        }
        n <<= 6 * padding;
        // The bits after the data must be zero, or two texts decode alike.
        if n & ((1 << (8 * padding)) - 1) != 0 {
            return Err(EnvelopeError::Malformed);
        }
        out.extend_from_slice(&n.to_be_bytes()[1..4 - padding]);
    }
    Ok(out)
}

const MAGIC: &[u8] = b"WSENV/1";

/// `WSENV/1\nContent-Type: <type>\n\n<base64>`: the body under a type that carries any bytes.
pub fn wrap(content_type: &MediaType, body: &[u8]) -> Vec<u8> {
    format!(
        "WSENV/1\nContent-Type: {content_type}\n\n{}",
        base64_encode(body)
    )
    .into_bytes()
}

/// The next line of `rest` without its end (`\n` or `\r\n`), and what follows it.
fn line(rest: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = rest.iter().position(|b| *b == b'\n')?;
    let text = &rest[..at];
    Some((text.strip_suffix(b"\r").unwrap_or(text), &rest[at + 1..]))
}

/// `None` when `body` is not an envelope (it does not start with `WSENV/1` and a line end).
#[allow(clippy::type_complexity)]
pub fn unwrap(body: &[u8]) -> Option<Result<(MediaType, Vec<u8>), EnvelopeError>> {
    let (first, rest) = line(body)?;
    if first != MAGIC {
        return None;
    }
    Some(read(rest))
}

fn read(rest: &[u8]) -> Result<(MediaType, Vec<u8>), EnvelopeError> {
    let (header, rest) = line(rest).ok_or(EnvelopeError::Malformed)?;
    let header = std::str::from_utf8(header).map_err(|_| EnvelopeError::Malformed)?;
    let (name, value) = header.split_once(':').ok_or(EnvelopeError::Malformed)?;
    if !name.trim().eq_ignore_ascii_case("content-type") {
        return Err(EnvelopeError::Malformed);
    }
    let content_type = MediaType::parse(value.trim()).map_err(|_| EnvelopeError::Malformed)?;
    let (blank, payload) = line(rest).ok_or(EnvelopeError::Malformed)?;
    if !blank.is_empty() {
        return Err(EnvelopeError::Malformed);
    }
    let payload = std::str::from_utf8(payload).map_err(|_| EnvelopeError::Malformed)?;
    let data = base64_decode(payload.trim_end_matches(['\r', '\n']))?;
    Ok((content_type, data))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_with_non_zero_bits_after_the_data_is_malformed_and_the_canonical_form_decodes() {
        assert_eq!(base64_decode("QQ=="), Ok(vec![b'A']));
        assert_eq!(base64_decode("QUE="), Ok(b"AA".to_vec()));
        assert_eq!(base64_decode("QUFB"), Ok(b"AAA".to_vec()));
        assert_eq!(base64_decode("QR=="), Err(EnvelopeError::Malformed));
        assert_eq!(base64_decode("QUF="), Err(EnvelopeError::Malformed));
    }
}

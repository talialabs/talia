//! What upstream reads out of image bytes: a `data:` URL (`imageMime.ts`) and
//! the picture in an `.icns`.

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{GeneralPurpose, GeneralPurposeConfig};
use talia_rules::image_dimensions;

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
);

pub(crate) struct DataUrl {
    pub mime_type: String,
    pub base64: String,
}

impl DataUrl {
    pub(crate) fn decode(&self) -> Option<Vec<u8>> {
        BASE64.decode(&self.base64).ok()
    }
}

/// `parseBase64DataUrl`.
pub(crate) fn parse_data_url(url: &str) -> Option<DataUrl> {
    let trimmed = talia_prims::js::trim(url);
    if !trimmed.get(..5)?.eq_ignore_ascii_case("data:") {
        return None;
    }
    let (header, payload) = trimmed[5..].split_once(',')?;
    let raw: Vec<&str> = header.split(';').map(talia_prims::js::trim).collect();
    if raw.first()?.is_empty() {
        return None;
    }
    let parts: Vec<&str> = raw.into_iter().filter(|part| !part.is_empty()).collect();
    if parts.len() < 2 || !parts.last()?.eq_ignore_ascii_case("base64") {
        return None;
    }
    let mime_type = parts[0].to_lowercase();
    if mime_type.contains('=') {
        return None;
    }
    let mut base64 = String::with_capacity(payload.len());
    for c in payload.chars() {
        match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '+' | '/' | '=' => base64.push(c),
            '\t' | '\n' | '\u{c}' | '\r' | ' ' => {}
            _ => return None,
        }
    }
    if base64.is_empty() || !base64.len().is_multiple_of(4) {
        return None;
    }
    if let Some(pad) = base64.find('=') {
        let padding = &base64[pad..];
        if padding.len() > 2 || padding.bytes().any(|b| b != b'=') {
            return None;
        }
    }
    Some(DataUrl { mime_type, base64 })
}

/// The PNG of an `.icns` closest to `min_size` from above, or else the largest
/// (`extractIcnsPng`).
pub(crate) fn icns_png(bytes: &[u8], min_size: u32) -> Option<&[u8]> {
    let number = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_be_bytes)
    };
    if number(0)? != u32::from_be_bytes(*b"icns") {
        return None;
    }
    let end = usize::try_from(number(4)?).ok()?.min(bytes.len());
    let mut best: Option<(&[u8], u32)> = None;
    let mut at = 8;
    while at + 8 <= end {
        let length = usize::try_from(number(at + 4)?).ok()?;
        if length < 8 || at + length > end {
            break;
        }
        let entry = &bytes[at + 8..at + length];
        at += length;
        if !entry.starts_with(b"\x89PNG") {
            continue;
        }
        let Some((width, _)) = image_dimensions(entry) else {
            continue;
        };
        let better = best.is_none_or(|(_, best)| {
            if best < min_size {
                width > best
            } else {
                width >= min_size && width < best
            }
        });
        if better {
            best = Some((entry, width));
        }
    }
    best.map(|(png, _)| png)
}

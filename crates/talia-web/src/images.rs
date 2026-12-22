//! What upstream reads out of image bytes: the size of a picture
//! (`packages/shared/src/imageDimensions.ts`) and a `data:` URL
//! (`imageMime.ts`).

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{GeneralPurpose, GeneralPurposeConfig};

/// Enough for several 64 KiB metadata segments before a JPEG's size.
pub(crate) const HEADER_BYTES: u64 = 256 * 1024;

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

fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn be16(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(|b| u32::from(u16::from_be_bytes(b)))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(u32::from_be_bytes)
}

fn le16(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(|b| u32::from(u16::from_le_bytes(b)))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    array(bytes, at).map(u32::from_le_bytes)
}

/// Width and height as displayed, `None` for anything else.
pub(crate) fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    png(bytes)
        .or_else(|| gif(bytes))
        .or_else(|| webp(bytes))
        .or_else(|| jpeg(bytes))
        .filter(|(width, height)| *width > 0 && *height > 0)
}

fn png(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || bytes[..4] != [0x89, 0x50, 0x4e, 0x47] || bytes[12..16] != *b"IHDR" {
        return None;
    }
    let size = (be32(bytes, 16)?, be32(bytes, 20)?);
    let mut offset = 8;
    while offset + 8 <= bytes.len() {
        let length = usize::try_from(be32(bytes, offset)?).ok()?;
        let end = offset.checked_add(12)?.checked_add(length)?;
        let kind = &bytes[offset + 4..offset + 8];
        if end > bytes.len() || kind == b"IDAT" {
            break;
        }
        if kind == b"eXIf" {
            if tiff_swaps_axes(bytes, offset + 8, end - 4) {
                return Some((size.1, size.0));
            }
            break;
        }
        offset = end;
    }
    Some(size)
}

fn gif(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 10 || !bytes.starts_with(b"GIF8") {
        return None;
    }
    Some((le16(bytes, 6)?, le16(bytes, 8)?))
}

fn webp(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 16 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8 " if bytes.len() >= 30 => {
            Some((le16(bytes, 26)? & 0x3fff, le16(bytes, 28)? & 0x3fff))
        }
        b"VP8L" if bytes.len() >= 25 => {
            let packed = le32(bytes, 21)?;
            Some(((packed & 0x3fff) + 1, ((packed >> 14) & 0x3fff) + 1))
        }
        b"VP8X" if bytes.len() >= 30 => {
            let le24 = |at: usize| {
                u32::from(bytes[at])
                    | (u32::from(bytes[at + 1]) << 8)
                    | (u32::from(bytes[at + 2]) << 16)
            };
            Some((le24(24) + 1, le24(27) + 1))
        }
        _ => None,
    }
}

fn jpeg(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[..2] != [0xff, 0xd8] {
        return None;
    }
    let mut offset = 2;
    let mut rotated = false;
    let mut frame = None;
    while offset + 9 <= bytes.len() {
        if bytes[offset] != 0xff {
            break;
        }
        let marker = bytes[offset + 1];
        if marker == 0xff {
            offset += 1;
            continue;
        }
        // Not the Huffman-table and arithmetic-coding markers.
        if (0xc0..=0xcf).contains(&marker) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
            let size = (be16(bytes, offset + 7)?, be16(bytes, offset + 5)?);
            frame.get_or_insert(size);
        }
        if matches!(marker, 0xd9 | 0xda) {
            break;
        }
        // These stand alone, with no length.
        if marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            offset += 2;
            continue;
        }
        let length = usize::try_from(be16(bytes, offset + 2)?).ok()?;
        if marker == 0xe1 && !rotated {
            rotated = exif_swaps_axes(bytes, offset + 4, offset + 2 + length);
        }
        if let (Some((width, height)), true) = (frame, rotated) {
            return Some((height, width));
        }
        if length < 2 {
            break;
        }
        offset += 2 + length;
    }
    frame
}

fn exif_swaps_axes(bytes: &[u8], start: usize, end: usize) -> bool {
    let end = end.min(bytes.len());
    end.saturating_sub(start) >= 14
        && &bytes[start..start + 4] == b"Exif"
        && tiff_swaps_axes(bytes, start + 6, end)
}

/// Orientations 5 to 8 show the picture turned a quarter.
fn tiff_swaps_axes(bytes: &[u8], tiff: usize, end: usize) -> bool {
    if end.saturating_sub(tiff) < 8 {
        return false;
    }
    let little = match bytes.get(tiff..tiff + 2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return false,
    };
    let read16 = |at| {
        if little {
            le16(bytes, at)
        } else {
            be16(bytes, at)
        }
    };
    let read32 = |at| {
        if little {
            le32(bytes, at)
        } else {
            be32(bytes, at)
        }
    };
    let Some(ifd) = read32(tiff + 4)
        .and_then(|offset| usize::try_from(offset).ok())
        .and_then(|offset| tiff.checked_add(offset))
        .filter(|ifd| ifd + 2 <= end)
    else {
        return false;
    };
    for index in 0..read16(ifd).unwrap_or(0) as usize {
        let entry = ifd + 2 + index * 12;
        if entry + 12 > end {
            return false;
        }
        if read16(entry) == Some(0x0112) {
            return read16(entry + 8).is_some_and(|o| (5..=8).contains(&o));
        }
    }
    false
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
        let Some((width, _)) = dimensions(entry) else {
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

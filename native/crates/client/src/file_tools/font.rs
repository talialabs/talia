//! A font file of the File tab (`FontViewer.tsx`): which files those are, and the bytes of the
//! font as a drawer of text reads them.

use std::io::Read;

use flate2::read::ZlibDecoder;
use thiserror::Error;

/// The largest font file that is shown (`MAX_FONT_BYTES`).
pub const MAX_BYTES: usize = 10 * 1024 * 1024;
/// The most the packed tables of a WOFF may unpack to, all together.
const MAX_UNPACKED: usize = 32 * 1024 * 1024;
/// No font has nearly as many tables.
const MAX_TABLES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Refused {
    #[error("Font previews are limited to 10 MB.")]
    TooLarge,
    #[error("The font is damaged or unsupported.")]
    Damaged,
}

/// Whether a file of this name is shown as a font.
#[must_use]
pub fn is_font(name: &str) -> bool {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    ending.is_some_and(|ending| {
        ["ttf", "otf", "woff", "woff2"]
            .iter()
            .any(|one| ending.eq_ignore_ascii_case(one))
    })
}

/// The font as an SFNT: a WOFF is unpacked, anything else is what it was. A WOFF2 is left to
/// the app, which has what unpacks it.
pub fn sfnt(bytes: Vec<u8>) -> Result<Vec<u8>, Refused> {
    if bytes.len() > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    if bytes.starts_with(b"wOFF") {
        return woff(&bytes);
    }
    Ok(bytes)
}

/// The unpacked font as it may go to the drawer. A font of a stranger may name the same long
/// bytes thousands of times, and the drawer keeps every name it reads: a collection, which
/// does that once for each of its faces, is refused, and the table of names is made empty.
/// The sample is drawn the same without it.
pub fn without_names(mut font: Vec<u8>) -> Result<Vec<u8>, Refused> {
    if font.starts_with(b"ttcf") {
        return Err(Refused::Damaged);
    }
    let count = usize::from(u16_at(&font, 4)?);
    for table in 0..count {
        let Some(record) = font.get_mut(12 + table * 16..28 + table * 16) else {
            break;
        };
        if record.starts_with(b"name") {
            record[12..].fill(0);
        }
    }
    Ok(font)
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, Refused> {
    let two = bytes.get(at..at + 2).and_then(|two| two.try_into().ok());
    two.map(u16::from_be_bytes).ok_or(Refused::Damaged)
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, Refused> {
    let four = bytes.get(at..at + 4).and_then(|four| four.try_into().ok());
    four.map(u32::from_be_bytes).ok_or(Refused::Damaged)
}

fn woff(bytes: &[u8]) -> Result<Vec<u8>, Refused> {
    let flavor = u32_at(bytes, 4)?;
    let count = u16_at(bytes, 12)?;
    if count == 0 || usize::from(count) > MAX_TABLES {
        return Err(Refused::Damaged);
    }
    // The head of the file that is written: a search over the records, then the records.
    let power = 15 - count.leading_zeros() as u16;
    let range = 16 << power;
    let mut font = flavor.to_be_bytes().to_vec();
    for two in [count, range, power, count * 16 - range] {
        font.extend_from_slice(&two.to_be_bytes());
    }
    let start = font.len() + usize::from(count) * 16;
    let mut tables = Vec::new();
    for table in 0..usize::from(count) {
        let entry = 44 + table * 20;
        let at = u32_at(bytes, entry + 4)? as usize;
        let packed = u32_at(bytes, entry + 8)? as usize;
        let length = u32_at(bytes, entry + 12)? as usize;
        let held = bytes.get(at..at.saturating_add(packed));
        let held = held.ok_or(Refused::Damaged)?;
        // Said lengths are not believed: what is unpacked is read no further than the limit.
        if length > MAX_UNPACKED - tables.len() || packed > length {
            return Err(Refused::Damaged);
        }
        font.extend_from_slice(bytes.get(entry..entry + 4).ok_or(Refused::Damaged)?);
        font.extend_from_slice(&u32_at(bytes, entry + 16)?.to_be_bytes());
        font.extend_from_slice(&((start + tables.len()) as u32).to_be_bytes());
        font.extend_from_slice(&(length as u32).to_be_bytes());
        if packed == length {
            tables.extend_from_slice(held);
        } else {
            let before = tables.len();
            let mut unpacked = ZlibDecoder::new(held).take(length as u64 + 1);
            unpacked
                .read_to_end(&mut tables)
                .map_err(|_| Refused::Damaged)?;
            if tables.len() - before != length {
                return Err(Refused::Damaged);
            }
        }
        tables.resize(tables.len().next_multiple_of(4), 0);
    }
    font.extend_from_slice(&tables);
    Ok(font)
}

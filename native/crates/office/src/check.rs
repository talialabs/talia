//! What is looked at before the engine gets a file: a small file can hold a great deal. The limits
//! are the web app's (`officeArchive.ts`), which has the same engine; its own are far higher.

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};
use thiserror::Error;

/// Rows of a sheet (`OFFICE_PREVIEW_MAX_ROWS`): one with more is refused.
pub const MAX_ROWS: u32 = 250_000;
/// Columns of a sheet (`OFFICE_PREVIEW_MAX_COLUMNS`): of one with more the first are shown.
pub const MAX_COLUMNS: u32 = 1_024;
const MAX_PARTS: usize = 2_048;
/// Bytes of all parts together, once unpacked, and of one.
const MAX_UNPACKED: u64 = 128 * 1024 * 1024;
const MAX_PART: usize = 64 * 1024 * 1024;
/// So many times its packed size a file may unpack to, or to this size at least.
const MAX_RATIO: u64 = 200;
const ALWAYS: u64 = 8 * 1024 * 1024;
const MAX_CELLS: u64 = 2_000_000;
/// Rows times columns of one sheet.
const MAX_PLACES: u64 = 8_000_000;
pub const MAX_SHEETS: usize = 100;
/// What holds the rows of a sheet. The engine reads them whatever is around it.
const ROWS: &[u8] = b"sheetData";
/// Elements inside each other.
const MAX_DEPTH: usize = 64;
/// In a presentation: groups lie in groups, and the web app's engine sets this limit itself.
const MAX_DEPTH_SLIDES: usize = 256;
/// Bytes of an XML part of a presentation.
const MAX_XML: usize = 8 * 1024 * 1024;
/// A presentation with more is not shown (`Presentation.tsx`).
pub const MAX_SLIDES: usize = 500;
/// How the files of older versions of Office begin, and locked ones.
const COMPOUND: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];

/// Why a file is not shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum Refused {
    #[error("This file is locked with a password. Open it in another app.")]
    Locked,
    #[error("This file is damaged or is not a valid Office document.")]
    Damaged,
    #[error("This is not a valid Office Open XML file.")]
    Other,
    #[error("This file contains too many archive entries to preview.")]
    TooManyParts,
    #[error("The expanded document is too large to preview safely.")]
    TooLarge,
    #[error("This document contains unsupported XML declarations.")]
    Declarations,
    #[error("This workbook exceeds the preview limit: 250,000 rows.")]
    TooManyRows,
    #[error(
        "This workbook exceeds the preview limit: 2 million cells or 8 million grid positions."
    )]
    TooManyCells,
    #[error("This workbook has invalid or too many sheets.")]
    NoSheets,
    #[error("Preview limited to presentations with 1 to 500 slides.")]
    NoSlides,
}

impl Refused {
    pub const ALL: [Self; 10] = [
        Self::Locked,
        Self::Damaged,
        Self::Other,
        Self::TooManyParts,
        Self::TooLarge,
        Self::Declarations,
        Self::TooManyRows,
        Self::TooManyCells,
        Self::NoSheets,
        Self::NoSlides,
    ];
}

/// The parts of a file that has the part `main`.
fn parts(bytes: &[u8], main: &str) -> Result<Vec<(String, Vec<u8>)>, Refused> {
    if bytes.starts_with(&COMPOUND) {
        // The name of the stream that holds a locked document.
        let name: Vec<u8> = "EncryptedPackage"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let locked = bytes.windows(name.len()).any(|part| part == name);
        return Err(if locked {
            Refused::Locked
        } else {
            Refused::Other
        });
    }
    let most = (bytes.len() as u64 * MAX_RATIO).clamp(ALWAYS, MAX_UNPACKED);
    let parts = ooxml_opc::unzip_parts_with_limits(bytes, most).map_err(|why| {
        // The reader says why in words only.
        if why.starts_with("inflated size exceeds") {
            Refused::TooLarge
        } else if why.starts_with("zip entry count exceeds") {
            Refused::TooManyParts
        } else {
            Refused::Damaged
        }
    })?;
    if parts.len() > MAX_PARTS {
        return Err(Refused::TooManyParts);
    }
    if parts.iter().any(|(_, part)| part.len() > MAX_PART) {
        return Err(Refused::TooLarge);
    }
    if !parts.iter().any(|(path, _)| path == main) {
        return Err(Refused::Other);
    }
    Ok(parts)
}

fn is_xml(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.ends_with(".xml") || path.ends_with(".rels")
}

pub(crate) fn presentation(bytes: &[u8]) -> Result<(), Refused> {
    for (path, part) in parts(bytes, "ppt/presentation.xml")? {
        if !is_xml(&path) {
            continue;
        }
        if part.len() > MAX_XML {
            return Err(Refused::TooLarge);
        }
        let mut reader = Reader::from_reader(part.as_slice());
        reader.config_mut().check_end_names = false;
        let mut depth = 0_usize;
        loop {
            match reader.read_event().map_err(|_| Refused::Damaged)? {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth = depth.saturating_sub(1),
                Event::DocType(_) => return Err(Refused::Declarations),
                Event::Eof => break,
                _ => {}
            }
            if depth > MAX_DEPTH_SLIDES {
                return Err(Refused::TooLarge);
            }
        }
    }
    Ok(())
}

/// Gives how many cells there are.
pub(crate) fn workbook(bytes: &[u8]) -> Result<u64, Refused> {
    let parts = parts(bytes, "xl/workbook.xml")?;
    let mut cells = 0;
    let mut sheets = 0;
    for (path, part) in &parts {
        if is_xml(path) {
            sheets += usize::from(read(part, &mut cells, true)?);
        } else if part.windows(ROWS.len()).any(|words| words == ROWS) {
            // The engine finds a sheet by what names it, whatever its file is called. A picture may
            // hold the word too.
            match read(part, &mut cells, false) {
                Err(Refused::Damaged) => {}
                sheet => sheets += usize::from(sheet?),
            }
        }
    }
    if sheets > MAX_SHEETS {
        return Err(Refused::NoSheets);
    }
    Ok(cells)
}

/// The number that is the value of an attribute.
fn number(tag: &BytesStart, name: &[u8]) -> Option<u32> {
    let value = tag.try_get_attribute(name).ok()??.value;
    std::str::from_utf8(&value).ok()?.trim().parse().ok()
}

/// The column of a cell, counted from 1, by its name, as "AB12".
fn column(tag: &BytesStart) -> Option<u32> {
    let name = tag.try_get_attribute("r").ok()??.value;
    let letters = { name.iter() }.take_while(|letter| letter.is_ascii_alphabetic());
    let mut column = 0_u32;
    for letter in letters {
        let digit = u32::from(letter.to_ascii_uppercase() - b'A') + 1;
        column = column.checked_mul(26)?.checked_add(digit)?;
    }
    (column > 0).then_some(column)
}

/// Goes through a part, counting the cells of a sheet. True when it is one. What is wrong with a
/// part that is no sheet counts only when it is `strict`.
fn read(part: &[u8], cells: &mut u64, strict: bool) -> Result<bool, Refused> {
    let mut reader = Reader::from_reader(part);
    reader.config_mut().check_end_names = false;
    let (mut depth, mut is_sheet) = (0_usize, false);
    let mut wrong = None;
    let (mut row, mut at, mut last) = (0_u32, 0_u32, [0_u32; 2]);
    loop {
        let (tag, opens) = match reader.read_event().map_err(|_| Refused::Damaged)? {
            Event::Start(tag) => (tag, true),
            Event::Empty(tag) => (tag, false),
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                continue;
            }
            Event::DocType(_) if strict => return Err(Refused::Declarations),
            Event::DocType(_) => {
                wrong = Some(Refused::Declarations);
                continue;
            }
            Event::Eof => return Ok(is_sheet),
            _ => continue,
        };
        depth += usize::from(opens);
        if depth > MAX_DEPTH {
            wrong = wrong.or(Some(Refused::TooLarge));
        }
        let name = tag.local_name();
        is_sheet |= name.as_ref() == ROWS;
        if let Some(wrong) = wrong.filter(|_| strict || is_sheet) {
            return Err(wrong);
        }
        if !is_sheet {
            continue;
        }
        match name.as_ref() {
            b"row" => {
                row = number(&tag, b"r").unwrap_or(row.saturating_add(1));
                at = 0;
                if row > MAX_ROWS {
                    return Err(Refused::TooManyRows);
                }
            }
            b"c" => {
                at = column(&tag).unwrap_or(at.saturating_add(1));
                last = [last[0].max(row), last[1].max(at.min(MAX_COLUMNS))];
                *cells += 1;
                // Of a wide sheet only the first columns are shown, but the engine reads all cells.
                if *cells > MAX_CELLS || u64::from(last[0]) * u64::from(last[1]) > MAX_PLACES {
                    return Err(Refused::TooManyCells);
                }
            }
            _ => {}
        }
    }
}

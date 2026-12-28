//! What is looked at before the engine gets a file: a small file can hold a great deal. The limits
//! are the web app's (`officeArchive.ts`), which has the same engine; its own are far higher.

use std::borrow::Cow;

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
/// A document with more shows the first of them (`WordDocument.tsx` shows none).
pub const MAX_PAGES: usize = 1_000;
/// Of the text of a document so many bytes, elements and tags are shown (`WORD_LIMITS`), and it is
/// cut before an element that has more tags or a paragraph with more text.
const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_ELEMENTS: usize = 50_000;
const MAX_TAGS: usize = 1_000_000;
const MAX_ELEMENT_TAGS: usize = 100_000;
const MAX_PARAGRAPH: usize = 128 * 1024;
/// Where the text of a document is.
const DOCUMENT: &str = "word/document.xml";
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
    #[error("This Word document has no readable body.")]
    NoBody,
    #[error("This Word document has excessive XML nesting.")]
    TooDeep,
    #[error("Preview limited: this Word document has too much markup.")]
    TooMuchMarkup,
    #[error("Preview limited: this Word document has an unsupported document relationship.")]
    Elsewhere,
}

impl Refused {
    pub const ALL: [Self; 14] = [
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
        Self::NoBody,
        Self::TooDeep,
        Self::TooMuchMarkup,
        Self::Elsewhere,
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

/// What the engine is to read in place of a document.
pub(crate) struct Instead {
    pub file: Vec<u8>,
    /// The end of the text is left out: it was too long.
    pub is_cut: bool,
}

/// Gives another file when this one is too long to be laid out, or is written in signs that are not
/// what they seem.
pub(crate) fn document(bytes: &[u8]) -> Result<Option<Instead>, Refused> {
    let mut parts = parts(bytes, DOCUMENT)?;
    let (mut is_other, mut is_cut) = (false, false);
    let mut tags = 0;
    for (path, part) in &mut parts {
        let is_text = path == DOCUMENT;
        let is_xml = is_text || is_xml(path);
        if !is_xml && !begins_as_xml(part) {
            continue;
        }
        if !is_text && part.len() > MAX_XML {
            // A drawing or a page of the web may be larger; the engine takes neither for text.
            if !is_xml && is_foreign(part) {
                continue;
            }
            return Err(Refused::TooMuchMarkup);
        }
        if let Some(plain) = in_utf8(part) {
            *part = plain;
            is_other = true;
        }
        if is_text {
            if let Some(shorter) = shortened(part)? {
                *part = shorter;
                is_cut = true;
            }
        } else if is_xml || !is_foreign(part) {
            // What a part is for is said elsewhere, not by its name.
            count(part, &mut tags)?;
        }
        // The engine reads the text wherever this one says that it is.
        if path == "_rels/.rels" {
            is_at_its_place(part)?;
        }
    }
    if !is_other && !is_cut {
        return Ok(None);
    }
    let file = ooxml_opc::rezip_parts(&parts).map_err(|_| Refused::Damaged)?;
    Ok(Some(Instead { file, is_cut }))
}

/// The marks that say how a text is written.
const MARKS: [&[u8]; 3] = [b"\xef\xbb\xbf", b"\xff\xfe", b"\xfe\xff"];

/// The part without the marks before it.
fn unmarked(mut part: &[u8]) -> &[u8] {
    while let Some(rest) = MARKS.iter().find_map(|mark| part.strip_prefix(*mark)) {
        part = rest;
    }
    part
}

fn begins_as_xml(part: &[u8]) -> bool {
    let first =
        { unmarked(part).iter() }.find(|byte| !matches!(byte, 0 | b' ' | b'\t' | b'\r' | b'\n'));
    first == Some(&b'<')
}

/// A drawing, or a page of the web. Both may have what is refused elsewhere.
fn is_foreign(part: &[u8]) -> bool {
    let mut reader = Reader::from_reader(unmarked(part));
    loop {
        match reader.read_event() {
            Ok(Event::Start(tag) | Event::Empty(tag)) => {
                let name = tag.local_name().as_ref().to_ascii_lowercase();
                return name == b"svg" || name == b"html";
            }
            // What cannot be read here cannot be read by the engine.
            Ok(Event::Eof) | Err(_) => return true,
            Ok(_) => {}
        }
    }
}

/// The part in UTF-8, where it is or says that it is something else: the engine would read it in
/// another way than it is looked at here. None when it stays as it is.
fn in_utf8(part: &[u8]) -> Option<Vec<u8>> {
    let is_little = part.starts_with(b"\xff\xfe") || part.starts_with(b"<\0");
    let is_big = part.starts_with(b"\xfe\xff") || part.starts_with(b"\0<");
    let text = if is_little || is_big {
        let units = part.as_chunks::<2>().0.iter().map(|two| {
            if is_little {
                u16::from_le_bytes(*two)
            } else {
                u16::from_be_bytes(*two)
            }
        });
        let text = char::decode_utf16(units).map(|one| one.unwrap_or(char::REPLACEMENT_CHARACTER));
        Some(text.collect::<String>().into_bytes())
    } else {
        None
    };
    let had = text.as_deref().unwrap_or(part);
    let rest = unmarked(had);
    let head = { rest.starts_with(b"<?xml") }
        .then(|| rest.windows(2).position(|two| two == b"?>"))
        .flatten()
        .map_or(0, |end| end + 2);
    let said = String::from_utf8_lossy(&rest[..head]).to_ascii_lowercase();
    let is_said_right = !said.contains("encoding") || {
        ["\"utf-8\"", "'utf-8'", "\"us-ascii\"", "'us-ascii'"].iter()
    }
    .any(|name| said.contains(name));
    let from = if text.is_some() || !is_said_right {
        head
    } else {
        0
    };
    let is_same = text.is_none() && from == 0 && rest.len() == part.len();
    (!is_same).then(|| rest[from..].to_vec())
}

/// Refuses a document whose text is elsewhere than where it is looked for.
fn is_at_its_place(relations: &[u8]) -> Result<(), Refused> {
    let mut reader = Reader::from_reader(relations);
    reader.config_mut().check_end_names = false;
    loop {
        let tag = match reader.read_event().map_err(|_| Refused::Damaged)? {
            Event::Start(tag) | Event::Empty(tag) => tag,
            Event::Eof => return Ok(()),
            _ => continue,
        };
        let value = |name: &str| -> Result<Option<Cow<'_, [u8]>>, Refused> {
            let found = tag.try_get_attribute(name).map_err(|_| Refused::Damaged)?;
            Ok(found.map(|found| found.value))
        };
        let Some(kind) = value("Type")? else {
            continue;
        };
        // A kind that is written with signs for letters is none that Office writes.
        if !kind.ends_with(b"/officeDocument") && !kind.contains(&b'&') {
            continue;
        }
        let target = value("Target")?.unwrap_or_default();
        if target.strip_prefix(b"/").unwrap_or(&target) != DOCUMENT.as_bytes() {
            return Err(Refused::Elsewhere);
        }
    }
}

/// Goes through what stands beside the text of a document: its styles, lists and notes.
fn count(part: &[u8], tags: &mut usize) -> Result<(), Refused> {
    let mut reader = Reader::from_reader(part);
    reader.config_mut().check_end_names = false;
    let mut depth = 0_usize;
    loop {
        let before = place(&reader);
        match reader.read_event().map_err(|_| Refused::Damaged)? {
            // It could change how the rest is read.
            Event::Decl(_) if before > 0 => return Err(Refused::Damaged),
            Event::Start(_) => {
                depth += 1;
                *tags += 1;
            }
            Event::Empty(_) => *tags += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::DocType(_) => return Err(Refused::Declarations),
            Event::Eof => return Ok(()),
            _ => {}
        }
        if depth > MAX_DEPTH {
            return Err(Refused::TooDeep);
        }
        if *tags > MAX_TAGS {
            return Err(Refused::TooMuchMarkup);
        }
    }
}

/// What was read of the text of a document.
#[derive(Default)]
struct Body {
    /// Where it begins, and where the last whole paragraph or table ends that is shown.
    start: usize,
    end: usize,
    elements: usize,
    tags: usize,
    /// Tags of the paragraph or table that is read.
    own_tags: usize,
    /// The text of the open paragraphs: one may stand in another.
    paragraphs: Vec<usize>,
    /// Where the last page is said.
    page: Option<(usize, usize)>,
}

impl Body {
    /// Where the page is said of what comes after the end.
    fn next_page(&self) -> Option<(usize, usize)> {
        self.page.filter(|(from, _)| *from >= self.end)
    }

    fn is_over(&self, depth: usize, at: usize) -> bool {
        depth > MAX_DEPTH
            || self.elements > MAX_ELEMENTS
            || self.tags > MAX_TAGS
            || self.own_tags > MAX_ELEMENT_TAGS
            || at - self.start > MAX_BODY
            || self
                .paragraphs
                .last()
                .is_some_and(|text| *text > MAX_PARAGRAPH)
    }
}

/// The text of a document as far as it is shown, with the page that the first text left out is
/// for; None when all of it is.
fn shortened(part: &[u8]) -> Result<Option<Vec<u8>>, Refused> {
    let mut reader = Reader::from_reader(part);
    reader.config_mut().check_end_names = false;
    let mut depth = 0_usize;
    let mut body: Option<Body> = None;
    let mut names: Vec<Vec<u8>> = Vec::new();
    let (mut is_over, mut has_empty) = (false, false);
    // Tags before the text.
    let mut others = 0_usize;
    // Where the page is said that is read, and how deep.
    let mut section: Option<(usize, usize)> = None;
    loop {
        let before = place(&reader);
        let event = reader.read_event().map_err(|_| Refused::Damaged)?;
        let at = place(&reader);
        if body.is_none() {
            others += usize::from(matches!(event, Event::Start(_) | Event::Empty(_)));
            if others > MAX_ELEMENT_TAGS || depth > MAX_DEPTH {
                return Err(Refused::TooMuchMarkup);
            }
        }
        match event {
            Event::Decl(_) if before > 0 => return Err(Refused::Damaged),
            Event::Start(tag) => {
                depth += 1;
                let name = tag.local_name();
                // Which of two the engine takes is its own matter.
                if depth == 2 && name.as_ref() == b"body" && (has_empty || body.is_some()) {
                    return Err(Refused::Damaged);
                }
                if depth <= 2 && body.is_none() {
                    names.truncate(depth - 1);
                    names.push(tag.name().as_ref().to_vec());
                    if depth == 2 && name.as_ref() == b"body" {
                        body = Some(Body {
                            start: at,
                            end: at,
                            ..Body::default()
                        });
                    }
                    continue;
                }
                if name.as_ref() == b"sectPr" && body.is_some() && section.is_none() {
                    section = Some((before, depth));
                }
                if let Some(body) = body.as_mut().filter(|_| !is_over) {
                    body.elements += usize::from(depth == 3);
                    body.tags += 1;
                    body.own_tags += 1;
                    if name.as_ref() == b"p" {
                        body.paragraphs.push(0);
                    }
                }
            }
            Event::Empty(tag) => {
                let is_body = depth == 1 && tag.local_name().as_ref() == b"body";
                if is_body {
                    if has_empty || body.is_some() {
                        return Err(Refused::Damaged);
                    }
                    has_empty = true;
                }
                if let Some(body) = body.as_mut().filter(|_| section.is_none())
                    && tag.local_name().as_ref() == b"sectPr"
                {
                    body.page = Some((before, at));
                }
                if let Some(body) = body.as_mut().filter(|_| !is_over) {
                    body.elements += usize::from(depth == 2);
                    body.tags += 1;
                    body.own_tags += 1;
                    if depth == 2 && !body.is_over(depth, at) {
                        body.end = at;
                        body.own_tags = 0;
                    }
                }
            }
            Event::End(tag) => {
                let name = tag.local_name();
                if let Some((from, _)) = section.take_if(|(_, deep)| *deep == depth)
                    && let Some(body) = &mut body
                {
                    body.page = Some((from, at));
                }
                if let Some(body) = body.as_mut().filter(|_| !is_over) {
                    if depth == 3 && name.as_ref() != b"sectPr" && !body.is_over(depth, at) {
                        body.end = at;
                        body.own_tags = 0;
                    }
                    if name.as_ref() == b"p" {
                        body.paragraphs.pop();
                    }
                }
                depth = depth.saturating_sub(1);
            }
            Event::Text(_) | Event::CData(_) | Event::GeneralRef(_) => {
                if let Some(open) = body.as_mut().and_then(|body| body.paragraphs.last_mut()) {
                    *open += at - before;
                }
            }
            Event::DocType(_) => return Err(Refused::Declarations),
            Event::Eof => {
                if has_empty {
                    return Ok(None);
                }
                let body = body.ok_or(Refused::NoBody)?;
                return Ok(is_over.then(|| cut(part, &body, &names)));
            }
            _ => {}
        }
        if let Some(body) = body.as_ref().filter(|_| !is_over)
            && body.is_over(depth, at)
        {
            if body.end == body.start {
                return Err(Refused::TooMuchMarkup);
            }
            is_over = true;
        }
        // The page of the first text that is left out: it may be said before that text.
        if let Some(body) = body
            .as_ref()
            .filter(|body| is_over && body.next_page().is_some())
        {
            return Ok(Some(cut(part, body, &names)));
        }
    }
}

fn place(reader: &Reader<&[u8]>) -> usize {
    usize::try_from(reader.buffer_position()).unwrap_or(usize::MAX)
}

/// The text up to the end of `body`, with what is said about the page. `names` are those of the two
/// elements it is in.
fn cut(part: &[u8], body: &Body, names: &[Vec<u8>]) -> Vec<u8> {
    let mut text = part[..body.end].to_vec();
    if let Some((from, to)) = body.next_page() {
        text.extend_from_slice(&part[from..to]);
    }
    for name in names.iter().rev() {
        text.extend_from_slice(b"</");
        text.extend_from_slice(name);
        text.push(b'>');
    }
    text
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

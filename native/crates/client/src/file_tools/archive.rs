//! What is in a zip, a tar or a gzipped file (`binaryPreview.worker.ts`, `boundedZip.ts`,
//! `binaryPreviewProtocol.ts`): its entries, the rows of one folder, and one file of it. Nothing
//! is written to disk.

use std::collections::HashMap;
use std::io::Read;

use flate2::read::{DeflateDecoder, MultiGzDecoder};
use thiserror::Error;

/// The largest archive that is opened, and what a gzipped one may hold (`ARCHIVE_MAX_BYTES`).
pub const MAX_BYTES: usize = 50 * 1024 * 1024;
/// The largest file of an archive that is opened (`ARCHIVE_ENTRY_MAX_BYTES`).
pub const ENTRY_MAX_BYTES: usize = 10 * 1024 * 1024;
/// The most entries of one archive (`ARCHIVE_MAX_ENTRIES`).
pub const MAX_ENTRIES: usize = 2048;
/// The longest name of an entry, and of what a link points to, in bytes (`archive-path-too-long`).
/// A tar and a zip can name far more, and every name is sorted and drawn.
pub const MAX_NAME: usize = 1024;
/// The most a gzipped file may hold for each byte of it (`ARCHIVE_MAX_RATIO`).
const MAX_RATIO: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum Refused {
    #[error("This archive is too large to preview.")]
    TooLarge,
    #[error("This archive has a name that is too long to preview.")]
    LongName,
    #[error("This archive has too many entries to preview.")]
    TooMany,
    #[error("This archive holds too much to preview.")]
    Expands,
    #[error("This file is too large to open inside an archive.")]
    EntryTooLarge,
    #[error("This archive is protected by a password.")]
    Locked,
    #[error("This archive is damaged or is in a format talia cannot read.")]
    Damaged,
}

/// Whether a file of this name is shown as what it holds. A disk image is not read here.
#[must_use]
pub fn is_archive(name: &str) -> bool {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    ending.is_some_and(|ending| {
        ["zip", "jar", "tar", "gz", "tgz"]
            .iter()
            .any(|one| ending.eq_ignore_ascii_case(one))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    /// Year, month and day, where the archive says them.
    pub modified: Option<(u16, u8, u8)>,
    pub directory: bool,
    /// Where a symbolic link points.
    pub link: Option<String>,
}

/// Where the bytes of an entry are.
#[derive(Debug, Clone, Copy)]
enum Stored {
    /// In the zip: the local header, the packed length and how it is packed.
    Zip {
        at: usize,
        packed: usize,
        method: u16,
    },
    /// In the unpacked bytes.
    Plain {
        at: usize,
        length: usize,
    },
    None,
}

#[derive(Debug)]
pub struct Archive {
    pub entries: Vec<Entry>,
    stored: Vec<Stored>,
    bytes: Vec<u8>,
}

impl Archive {
    /// Reads the file `name` that is `bytes`.
    pub fn read(name: &str, bytes: Vec<u8>) -> Result<Self, Refused> {
        if bytes.len() > MAX_BYTES {
            return Err(Refused::TooLarge);
        }
        let lower = name.to_ascii_lowercase();
        let zipped = [b"PK\x03\x04", b"PK\x05\x06"]
            .iter()
            .any(|sign| bytes.starts_with(*sign));
        if lower.ends_with(".zip") || lower.ends_with(".jar") || zipped {
            return Self::zip(bytes);
        }
        if lower.ends_with(".gz") || lower.ends_with(".tgz") || bytes.starts_with(&[0x1f, 0x8b]) {
            let bytes = gunzip(&bytes)?;
            // A tar may be gzipped under a plain `.gz` name.
            let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
            let inner = match base.len().checked_sub(3) {
                Some(end) if lower.ends_with(".gz") => &base[..end],
                _ => base,
            };
            let tarred = lower.ends_with(".tgz")
                || inner.to_ascii_lowercase().ends_with(".tar")
                || starts_with_tar_header(&bytes);
            if tarred {
                return tar(bytes);
            }
            let path = if inner.is_empty() { "contents" } else { inner };
            let entry = Entry {
                path: path.to_owned(),
                size: bytes.len() as u64,
                modified: None,
                directory: false,
                link: None,
            };
            let stored = Stored::Plain {
                at: 0,
                length: bytes.len(),
            };
            return Ok(Self {
                entries: vec![entry],
                stored: vec![stored],
                bytes,
            });
        }
        tar(bytes)
    }

    /// The bytes of the entry at `index`.
    pub fn member(&self, index: usize) -> Result<Vec<u8>, Refused> {
        self.member_within(index, ENTRY_MAX_BYTES)
    }

    /// [`Archive::member`] of no more than `limit` bytes. No more is unpacked than the list of
    /// entries says that it has.
    pub(super) fn member_within(&self, index: usize, limit: usize) -> Result<Vec<u8>, Refused> {
        let entry = self.entries.get(index).ok_or(Refused::Damaged)?;
        let size = usize::try_from(entry.size).unwrap_or(usize::MAX);
        if size > limit {
            return Err(Refused::EntryTooLarge);
        }
        match self.stored.get(index).copied().unwrap_or(Stored::None) {
            Stored::Plain { at, length } => {
                let held = self.bytes.get(at..at.saturating_add(length));
                held.map(<[u8]>::to_vec).ok_or(Refused::Damaged)
            }
            Stored::Zip { at, packed, method } => {
                let header = self.bytes.get(at..).ok_or(Refused::Damaged)?;
                if !header.starts_with(b"PK\x03\x04") {
                    return Err(Refused::Damaged);
                }
                let skip = 30 + usize::from(u16_at(header, 26)?) + usize::from(u16_at(header, 28)?);
                let held = header.get(skip..skip.saturating_add(packed));
                let held = held.ok_or(Refused::Damaged)?;
                let all = match method {
                    // Stored, whatever length the list of entries gave.
                    0 if held.len() > limit => return Err(Refused::EntryTooLarge),
                    0 => held.to_vec(),
                    8 => within(DeflateDecoder::new(held), size, Refused::Damaged)?,
                    _ => return Err(Refused::Damaged),
                };
                // Data that ends early must not show as a whole, shorter file.
                if all.len() as u64 != entry.size {
                    return Err(Refused::Damaged);
                }
                Ok(all)
            }
            Stored::None => Err(Refused::Damaged),
        }
    }
}

/// All of `from`, where it is no more than `limit`.
fn within(from: impl Read, limit: usize, over: Refused) -> Result<Vec<u8>, Refused> {
    let mut all = Vec::new();
    let mut from = from.take(limit as u64 + 1);
    from.read_to_end(&mut all).map_err(|_| Refused::Damaged)?;
    if all.len() > limit {
        return Err(over);
    }
    Ok(all)
}

fn gunzip(bytes: &[u8]) -> Result<Vec<u8>, Refused> {
    let limit = MAX_BYTES
        .max(bytes.len())
        .min(bytes.len().saturating_mul(MAX_RATIO));
    within(MultiGzDecoder::new(bytes), limit, Refused::Expands)
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, Refused> {
    let two = bytes.get(at..at + 2).and_then(|two| two.try_into().ok());
    two.map(u16::from_le_bytes).ok_or(Refused::Damaged)
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, Refused> {
    let four = bytes.get(at..at + 4).and_then(|four| four.try_into().ok());
    four.map(u32::from_le_bytes).ok_or(Refused::Damaged)
}

/// A date as MS-DOS writes it; none before 1980, which is what an unset one reads as.
fn dos_date(date: u16) -> Option<(u16, u8, u8)> {
    let day = u8::try_from(date & 31).ok()?;
    let month = u8::try_from((date >> 5) & 15).ok()?;
    let year = 1980 + (date >> 9);
    (day > 0 && (1..=12).contains(&month)).then_some((year, month, day))
}

impl Archive {
    /// A zip, however long.
    pub(super) fn zip(bytes: Vec<u8>) -> Result<Self, Refused> {
        zip(bytes)
    }
}

fn zip(bytes: Vec<u8>) -> Result<Archive, Refused> {
    // The record of the end stands last, before a comment of at most 65535 bytes.
    let last = bytes.len().checked_sub(22).ok_or(Refused::Damaged)?;
    let end = (last.saturating_sub(usize::from(u16::MAX))..=last)
        .rev()
        .find(|&at| bytes[at..].starts_with(b"PK\x05\x06"))
        .ok_or(Refused::Damaged)?;
    let count = usize::from(u16_at(&bytes, end + 10)?);
    if count > MAX_ENTRIES {
        return Err(Refused::TooMany);
    }
    let mut at = u32_at(&bytes, end + 16)? as usize;
    let (mut entries, mut stored) = (Vec::with_capacity(count), Vec::with_capacity(count));
    for _ in 0..count {
        let record = bytes.get(at..).ok_or(Refused::Damaged)?;
        if !record.starts_with(b"PK\x01\x02") {
            return Err(Refused::Damaged);
        }
        if u16_at(record, 8)? & 1 != 0 {
            return Err(Refused::Locked);
        }
        let name = usize::from(u16_at(record, 28)?);
        let extra = usize::from(u16_at(record, 30)?);
        let comment = usize::from(u16_at(record, 32)?);
        if name > MAX_NAME {
            return Err(Refused::LongName);
        }
        let path = record.get(46..46 + name).ok_or(Refused::Damaged)?;
        let path = String::from_utf8_lossy(path).into_owned();
        let directory = path.ends_with('/');
        entries.push(Entry {
            path: path.trim_end_matches('/').to_owned(),
            size: u64::from(u32_at(record, 24)?),
            modified: dos_date(u16_at(record, 14)?),
            directory,
            link: None,
        });
        stored.push(Stored::Zip {
            at: u32_at(record, 42)? as usize,
            packed: u32_at(record, 20)? as usize,
            method: u16_at(record, 10)?,
        });
        at += 46 + name + extra + comment;
    }
    Ok(Archive {
        entries,
        stored,
        bytes,
    })
}

/// Whether the first block is a tar's header: its checksum holds.
fn starts_with_tar_header(bytes: &[u8]) -> bool {
    let Some(block) = bytes.get(..512) else {
        return false;
    };
    let field = String::from_utf8_lossy(&block[148..156]);
    let field = field.trim_matches(['\0', ' ']);
    let Ok(said) = u32::from_str_radix(field, 8) else {
        return false;
    };
    let summed = block.iter().enumerate();
    let summed: u32 = summed
        .map(|(at, &byte)| {
            let blank = (148..156).contains(&at);
            u32::from(if blank { b' ' } else { byte })
        })
        .sum();
    said == summed
}

/// The day of `seconds` after 1970, in UTC.
fn day_of(seconds: u64) -> Option<(u16, u8, u8)> {
    // Howard Hinnant's `civil_from_days`, for days after 1970.
    let days = i64::try_from(seconds / 86_400).ok()? + 719_468;
    let era = days / 146_097;
    let of_era = days - era * 146_097;
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    Some((
        u16::try_from(year).ok()?,
        u8::try_from(month).ok()?,
        u8::try_from(day).ok()?,
    ))
}

fn tar(bytes: Vec<u8>) -> Result<Archive, Refused> {
    let (mut entries, mut stored) = (Vec::<Entry>::new(), Vec::<Stored>::new());
    // A member that was appended again replaces the earlier one, as unpacking does.
    let mut places: HashMap<String, usize> = HashMap::new();
    {
        let mut reader = tar::Archive::new(&bytes[..]);
        for member in reader.entries().map_err(|_| Refused::Damaged)? {
            let member = member.map_err(|_| Refused::Damaged)?;
            let kind = member.header().entry_type();
            let long = |name: &[u8]| name.len() > MAX_NAME;
            if long(&member.path_bytes()) || member.link_name_bytes().is_some_and(|to| long(&to)) {
                return Err(Refused::LongName);
            }
            let path = String::from_utf8_lossy(&member.path_bytes()).into_owned();
            let link = kind
                .is_symlink()
                .then(|| member.link_name_bytes())
                .flatten();
            let link = link.map(|link| String::from_utf8_lossy(&link).into_owned());
            let directory = kind.is_dir() || path.ends_with('/');
            let file = kind.is_file() || kind.is_contiguous();
            // A hard link is the bytes of an earlier member; one without that member is left out.
            let hard = kind
                .is_hard_link()
                .then(|| member.link_name_bytes())
                .flatten();
            let earlier: Option<usize> = hard.and_then(|to| {
                let to = String::from_utf8_lossy(&to);
                places.get(to.as_ref()).copied()
            });
            if !(directory || file || link.is_some() || earlier.is_some()) {
                continue;
            }
            let size = match earlier {
                Some(place) => entries[place].size,
                None if file => member.size(),
                None => 0,
            };
            let entry = Entry {
                path: path.trim_end_matches('/').to_owned(),
                size,
                modified: member.header().mtime().ok().and_then(day_of),
                directory,
                link,
            };
            let held = if file {
                Stored::Plain {
                    at: usize::try_from(member.raw_file_position())
                        .map_err(|_| Refused::Damaged)?,
                    length: usize::try_from(member.size()).map_err(|_| Refused::Damaged)?,
                }
            } else {
                earlier.map_or(Stored::None, |place| stored[place])
            };
            if let Some(&place) = places.get(&entry.path) {
                entries[place] = entry;
                stored[place] = held;
                continue;
            }
            if entries.len() >= MAX_ENTRIES {
                return Err(Refused::TooMany);
            }
            places.insert(entry.path.clone(), entries.len());
            entries.push(entry);
            stored.push(held);
        }
    }
    Ok(Archive {
        entries,
        stored,
        bytes,
    })
}

/// A line of the list of one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// From the top of the archive.
    pub path: String,
    /// The entry it opens; none for a folder.
    pub entry: Option<usize>,
    pub directory: bool,
    pub size: u64,
    pub modified: Option<(u16, u8, u8)>,
    pub link: Option<String>,
}

/// The path without empty parts and without the `.` of its way (`normalizeArchiveEntryNames`).
fn normalized(entry: &Entry) -> String {
    let path = if entry.directory {
        format!("{}/", entry.path)
    } else {
        entry.path.clone()
    };
    let parts: Vec<&str> = path.split('/').collect();
    let last = parts.len() - 1;
    let kept = parts
        .iter()
        .enumerate()
        .filter(|&(at, part)| !part.is_empty() && (*part != "." || at == last));
    kept.map(|(_, part)| *part).collect::<Vec<_>>().join("/")
}

/// The rows of `folder`, which is empty or ends in `/`: folders first, then by name with numbers
/// in their order (`listArchiveFolderRows`).
#[must_use]
pub fn rows(entries: &[Entry], folder: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let mut places: HashMap<(bool, String), usize> = HashMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let name = normalized(entry);
        let Some(rest) = name.strip_prefix(folder).filter(|rest| !rest.is_empty()) else {
            continue;
        };
        let slash = rest.find('/');
        let path = match slash {
            Some(slash) => format!("{folder}{}", &rest[..slash]),
            None => name.clone(),
        };
        let directory = slash.is_some() || entry.directory;
        // Files stay apart by the name they have: `/a.txt` and `a.txt` are two rows.
        let key = if directory {
            (true, path.clone())
        } else {
            (false, entry.path.clone())
        };
        let own = slash.is_none();
        let row = Row {
            path,
            entry: (!directory).then_some(index),
            directory,
            size: entry.size,
            modified: entry.modified.filter(|_| own),
            link: entry.link.clone().filter(|_| !directory),
        };
        match places.get(&key) {
            Some(&place) if directory => {
                rows[place].size += entry.size;
                if own && entry.directory {
                    rows[place].modified = entry.modified;
                }
            }
            Some(&place) => rows[place] = row,
            None => {
                places.insert(key, rows.len());
                rows.push(row);
            }
        }
    }
    rows.sort_by_cached_key(|row| (!row.directory, natural(&row.path)));
    rows
}

/// What a name sorts by: case aside, and a run of digits as its number.
fn natural(name: &str) -> Vec<(u8, u64, char)> {
    let mut parts = Vec::new();
    let mut rest = name;
    while let Some(first) = rest.chars().next() {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        if digits > 0 {
            let number = rest[..digits].parse().unwrap_or(u64::MAX);
            parts.push((1, number, '0'));
            rest = &rest[digits..];
        } else {
            // Signs before digits before letters, as the web app's collator has them.
            let rank = if first.is_alphabetic() { 2 } else { 0 };
            let lower = first.to_lowercase().next().unwrap_or(first);
            parts.push((rank, 0, lower));
            rest = &rest[first.len_utf8()..];
        }
    }
    parts
}

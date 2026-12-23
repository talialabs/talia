//! The stat data of git's index, rewritten for files git did not write
//! itself (upstream `vcs/gitIndexStat.ts`): git trusts an entry whose stat
//! data matches its file and does not read the file again.

use std::collections::HashSet;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;

use ring::digest;

const ENTRY_FIXED_BYTES: usize = 62;
const SHA1_BYTES: usize = 20;
const MODE_TYPE_MASK: u32 = 0o170_000;
const MODE_DIRECTORY: u32 = 0o040_000;
const MODE_REGULAR: u32 = 0o100_000;
const MODE_SYMLINK: u32 = 0o120_000;
const MODE_GITLINK: u32 = 0o160_000;
const FLAG_ASSUME_VALID: u16 = 0x8000;
const FLAG_EXTENDED: u16 = 0x4000;
const FLAG_STAGE: u16 = 0x3000;
const FLAG_NAME_LENGTH: u16 = 0x0fff;
const EXTENDED_SKIP_WORKTREE: u16 = 0x4000;
/// Extensions that let git trust an entry without checking the file, or that
/// point at another index.
const UNSAFE_EXTENSIONS: [&[u8]; 4] = [b"link", b"FSMN", b"sdir", b"UNTR"];
const BILLION: i128 = 1_000_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    File,
    Executable,
    Symlink,
    /// A folder on disk; in the index, a submodule.
    Directory,
    Other,
}

/// What git compares in an index entry. Numbers are truncated to 32 bits, as
/// git does.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EntryStat {
    pub ctime_seconds: u32,
    pub ctime_nanoseconds: u32,
    pub mtime_seconds: u32,
    pub mtime_nanoseconds: u32,
    pub dev: u32,
    pub ino: u32,
    pub uid: u32,
    pub gid: u32,
    pub size: u32,
    pub kind: Kind,
}

impl EntryStat {
    /// Of an `lstat` result.
    pub fn of(metadata: &Metadata) -> Self {
        let nanoseconds =
            |seconds: i64, rest: i64| i128::from(seconds) * BILLION + i128::from(rest);
        let ctime = nanoseconds(metadata.ctime(), metadata.ctime_nsec());
        let mtime = nanoseconds(metadata.mtime(), metadata.mtime_nsec());
        let mode = metadata.mode();
        Self {
            ctime_seconds: low(ctime / BILLION),
            ctime_nanoseconds: low(ctime % BILLION),
            mtime_seconds: low(mtime / BILLION),
            mtime_nanoseconds: low(mtime % BILLION),
            dev: low(metadata.dev().into()),
            ino: low(metadata.ino().into()),
            uid: metadata.uid(),
            gid: metadata.gid(),
            size: low(metadata.size().into()),
            kind: match mode & MODE_TYPE_MASK {
                MODE_REGULAR if mode & 0o111 != 0 => Kind::Executable,
                MODE_REGULAR => Kind::File,
                MODE_SYMLINK => Kind::Symlink,
                MODE_DIRECTORY => Kind::Directory,
                _ => Kind::Other,
            },
        }
    }
}

/// The low 32 bits.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn low(value: i128) -> u32 {
    value as u32
}

#[derive(Debug)]
pub struct Entry {
    offset: usize,
    pub path: String,
}

#[derive(Debug)]
pub struct ParsedIndex {
    bytes: Vec<u8>,
    pub entries: Vec<Entry>,
}

/// Reads a SHA-1 index that a private checkout wrote (versions 2 and 3).
/// Anything else, including conflicts, flagged, sparse entries, split indexes
/// and fsmonitor data, is `None`, so that the caller asks git.
pub fn parse_index(bytes: Vec<u8>) -> Option<ParsedIndex> {
    let body_end = bytes.len().checked_sub(SHA1_BYTES)?;
    if body_end < 12 || bytes.get(..4)? != b"DIRC" {
        return None;
    }
    let version = read_u32(&bytes, 4)?;
    if version != 2 && version != 3 {
        return None;
    }
    if sha1(&bytes[..body_end]).as_ref() != &bytes[body_end..] {
        return None;
    }
    let count = read_u32(&bytes, 8)?;
    let body = &bytes[..body_end];
    let mut offset = 12;
    let mut entries = Vec::new();
    for _ in 0..count {
        if offset + ENTRY_FIXED_BYTES > body_end {
            return None;
        }
        let flags = read_u16(body, offset + 60)?;
        if flags & (FLAG_STAGE | FLAG_ASSUME_VALID) != 0 {
            return None;
        }
        let mut name_start = offset + ENTRY_FIXED_BYTES;
        if flags & FLAG_EXTENDED != 0 {
            if version < 3 || read_u16(body, name_start)? & EXTENDED_SKIP_WORKTREE != 0 {
                return None;
            }
            name_start += 2;
        }
        let length = usize::from(flags & FLAG_NAME_LENGTH);
        let name_end = if length < usize::from(FLAG_NAME_LENGTH) {
            name_start + length
        } else {
            name_start + body.get(name_start..)?.iter().position(|byte| *byte == 0)?
        };
        if body.get(name_end) != Some(&0) {
            return None;
        }
        // A name git would not check out names no file of this checkout.
        let path = str::from_utf8(&body[name_start..name_end]).ok()?;
        if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return None;
        }
        entries.push(Entry {
            offset,
            path: path.to_owned(),
        });
        // Padded to a multiple of eight bytes, with at least one NUL.
        offset += (name_end - offset + 8) & !7;
    }
    while offset < body_end {
        let header = body.get(offset..offset + 8)?;
        // Git treats one not starting with a capital as required.
        if !header[0].is_ascii_uppercase() || UNSAFE_EXTENSIONS.contains(&&header[..4]) {
            return None;
        }
        let length = usize::try_from(read_u32(header, 4)?).ok()?;
        offset = offset.checked_add(8)?.checked_add(length)?;
    }
    (offset == body_end).then_some(ParsedIndex { bytes, entries })
}

/// A copy of the index with each entry's stat data replaced by `stats[i]`.
/// With `verify`, an entry whose recorded mtime, size or type differs from its
/// file makes the result `None`: the files are no longer what git checked out.
/// A missing stat (a submodule folder that is not there) keeps the entry's
/// recorded data.
pub fn restat_index(
    parsed: &ParsedIndex,
    stats: &[Option<EntryStat>],
    verify: bool,
) -> Option<Vec<u8>> {
    if stats.len() != parsed.entries.len() {
        return None;
    }
    let mut bytes = parsed.bytes.clone();
    // Two tracked paths on one file, as on a case-insensitive volume, cannot
    // both match.
    let mut files = HashSet::new();
    for (entry, stat) in parsed.entries.iter().zip(stats) {
        let offset = entry.offset;
        let mode = read_u32(&bytes, offset + 24)?;
        let kind = match mode & MODE_TYPE_MASK {
            MODE_REGULAR if mode & 0o111 != 0 => Kind::Executable,
            MODE_REGULAR => Kind::File,
            MODE_SYMLINK => Kind::Symlink,
            MODE_GITLINK => Kind::Directory,
            _ => Kind::Other,
        };
        let Some(stat) = stat else {
            if kind != Kind::Directory {
                return None;
            }
            continue;
        };
        if stat.kind != kind {
            return None;
        }
        if kind != Kind::Directory {
            if !files.insert((stat.dev, stat.ino)) {
                return None;
            }
            if verify
                && (read_u32(&bytes, offset + 8)? != stat.mtime_seconds
                    || read_u32(&bytes, offset + 12)? != stat.mtime_nanoseconds
                    || read_u32(&bytes, offset + 36)? != stat.size)
            {
                return None;
            }
        }
        for (at, value) in [
            (0, stat.ctime_seconds),
            (4, stat.ctime_nanoseconds),
            (8, stat.mtime_seconds),
            (12, stat.mtime_nanoseconds),
            (16, stat.dev),
            (20, stat.ino),
            (28, stat.uid),
            (32, stat.gid),
            (36, stat.size),
        ] {
            bytes[offset + at..offset + at + 4].copy_from_slice(&value.to_be_bytes());
        }
    }
    let body_end = bytes.len() - SHA1_BYTES;
    let checksum = sha1(&bytes[..body_end]);
    bytes[body_end..].copy_from_slice(checksum.as_ref());
    Some(bytes)
}

fn sha1(bytes: &[u8]) -> digest::Digest {
    digest::digest(&digest::SHA1_FOR_LEGACY_USE_ONLY, bytes)
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at + 4)?;
    Some(u32::from_be_bytes(word.try_into().ok()?))
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let word = bytes.get(at..at + 2)?;
    Some(u16::from_be_bytes(word.try_into().ok()?))
}

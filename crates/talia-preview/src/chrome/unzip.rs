//! Unpacks the browser's zip archive, and nothing else: one folder of files and
//! directories, stored or deflated (`PreviewBrowser.ts`, `zipArchive.ts`).

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Component, Path};

/// Why an archive was not unpacked.
#[derive(Debug, thiserror::Error)]
pub enum Fault {
    #[error("the archive contains an unexpected or unsafe entry")]
    Unsafe,
    #[error("the archive does not contain the program")]
    Missing,
    #[error(transparent)]
    Io(#[from] io::Error),
}

const END: &[u8] = b"PK\x05\x06";
const CENTRAL: &[u8] = b"PK\x01\x02";
const LOCAL: &[u8] = b"PK\x03\x04";
/// The central directory of the pinned archives is a few kilobytes.
const MOST_DIRECTORY: u32 = 16 << 20;

struct Entry {
    name: String,
    flags: u16,
    method: u16,
    packed: u32,
    size: u32,
    mode: u32,
    offset: u32,
}

fn bad() -> Fault {
    Fault::Io(io::Error::new(
        io::ErrorKind::InvalidData,
        "not a zip archive",
    ))
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, Fault> {
    let found = bytes.get(at..at + 2).and_then(|b| b.try_into().ok());
    found.map(u16::from_le_bytes).ok_or_else(bad)
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, Fault> {
    let found = bytes.get(at..at + 4).and_then(|b| b.try_into().ok());
    found.map(u32::from_le_bytes).ok_or_else(bad)
}

fn read_at(file: &mut File, at: u64, length: usize) -> Result<Vec<u8>, Fault> {
    file.seek(SeekFrom::Start(at))?;
    let mut bytes = vec![0; length];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// What the central directory lists.
fn entries(file: &mut File) -> Result<Vec<Entry>, Fault> {
    let length = file.metadata()?.len();
    // The end record is 22 bytes and a comment of at most 65535.
    let tail = length.min(22 + 65_535);
    let bytes = read_at(
        file,
        length - tail,
        usize::try_from(tail).map_err(|_| bad())?,
    )?;
    let end = bytes
        .windows(END.len())
        .rposition(|window| window == END)
        .ok_or_else(bad)?;
    let count = u16_at(&bytes, end + 10)?;
    let size = u32_at(&bytes, end + 12)?;
    let start = u32_at(&bytes, end + 16)?;
    // The marks of Zip64, which no pinned archive needs.
    if count == u16::MAX || size > MOST_DIRECTORY || start == u32::MAX {
        return Err(bad());
    }
    let directory = read_at(file, u64::from(start), size as usize)?;
    let mut entries = Vec::with_capacity(usize::from(count));
    let mut at = 0;
    for _ in 0..count {
        if directory.get(at..at + 4) != Some(CENTRAL) {
            return Err(bad());
        }
        let name_length = usize::from(u16_at(&directory, at + 28)?);
        let after =
            usize::from(u16_at(&directory, at + 30)?) + usize::from(u16_at(&directory, at + 32)?);
        let name = directory
            .get(at + 46..at + 46 + name_length)
            .and_then(|name| std::str::from_utf8(name).ok())
            .ok_or(Fault::Unsafe)?;
        entries.push(Entry {
            name: name.to_owned(),
            flags: u16_at(&directory, at + 8)?,
            method: u16_at(&directory, at + 10)?,
            packed: u32_at(&directory, at + 20)?,
            size: u32_at(&directory, at + 24)?,
            mode: u32_at(&directory, at + 38)? >> 16,
            offset: u32_at(&directory, at + 42)?,
        });
        at += 46 + name_length + after;
    }
    Ok(entries)
}

fn write(file: &mut File, entry: &Entry, to: &Path) -> Result<(), Fault> {
    let header = read_at(file, u64::from(entry.offset), 30)?;
    if header.get(..4) != Some(LOCAL) {
        return Err(bad());
    }
    let data = u64::from(entry.offset)
        + 30
        + u64::from(u16_at(&header, 26)?)
        + u64::from(u16_at(&header, 28)?);
    file.seek(SeekFrom::Start(data))?;
    let packed = file.take(u64::from(entry.packed));
    let mut unpacked: Box<dyn Read + '_> = if entry.method == 8 {
        Box::new(flate2::read::DeflateDecoder::new(packed))
    } else {
        Box::new(packed)
    };
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    let limit = u64::from(entry.size);
    let written = io::copy(&mut unpacked.by_ref().take(limit + 1), &mut out)?;
    if written != limit {
        return Err(bad());
    }
    Ok(())
}

/// Unpacks what lies under `root` in `archive` into `destination`, which must
/// not exist. Every entry must lie there, and `program` must be among them.
pub fn unpack(archive: &Path, destination: &Path, root: &str, program: &str) -> Result<(), Fault> {
    let mut file = File::open(archive)?;
    let entries = entries(&mut file)?;
    fs::create_dir(destination)?;
    let mut found = false;
    for entry in &entries {
        let kind = entry.mode & 0o170_000;
        let directory = entry.name.ends_with('/');
        let relative = entry.name.strip_prefix(root).ok_or(Fault::Unsafe)?;
        let plain = Path::new(relative)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
        if !plain
            || (kind != 0 && kind != if directory { 0o040_000 } else { 0o100_000 })
            || entry.flags & 1 != 0
            || !matches!(entry.method, 0 | 8)
        {
            return Err(Fault::Unsafe);
        }
        let target = destination.join(relative);
        if directory {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        write(&mut file, entry, &target)?;
        // The program and its libraries carry their exec bits in the archive.
        if entry.mode & 0o777 != 0 {
            fs::set_permissions(&target, fs::Permissions::from_mode(entry.mode & 0o777))?;
        }
        found |= relative == program;
    }
    if found { Ok(()) } else { Err(Fault::Missing) }
}

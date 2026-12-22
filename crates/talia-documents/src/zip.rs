//! The entries of a ZIP archive, checked as `yauzl` checks them for the
//! worker. Nothing is written anywhere and no name of an entry is ever a
//! path: names only key the parts held in memory.

use flate2::{Crc, Decompress, FlushDecompress, Status};

use crate::stop::{Cancel, Flow, Stop};

const BAD: Stop = Stop::Invalid("not a readable archive");

const CP437: &str = concat!(
    "\0☺☻♥♦♣♠•◘○◙♂♀♪♫☼►◄↕‼¶§▬↨↑↓→←∟↔▲▼",
    " !\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_",
    "`abcdefghijklmnopqrstuvwxyz{|}~⌂",
    "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐",
    "└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■ ",
);

fn bytes(data: &[u8], at: u64, len: u64) -> Flow<&[u8]> {
    let start = usize::try_from(at).map_err(|_| BAD)?;
    let len = usize::try_from(len).map_err(|_| BAD)?;
    data.get(start..start.checked_add(len).ok_or(BAD)?)
        .ok_or(BAD)
}

fn number(data: &[u8], at: usize, len: usize) -> Flow<u64> {
    let slice = data.get(at..at + len).ok_or(BAD)?;
    Ok(slice
        .iter()
        .rev()
        .fold(0, |sum, byte| (sum << 8) | u64::from(*byte)))
}

#[derive(Debug)]
pub(crate) struct Entry {
    pub name: String,
    pub encrypted: bool,
    method: u64,
    pub compressed: u64,
    pub uncompressed: u64,
    offset: u64,
}

pub(crate) struct Archive<'a> {
    data: &'a [u8],
    /// As the end record counts them.
    pub count: u64,
    cursor: u64,
    read: u64,
}

impl<'a> Archive<'a> {
    pub fn open(data: &'a [u8]) -> Flow<Self> {
        let size = data.len();
        let end = size.min(20 + 22 + 0xffff);
        let tail = &data[size - end..];
        let found = (0..=tail.len().saturating_sub(22))
            .rev()
            .find(|at| tail.get(*at..*at + 4) == Some(b"PK\x05\x06"))
            .filter(|_| tail.len() >= 22)
            .ok_or(BAD)?;
        let record = &tail[found..];
        let mut disk = number(record, 4, 2)?;
        let mut count = number(record, 10, 2)?;
        let mut cursor = number(record, 16, 4)?;
        if number(record, 20, 2)? != (record.len() - 22) as u64 {
            return Err(BAD);
        }
        if found >= 20 && tail.get(found - 20..found - 16) == Some(b"PK\x06\x07") {
            let at = number(tail, found - 20 + 8, 8)?;
            let zip64 = bytes(data, at, 56)?;
            if !zip64.starts_with(b"PK\x06\x06") {
                return Err(BAD);
            }
            disk = number(zip64, 16, 4)?;
            count = number(zip64, 32, 8)?;
            cursor = number(zip64, 48, 8)?;
        }
        if disk != 0 {
            return Err(BAD);
        }
        Ok(Self {
            data,
            count,
            cursor,
            read: 0,
        })
    }

    /// The next entry of the central directory.
    pub fn next_entry(&mut self) -> Flow<Option<Entry>> {
        if self.read == self.count {
            return Ok(None);
        }
        let header = bytes(self.data, self.cursor, 46)?;
        if !header.starts_with(b"PK\x01\x02") {
            return Err(BAD);
        }
        let flags = number(header, 8, 2)?;
        let method = number(header, 10, 2)?;
        let mut compressed = number(header, 20, 4)?;
        let mut uncompressed = number(header, 24, 4)?;
        let name_len = number(header, 28, 2)?;
        let extra_len = number(header, 30, 2)?;
        let comment_len = number(header, 32, 2)?;
        let mut offset = number(header, 42, 4)?;
        // Strong encryption.
        if flags & 0x40 != 0 {
            return Err(BAD);
        }
        let start = self.cursor.checked_add(46).ok_or(BAD)?;
        let rest = bytes(self.data, start, name_len + extra_len + comment_len)?;
        let raw_name = &rest[..name_len as usize];
        let mut extra = &rest[name_len as usize..(name_len + extra_len) as usize];
        let mut fields = Vec::new();
        while extra.len() >= 4 {
            let id = number(extra, 0, 2)?;
            let len = number(extra, 2, 2)? as usize;
            let body = extra.get(4..4 + len).ok_or(BAD)?;
            fields.push((id, body));
            extra = &extra[4 + len..];
        }
        let unicode = fields.iter().find_map(|(id, body)| {
            if *id != 0x7075 || body.len() < 6 || body[0] != 1 {
                return None;
            }
            let mut crc = Crc::new();
            crc.update(raw_name);
            (number(body, 1, 4).ok()? == u64::from(crc.sum()))
                .then(|| String::from_utf8_lossy(&body[5..]).into_owned())
        });
        let name = unicode.unwrap_or_else(|| {
            if flags & 0x800 != 0 {
                String::from_utf8_lossy(raw_name).into_owned()
            } else {
                raw_name
                    .iter()
                    .map(|byte| CP437.chars().nth(usize::from(*byte)).unwrap_or('?'))
                    .collect()
            }
        });
        let drive = name.len() >= 2
            && name.as_bytes()[0].is_ascii_alphabetic()
            && name.as_bytes()[1] == b':';
        if name.contains('\\')
            || name.starts_with('/')
            || drive
            || name.split('/').any(|segment| segment == "..")
        {
            return Err(BAD);
        }
        if let Some((_, body)) = fields.iter().find(|(id, _)| *id == 1) {
            let mut at = 0;
            for value in [&mut uncompressed, &mut compressed, &mut offset] {
                if *value == 0xffff_ffff {
                    *value = number(body, at, 8)?;
                    at += 8;
                }
            }
        }
        let encrypted = flags & 1 != 0;
        if method == 0 {
            let expected = uncompressed.saturating_add(if encrypted { 12 } else { 0 });
            if compressed != expected {
                return Err(BAD);
            }
        }
        self.cursor = start + name_len + extra_len + comment_len;
        self.read += 1;
        Ok(Some(Entry {
            name,
            encrypted,
            method,
            compressed,
            uncompressed,
            offset,
        }))
    }

    /// The content, which must be exactly as long as the directory says.
    /// The caller has already bounded that length.
    pub fn content(&self, entry: &Entry, cancel: &Cancel) -> Flow<Vec<u8>> {
        if entry.encrypted || !matches!(entry.method, 0 | 8) {
            return Err(BAD);
        }
        let local = bytes(self.data, entry.offset, 30)?;
        if !local.starts_with(b"PK\x03\x04") {
            return Err(BAD);
        }
        let start = entry.offset + 30 + number(local, 26, 2)? + number(local, 28, 2)?;
        let packed = bytes(self.data, start, entry.compressed)?;
        if entry.method == 0 {
            return Ok(packed.to_vec());
        }
        let size = usize::try_from(entry.uncompressed).map_err(|_| BAD)?;
        // One byte more than declared shows a stream that is too long.
        let mut out = vec![0; size + 1];
        let mut inflate = Decompress::new(false);
        loop {
            cancel.check()?;
            let read = inflate.total_in() as usize;
            let written = inflate.total_out() as usize;
            let input = &packed[read..packed.len().min(read + 0x10000)];
            let status = inflate
                .decompress(input, &mut out[written..], FlushDecompress::None)
                .map_err(|_| BAD)?;
            if inflate.total_out() as usize > size {
                return Err(BAD);
            }
            if status == Status::StreamEnd {
                break;
            }
            if inflate.total_in() as usize == read && inflate.total_out() as usize == written {
                return Err(BAD);
            }
        }
        if inflate.total_out() as usize != size {
            return Err(BAD);
        }
        out.truncate(size);
        Ok(out)
    }
}

//! SECURITY: what a release's archive holds, written into a folder of its own.
//!
//! Only plain files and folders below the one top folder are taken. A link, a device, a path that
//! leaves the folder, a second file of one name, or more than a version of talia can hold ends it.
//! Zip is read here and not by the system's program, so that both kinds go by the same rules, on
//! every computer the tests run on.
//!
//! [`Seal`] is a digest of every name, right and byte that came out of the archive. Before the
//! folder is used it has to say the same again.

use std::collections::BTreeMap;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};

use flate2::read::{DeflateDecoder, GzDecoder};
use ring::digest::{Context, SHA256, SHA256_OUTPUT_LEN};

use super::signature::TRIAL;

/// The digest of a file: SHA-256.
pub type Sum = [u8; SHA256_OUTPUT_LEN];

/// What an archive may unpack to. The app is one program of some tens of megabytes with a few
/// files beside it, on a Mac with a server inside.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub bytes: u64,
    pub entries: usize,
}

/// SECURITY: a person's app takes 1 GiB at most. Only a [`TRIAL`], which compiles in no release,
/// takes more: its programs are not optimised, and several times as large as released ones.
pub const LIMITS: Limits = Limits {
    bytes: if TRIAL { 4 << 30 } else { 1 << 30 },
    entries: 5_000,
};

/// Every name below a folder: none for a folder, for a file whether it can be run and its digest.
type Listing = BTreeMap<PathBuf, Option<(bool, Sum)>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seal(Sum);

impl Seal {
    fn over(listing: &Listing) -> Self {
        let mut all = Context::new(&SHA256);
        for (path, file) in listing {
            let name = path.as_os_str().as_encoded_bytes();
            all.update(&(name.len() as u64).to_le_bytes());
            all.update(name);
            match file {
                None => all.update(&[0]),
                Some((runs, sum)) => {
                    all.update(&[1, u8::from(*runs)]);
                    all.update(sum);
                }
            }
        }
        Self(finish(all))
    }

    /// Of a folder with nothing in it, which is never installed: for scenes.
    #[must_use]
    pub fn of_nothing() -> Self {
        Self::over(&Listing::new())
    }

    /// For the program that goes on with the update.
    #[must_use]
    pub fn to_hex(&self) -> String {
        to_hex(&self.0)
    }

    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        from_hex(text).map(Self)
    }
}

pub(super) fn to_hex(sum: &Sum) -> String {
    sum.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 64 hexadecimal digits.
pub(super) fn from_hex(text: &str) -> Option<Sum> {
    if text.len() != 2 * SHA256_OUTPUT_LEN || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut sum = [0; SHA256_OUTPUT_LEN];
    for (at, byte) in sum.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * at..2 * at + 2], 16).ok()?;
    }
    Some(sum)
}

fn finish(context: Context) -> Sum {
    let mut sum = [0; SHA256_OUTPUT_LEN];
    sum.copy_from_slice(context.finish().as_ref());
    sum
}

/// Hands what `from` gives to `to` and digests it. Ends with an error above `most` bytes.
fn copy(
    from: &mut impl Read,
    most: u64,
    mut to: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<(u64, Sum)> {
    let mut digest = Context::new(&SHA256);
    let mut block = vec![0; 1 << 16];
    let mut all = 0;
    loop {
        let read = match from.read(&mut block) {
            Ok(0) => return Ok((all, finish(digest))),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        all += read as u64;
        if all > most {
            return Err(refused("it holds more than a version of talia can"));
        }
        digest.update(&block[..read]);
        to(&block[..read])?;
    }
}

/// The SHA-256 of all of `file`, from its start.
pub(super) fn sum(file: &mut File) -> io::Result<Sum> {
    file.rewind()?;
    copy(file, u64::MAX, |_| Ok(())).map(|(_, sum)| sum)
}

fn refused(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

/// Writes below one folder.
struct Writer<'a> {
    into: &'a Path,
    top: &'a str,
    left: Limits,
    listing: Listing,
}

impl Writer<'_> {
    /// The name below `into` of what the archive calls `path`.
    fn place(&self, path: &Path) -> io::Result<PathBuf> {
        let mut parts = path.components();
        if parts.next() != Some(Component::Normal(self.top.as_ref())) {
            return Err(refused("it holds something outside of its folder"));
        }
        let mut placed = PathBuf::from(self.top);
        for part in parts {
            match part {
                Component::Normal(part) => placed.push(part),
                _ => return Err(refused("it holds a path that leaves its folder")),
            }
        }
        Ok(placed)
    }

    fn count(&mut self) -> io::Result<()> {
        let left = self.left.entries.checked_sub(1);
        self.left.entries = left.ok_or_else(|| refused("it holds more files than talia has"))?;
        Ok(())
    }

    /// The folder and those above it.
    fn folder(&mut self, path: &Path) -> io::Result<()> {
        let mut each = PathBuf::new();
        for part in path.components() {
            each.push(part);
            match self.listing.get(&each) {
                Some(None) => {}
                Some(Some(_)) => return Err(refused("it holds a file and a folder of one name")),
                None => {
                    self.count()?;
                    DirBuilder::new()
                        .mode(0o755)
                        .create(self.into.join(&each))?;
                    self.listing.insert(each.clone(), None);
                }
            }
        }
        Ok(())
    }

    fn file(&mut self, path: &Path, runs: bool, from: &mut impl Read) -> io::Result<()> {
        self.count()?;
        if let Some(folder) = path.parent() {
            self.folder(folder)?;
        }
        // Never through or over something that is there.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if runs { 0o755 } else { 0o644 })
            .open(self.into.join(path))?;
        let (size, sum) = copy(from, self.left.bytes, |bytes| file.write_all(bytes))?;
        self.left.bytes -= size;
        // Whatever the user's mask leaves: the seal says it, and others may have to run it.
        file.set_permissions(std::fs::Permissions::from_mode(if runs {
            0o755
        } else {
            0o644
        }))?;
        // On the disk before the app is replaced by it: a power failure must not leave it empty.
        file.sync_all()?;
        self.listing.insert(path.to_owned(), Some((runs, sum)));
        Ok(())
    }

    fn done(self) -> io::Result<Seal> {
        for (path, file) in &self.listing {
            if file.is_none() {
                File::open(self.into.join(path))?.sync_all()?;
            }
        }
        File::open(self.into)?.sync_all()?;
        Ok(Seal::over(&self.listing))
    }
}

/// Unpacks `file` into the new folder `into`. A `.zip` by its name, else a `.tar.gz`.
///
/// # Errors
/// When it holds anything else than files and folders below `top`, or too much.
pub fn unpack(
    file: &mut File,
    archive: &str,
    top: &str,
    into: &Path,
    limits: Limits,
) -> io::Result<Seal> {
    file.rewind()?;
    // Fails when something is there, a link too.
    DirBuilder::new().mode(0o700).create(into)?;
    let mut writer = Writer {
        into,
        top,
        left: limits,
        listing: Listing::new(),
    };
    if archive.ends_with(".zip") {
        unzip(file, &mut writer)?;
    } else {
        untar(file, &mut writer)?;
    }
    writer.done()
}

fn untar(file: &mut File, writer: &mut Writer<'_>) -> io::Result<()> {
    // Names and padding count too, before the reader keeps any of them.
    let most = writer.left.bytes.saturating_add(1 << 20);
    let mut archive = tar::Archive::new(GzDecoder::new(io::BufReader::new(file)).take(most));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path = writer.place(&entry.path()?)?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            writer.folder(&path)?;
        } else if kind.is_file() {
            let runs = entry.header().mode()? & 0o111 != 0;
            writer.file(&path, runs, &mut entry)?;
        } else {
            return Err(refused("it holds something that is no file or folder"));
        }
    }
    Ok(())
}

/// A file of a zip, as the directory at its end names it.
struct Zipped {
    name: String,
    mode: u32,
    is_deflated: bool,
    packed: u64,
    size: u64,
    /// Where its own header begins.
    at: u64,
}

fn number(bytes: &[u8], at: usize, length: usize) -> io::Result<u64> {
    let bytes = bytes.get(at..at + length);
    let bytes = bytes.ok_or_else(|| refused("it is cut"))?;
    Ok(bytes
        .iter()
        .rev()
        .fold(0, |all, byte| all << 8 | u64::from(*byte)))
}

const END: &[u8] = b"PK\x05\x06";
const NAMED: &[u8] = b"PK\x01\x02";
const HELD: &[u8] = b"PK\x03\x04";

/// The directory of a zip. None of the larger kind (zip64) is read: a release is far below it.
fn directory(file: &mut File, limits: Limits) -> io::Result<Vec<Zipped>> {
    let length = file.seek(SeekFrom::End(0))?;
    // The end's own 22 bytes, and the longest comment after them.
    let from = length.saturating_sub(22 + 0xffff);
    file.seek(SeekFrom::Start(from))?;
    let mut tail = Vec::new();
    file.take(22 + 0xffff).read_to_end(&mut tail)?;
    let end = (0..tail.len().saturating_sub(21)).rev().find(|at| {
        tail[*at..].starts_with(END)
            && number(&tail, at + 20, 2)
                .is_ok_and(|comment| at + 22 + comment as usize == tail.len())
    });
    let end = end.ok_or_else(|| refused("it is no zip"))?;
    let (count, size) = (number(&tail, end + 10, 2)?, number(&tail, end + 12, 4)?);
    let start = number(&tail, end + 16, 4)?;
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    if count == 0xffff || start == 0xffff_ffff {
        return Err(refused("it is a zip of a kind talia does not read"));
    }
    if count > limits.entries || start + size != from + end as u64 {
        return Err(refused("its directory does not fit"));
    }
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(size).read_to_end(&mut bytes)?;
    let mut at = 0;
    let mut all = Vec::with_capacity(count);
    for _ in 0..count {
        if !bytes.get(at..).is_some_and(|rest| rest.starts_with(NAMED)) {
            return Err(refused("its directory is broken"));
        }
        let field = |offset, length| number(&bytes, at + offset, length);
        let (flags, method) = (field(8, 2)?, field(10, 2)?);
        if flags & 1 != 0 || !matches!(method, 0 | 8) {
            return Err(refused("it is packed in a way talia does not read"));
        }
        let name_length = field(28, 2)? as usize;
        let name = bytes.get(at + 46..at + 46 + name_length);
        let name = name.and_then(|name| std::str::from_utf8(name).ok());
        let name = name.ok_or_else(|| refused("it holds a name that is no text"))?;
        all.push(Zipped {
            name: name.to_owned(),
            // The rights are a Unix's only where a Unix wrote them.
            mode: match field(5, 1)? {
                3 => (field(38, 4)? >> 16) as u32,
                _ => 0,
            },
            is_deflated: method == 8,
            packed: field(20, 4)?,
            size: field(24, 4)?,
            at: field(42, 4)?,
        });
        at += 46 + name_length + (field(30, 2)? + field(32, 2)?) as usize;
    }
    Ok(all)
}

fn unzip(file: &mut File, writer: &mut Writer<'_>) -> io::Result<()> {
    const KIND: u32 = 0o170_000;
    for entry in directory(file, writer.left)? {
        // What a Mac notes beside a file. A signature that needed one would not hold without it.
        let last = entry.name.trim_end_matches('/').rsplit('/').next();
        if entry.name.starts_with("__MACOSX/") || last.is_some_and(|name| name.starts_with("._")) {
            continue;
        }
        let path = writer.place(Path::new(&entry.name))?;
        let is_folder = entry.name.ends_with('/');
        let usual = if is_folder { 0o040_000 } else { 0o100_000 };
        if entry.mode & KIND != usual && entry.mode & KIND != 0 {
            return Err(refused("it holds something that is no file or folder"));
        }
        if is_folder {
            writer.folder(&path)?;
            continue;
        }
        file.seek(SeekFrom::Start(entry.at))?;
        let mut head = [0; 30];
        file.read_exact(&mut head)?;
        if !head.starts_with(HELD) {
            return Err(refused("its directory names what is not there"));
        }
        let skip = number(&head, 26, 2)? + number(&head, 28, 2)?;
        file.seek(SeekFrom::Current(skip.cast_signed()))?;
        let packed = Read::by_ref(file).take(entry.packed);
        let mut unpacked: Box<dyn Read> = if entry.is_deflated {
            Box::new(DeflateDecoder::new(packed))
        } else {
            Box::new(packed)
        };
        let runs = entry.mode & 0o111 != 0;
        let before = writer.left.bytes;
        writer.file(&path, runs, &mut unpacked)?;
        if before - writer.left.bytes != entry.size {
            return Err(refused("a file in it has another size than it says"));
        }
    }
    Ok(())
}

/// What is in the folder now.
///
/// # Errors
/// When something in it is neither file nor folder, or cannot be read.
pub fn seal(folder: &Path) -> io::Result<Seal> {
    fn walk(root: &Path, below: &Path, listing: &mut Listing) -> io::Result<()> {
        for entry in std::fs::read_dir(root.join(below))? {
            let entry = entry?;
            let path = below.join(entry.file_name());
            let about = entry.metadata()?;
            if about.is_dir() {
                listing.insert(path.clone(), None);
                walk(root, &path, listing)?;
            } else if about.is_file() {
                let mut file = File::open(root.join(&path))?;
                let runs = about.permissions().mode() & 0o111 != 0;
                listing.insert(path, Some((runs, sum(&mut file)?)));
            } else {
                return Err(refused("something in it is no file or folder"));
            }
        }
        Ok(())
    }
    let mut listing = Listing::new();
    walk(folder, Path::new(""), &mut listing)?;
    Ok(Seal::over(&listing))
}

#[cfg(test)]
mod tests {
    use flate2::Compression;
    use flate2::write::{DeflateEncoder, GzEncoder};
    use tar::EntryType;

    use super::*;

    /// A name, what it is, its rights, what it holds, and where a link leads.
    type Entry<'a> = (&'a str, EntryType, u32, &'a [u8], &'a str);

    const FILE: EntryType = EntryType::Regular;
    const FOLDER: EntryType = EntryType::Directory;

    /// Names are written as they are given, which the library itself would refuse.
    fn tar_gz(entries: &[Entry<'_>]) -> File {
        let packed = GzEncoder::new(tempfile::tempfile().unwrap(), Compression::fast());
        let mut tar = tar::Builder::new(packed);
        for (name, kind, mode, data, link) in entries {
            let mut header = tar::Header::new_gnu();
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.as_old_mut().linkname[..link.len()].copy_from_slice(link.as_bytes());
            header.set_entry_type(*kind);
            header.set_mode(*mode);
            header.set_size(data.len() as u64);
            header.set_cksum();
            tar.append(&header, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    fn zip(entries: &[Entry<'_>]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        let mut directory = Vec::new();
        let word = |number: usize| u32::try_from(number).unwrap().to_le_bytes();
        for (name, kind, mode, data, link) in entries {
            let data = if link.is_empty() {
                data
            } else {
                link.as_bytes()
            };
            let mut packed = DeflateEncoder::new(Vec::new(), Compression::fast());
            packed.write_all(data).unwrap();
            let packed = packed.finish().unwrap();
            let at = word(usize::try_from(file.stream_position().unwrap()).unwrap());
            let length = u16::try_from(name.len()).unwrap().to_le_bytes();
            let kind = match *kind {
                FILE => 0o100_000,
                FOLDER => 0o040_000,
                EntryType::Symlink => 0o120_000,
                _ => 0o020_000,
            };
            // As ditto writes them: the sizes only in the directory at the end.
            file.write_all(&[HELD, &[20, 0, 8, 0, 8, 0], &[0; 16], &length, &[0; 2]].concat())
                .unwrap();
            file.write_all(&[name.as_bytes(), &packed].concat())
                .unwrap();
            directory.extend([NAMED, &[20, 3, 20, 0, 8, 0, 8, 0], &[0; 8]].concat());
            directory.extend([word(packed.len()), word(data.len())].concat());
            directory.extend([&length[..], &[0; 8]].concat());
            directory.extend(((kind | mode) << 16).to_le_bytes());
            directory.extend([&at, name.as_bytes()].concat());
        }
        let count = u16::try_from(entries.len()).unwrap().to_le_bytes();
        let at = word(usize::try_from(file.stream_position().unwrap()).unwrap());
        file.write_all(&directory).unwrap();
        let end = [
            END,
            &[0; 4],
            &count,
            &count,
            &word(directory.len()),
            &at,
            &[0; 2],
        ]
        .concat();
        file.write_all(&end).unwrap();
        file
    }

    struct Tried {
        _home: tempfile::TempDir,
        into: PathBuf,
        done: io::Result<Seal>,
    }

    fn tried(mut file: File, archive: &str, limits: Limits) -> Tried {
        let home = tempfile::tempdir().unwrap();
        let into = home.path().join("next");
        let done = unpack(&mut file, archive, "top", &into, limits);
        Tried {
            _home: home,
            into,
            done,
        }
    }

    /// The same as a `.tar.gz` and as a `.zip`.
    fn both(entries: &[Entry<'_>], limits: Limits) -> [Tried; 2] {
        [
            tried(tar_gz(entries), "a.tar.gz", limits),
            tried(zip(entries), "a.zip", limits),
        ]
    }

    #[test]
    fn files_and_folders_come_out_with_their_right_to_run_and_no_other() {
        let entries = [
            ("top/", FOLDER, 0o700, &b""[..], ""),
            ("top/talia", FILE, 0o6755, b"program", ""),
            ("top/a/b/README.md", FILE, 0o666, b"words", ""),
        ];
        let [one, other] = both(&entries, LIMITS);
        assert_eq!(one.done.as_ref().unwrap(), other.done.as_ref().unwrap());
        for tried in [one, other] {
            let mode = |name: &str| {
                let about = tried.into.join(name).metadata().unwrap();
                about.permissions().mode() & 0o7777
            };
            assert_eq!(
                std::fs::read(tried.into.join("top/talia")).unwrap(),
                b"program"
            );
            assert_eq!(mode("top/talia"), 0o755);
            assert_eq!(mode("top/a/b/README.md"), 0o644);
            assert_eq!(mode(""), 0o700);
        }
    }

    #[test]
    fn nothing_leaves_the_folder_and_nothing_but_files_and_folders_is_made() {
        let home = tempfile::tempdir().unwrap();
        let absolute = home.path().join("out").to_str().unwrap().to_owned();
        let link = EntryType::Symlink;
        let cases: &[&[Entry<'_>]] = &[
            &[("top/../../out", FILE, 0o644, b"x", "")],
            &[("top/a/../../../out", FILE, 0o644, b"x", "")],
            &[("../out", FILE, 0o644, b"x", "")],
            &[("other/x", FILE, 0o644, b"x", "")],
            &[(&absolute, FILE, 0o644, b"x", "")],
            &[("top/x", link, 0o777, b"", "../../out")],
            &[("top/x", link, 0o777, b"", "/etc/passwd")],
            &[("top/x", link, 0o777, b"", "inside")],
            &[("top/x", EntryType::Char, 0o666, b"", "")],
            &[("top/x", EntryType::Fifo, 0o666, b"", "")],
            &[
                ("top/x", FILE, 0o644, b"1", ""),
                ("top/x", FILE, 0o644, b"2", ""),
            ],
            &[
                ("top/x", FILE, 0o644, b"1", ""),
                ("top/x/y", FILE, 0o644, b"2", ""),
            ],
        ];
        for case in cases {
            for tried in both(case, LIMITS) {
                assert!(tried.done.is_err(), "{case:?}");
                assert!(!tried.into.with_file_name("out").exists(), "{case:?}");
            }
        }
        let hard = [("top/x", EntryType::Link, 0o644, &b""[..], "/etc/passwd")];
        assert!(tried(tar_gz(&hard), "a.tar.gz", LIMITS).done.is_err());
        assert!(!home.path().join("out").exists());
    }

    #[test]
    fn it_ends_where_there_is_too_much() {
        let few = Limits {
            bytes: 1_000,
            entries: 3,
        };
        let zeros = vec![0; 4_000];
        let large = [("top/x", FILE, 0o644, &zeros[..], "")];
        let many = ["top/a", "top/b", "top/c"].map(|name| (name, FILE, 0o644, &b""[..], ""));
        for case in [&large[..], &many[..]] {
            for tried in both(case, few) {
                assert!(tried.done.is_err());
            }
        }
    }

    #[test]
    fn a_cut_archive_and_one_of_another_kind_are_refused() {
        let entries = [("top/talia", FILE, 0o755, &b"program"[..], "")];
        for (file, name) in [(tar_gz(&entries), "a.tar.gz"), (zip(&entries), "a.zip")] {
            let length = file.metadata().unwrap().len();
            for left in 0..length {
                file.set_len(length).unwrap();
                let mut copy = tempfile::tempfile().unwrap();
                let mut start = &file;
                start.rewind().unwrap();
                io::copy(&mut start.take(left), &mut copy).unwrap();
                // The last bytes of a gzip are its own check, which nothing reads after the end
                // of the tar in it; the digest of the whole file is compared before.
                if left < length - 40 || name == "a.zip" {
                    assert!(tried(copy, name, LIMITS).done.is_err(), "{name} {left}");
                }
            }
        }
        assert!(tried(tar_gz(&entries), "a.zip", LIMITS).done.is_err());
        assert!(tried(zip(&entries), "a.tar.gz", LIMITS).done.is_err());
    }

    #[test]
    fn the_seal_says_what_was_unpacked_and_nothing_changed_has_it() {
        let entries = [
            ("top/talia", FILE, 0o755, &b"program"[..], ""),
            ("top/README.md", FILE, 0o644, b"words", ""),
        ];
        let changes: [fn(&Path); 6] = [
            |top| std::fs::write(top.join("talia"), "another").unwrap(),
            |top| std::fs::remove_file(top.join("README.md")).unwrap(),
            |top| std::fs::write(top.join("more"), "").unwrap(),
            |top| std::fs::create_dir(top.join("folder")).unwrap(),
            |top| std::fs::rename(top.join("README.md"), top.join("READ")).unwrap(),
            |top| {
                let rights = std::fs::Permissions::from_mode(0o755);
                std::fs::set_permissions(top.join("README.md"), rights).unwrap();
            },
        ];
        for change in changes {
            let [tried, _] = both(&entries, LIMITS);
            let made = tried.done.unwrap();
            assert_eq!(seal(&tried.into).unwrap(), made);
            assert_eq!(Seal::from_hex(&made.to_hex()), Some(made.clone()));
            change(&tried.into.join("top"));
            assert_ne!(seal(&tried.into).unwrap(), made);
        }
        let [tried, _] = both(&entries, LIMITS);
        std::os::unix::fs::symlink("/etc/passwd", tried.into.join("top/x")).unwrap();
        assert!(seal(&tried.into).is_err());
    }

    #[test]
    fn what_a_mac_notes_beside_a_file_is_left_out() {
        let entries = [
            ("top/talia", FILE, 0o755, &b"program"[..], ""),
            ("top/._talia", FILE, 0o644, b"notes", ""),
            ("__MACOSX/top/._talia", FILE, 0o644, b"notes", ""),
        ];
        let tried = tried(zip(&entries), "a.zip", LIMITS);
        assert!(tried.done.is_ok());
        assert_eq!(
            std::fs::read_dir(tried.into.join("top")).unwrap().count(),
            1
        );
    }
}

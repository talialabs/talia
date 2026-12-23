//! SECURITY: where a download is put, checked and unpacked before anything that
//! is installed is touched. The folder is the user's alone, and goes with this,
//! however it ends.
//!
//! The file is hashed and unpacked through one handle, so what is unpacked is
//! what was checked. Nothing in the archive may leave the folder: it holds
//! files and folders below one top folder, no links and nothing else.

use std::collections::BTreeMap;
use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek as _, SeekFrom, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flate2::read::GzDecoder;
use sha2::{Digest as _, Sha256};

use crate::command::{self, APPS, Lock};
use crate::{Around, Refused, release};

/// Beside the versions, where there is room for one and programs may run.
/// `scripts/install` passes over it; `talia uninstall` removes one that is left.
pub(crate) const NAME: &str = ".fetching";
const ARCHIVE: &str = "download.tar.gz";
const PACKAGE: &str = "package";
pub(crate) const PARTS: [&str; 2] = [ARCHIVE, PACKAGE];

/// What an archive may unpack to. A package has 200 to 300 MB in 1,500 files.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub bytes: u64,
    pub entries: u64,
}

pub(crate) const LIMITS: Limits = Limits {
    bytes: 2 << 30,
    entries: 50_000,
};

/// The folder, for as long as this is held.
pub(crate) struct Staging {
    folder: PathBuf,
    /// After the folder, so that it is let go of when that is gone.
    pub(crate) lock: Lock,
    given_up: Arc<AtomicBool>,
}

impl Staging {
    pub(crate) fn new(around: &Around) -> Result<Self, Refused> {
        let apps = around.home.join(APPS);
        let failed = |error: io::Error| {
            Refused(format!(
                "Could not make a folder for the download in {}: {error}",
                apps.display()
            ))
        };
        let lock = command::lock(around)?;
        let folder = apps.join(NAME);
        // Of one that was killed: nobody else has the lock.
        match std::fs::symlink_metadata(&folder) {
            Ok(about) if about.is_dir() => std::fs::remove_dir_all(&folder).map_err(failed)?,
            Ok(_) => std::fs::remove_file(&folder).map_err(failed)?,
            Err(_) => {}
        }
        // Fails when something is there after all.
        let mut private = DirBuilder::new();
        private.mode(0o700).create(&folder).map_err(failed)?;
        Ok(Self {
            folder,
            lock,
            given_up: Arc::default(),
        })
    }

    /// Refuses when the disk of the folder has less than `needs` bytes free.
    pub(crate) fn check_room(&self, needs: u64) -> Result<(), String> {
        // A disk that does not say is not refused for.
        let Ok(space) = rustix::fs::statvfs(&self.folder) else {
            return Ok(());
        };
        // Their types differ between Linux and macOS.
        #[allow(clippy::useless_conversion)]
        let (blocks, size) = (u64::from(space.f_bavail), u64::from(space.f_frsize));
        let free = blocks.saturating_mul(size);
        if free >= needs {
            return Ok(());
        }
        Err(format!(
            "{} has {} free, and the update needs about {}",
            self.folder.display(),
            talia_store::format_bytes(free),
            talia_store::format_bytes(needs)
        ))
    }

    /// The file for the download, empty.
    pub(crate) fn archive(&self) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.folder.join(ARCHIVE))
    }

    /// The SHA-256 of all of `file`, in hex.
    pub(crate) async fn hash(&self, file: File) -> io::Result<(File, String)> {
        self.work(move |given_up| {
            let mut file = file;
            file.seek(SeekFrom::Start(0))?;
            let digest = digest(&mut file, || stop_if(given_up))?;
            Ok((file, digest))
        })
        .await
    }

    /// Unpacks `file`, whose files are all below `top`. Gives the folder they
    /// are in now.
    pub(crate) async fn unpack(
        &self,
        file: File,
        top: &str,
        limits: Limits,
    ) -> io::Result<PathBuf> {
        let (into, top) = (self.folder.join(PACKAGE), top.to_owned());
        self.work(move |given_up| {
            let mut file = file;
            file.seek(SeekFrom::Start(0))?;
            unpack(file, &top, &into, limits, given_up)?;
            Ok(into)
        })
        .await
    }

    /// Does what blocks on a thread of its own. When this is dropped meanwhile
    /// it stops, and the folder goes for good.
    async fn work<T: Send + 'static>(
        &self,
        what: impl FnOnce(&AtomicBool) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        let (given_up, folder) = (Arc::clone(&self.given_up), self.folder.clone());
        let worked = tokio::task::spawn_blocking(move || {
            let worked = what(&given_up);
            // Whoever gave up has removed it already, and this may have made
            // some of it again.
            if given_up.load(Ordering::SeqCst) {
                let _ = std::fs::remove_dir_all(folder);
            }
            worked
        });
        worked.await.map_err(io::Error::other)?
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        self.given_up.store(true, Ordering::SeqCst);
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn stop_if(given_up: &AtomicBool) -> io::Result<()> {
    if given_up.load(Ordering::SeqCst) {
        return Err(io::Error::other("given up"));
    }
    Ok(())
}

/// The SHA-256 of `file` from where it is read, in hex.
fn digest(file: &mut File, given_up: impl Fn() -> io::Result<()>) -> io::Result<String> {
    let mut hash = Sha256::new();
    let mut block = vec![0; 1 << 16];
    loop {
        given_up()?;
        let read = file.read(&mut block)?;
        if read == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&block[..read]);
    }
}

/// The SHA-256 of every file below `folder`, by its path from there. With
/// `sync` all of it is on the disk afterwards.
pub(crate) fn digests(folder: &Path, sync: bool) -> io::Result<BTreeMap<String, String>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(below) = folders.pop() {
        for entry in std::fs::read_dir(&below)? {
            let path = entry?.path();
            let about = path.symlink_metadata()?;
            if about.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path.strip_prefix(folder).ok().and_then(Path::to_str);
            let name = name.filter(|_| about.is_file());
            let name = name.ok_or_else(|| refused("a package has only files and folders"))?;
            let mut file = File::open(&path)?;
            found.insert(name.to_owned(), digest(&mut file, || Ok(()))?);
            if sync {
                file.sync_all()?;
            }
        }
        if sync {
            File::open(&below)?.sync_all()?;
        }
    }
    Ok(found)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn refused(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

/// Where the entry `path` goes below `into`: plain names below `top` only.
fn place(path: &Path, top: &str, into: &Path) -> io::Result<PathBuf> {
    let mut parts = path.components();
    if parts.next() != Some(Component::Normal(top.as_ref())) {
        return Err(refused(&format!("it holds something outside of {top}")));
    }
    let mut placed = into.to_owned();
    for part in parts {
        match part {
            Component::Normal(part) => placed.push(part),
            _ => return Err(refused("it holds a path that leaves its folder")),
        }
    }
    Ok(placed)
}

fn unpack(
    file: File,
    top: &str,
    into: &Path,
    limits: Limits,
    given_up: &AtomicBool,
) -> io::Result<()> {
    let too_much = || refused("it holds more than a version of talia can");
    // The names and sizes in it count, too, before the reader keeps any.
    let whole = GzDecoder::new(io::BufReader::new(file)).take(limits.bytes);
    let mut archive = tar::Archive::new(whole);
    let mut folders = DirBuilder::new();
    folders.mode(0o755);
    // Not what is above it, should that be gone.
    folders.create(into)?;
    folders.recursive(true);
    let (mut bytes, mut entries) = (0, 0);
    for entry in archive.entries()? {
        stop_if(given_up)?;
        entries += 1;
        if entries > limits.entries {
            return Err(too_much());
        }
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        let path = place(&entry.path()?, top, into)?;
        if kind.is_dir() {
            folders.create(&path)?;
            continue;
        }
        if !kind.is_file() {
            return Err(refused("it holds something that is no file or folder"));
        }
        if let Some(folder) = path.parent() {
            folders.create(folder)?;
        }
        let runs = entry.header().mode()? & 0o111 != 0;
        // Never through or over something that is there.
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(if runs { 0o755 } else { 0o644 })
            .open(&path)?;
        let room = limits.bytes - bytes;
        if entry.size() > room {
            return Err(too_much());
        }
        let mut block = vec![0; 1 << 16];
        loop {
            stop_if(given_up)?;
            let read = entry.read(&mut block)?;
            if read == 0 {
                break;
            }
            file.write_all(&block[..read])?;
            bytes += read as u64;
        }
    }
    Ok(())
}

/// The machine that a program is for, when it says so: the system and the
/// processor, by Rust's names.
fn made_for(start: &[u8]) -> Option<(&'static str, &'static str)> {
    let number = |at: usize| {
        let bytes = start.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    if start.starts_with(b"\x7fELF") {
        return Some(match number(18)? & 0xffff {
            62 => ("linux", "x86_64"),
            183 => ("linux", "aarch64"),
            _ => ("linux", "another processor"),
        });
    }
    // 64 bits, and a file for several processors, which talia has none of.
    match number(0)? {
        0xfeed_facf => Some(match number(4)? {
            0x0100_000c => ("macos", "aarch64"),
            0x0100_0007 => ("macos", "x86_64"),
            _ => ("macos", "another processor"),
        }),
        0xbeba_feca => Some(("macos", "several processors")),
        _ => None,
    }
}

/// Refuses a package that is not of this release or not for this machine. One
/// that says nothing of a machine is left to `scripts/install`, which runs it.
pub(crate) fn check(folder: &Path, version: &str, platform: &str) -> Result<(), String> {
    let text = std::fs::read_to_string(folder.join("VERSION"))
        .map_err(|error| format!("its VERSION could not be read: {error}"))?;
    if !text.starts_with("talia ") {
        return Err("its VERSION is not one of talia".to_owned());
    }
    match release::of_package(&text) {
        Some(named) if named == version => {}
        Some(named) => return Err(format!("it holds version {named}")),
        None => return Err("it does not name the release it is of".to_owned()),
    }
    let mut start = Vec::new();
    File::open(folder.join("talia"))
        .and_then(|file| file.take(64).read_to_end(&mut start))
        .map_err(|error| format!("its program could not be read: {error}"))?;
    match made_for(&start) {
        Some((os, arch)) if release::platform(os, arch) != Some(platform) => {
            Err(format!("its program is for {os} on {arch}"))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, EntryType, Header};

    use super::*;

    type Entry<'a> = (&'a str, EntryType, &'a [u8], &'a str);

    /// An archive whose names are written as they are given, which the library
    /// itself would refuse.
    fn archive(entries: &[Entry<'_>]) -> File {
        let mut tar = Builder::new(GzEncoder::new(
            tempfile::tempfile().unwrap(),
            Compression::fast(),
        ));
        for (name, kind, data, link) in entries {
            let mut header = Header::new_gnu();
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.as_old_mut().linkname[..link.len()].copy_from_slice(link.as_bytes());
            header.set_entry_type(*kind);
            header.set_mode(0o4755);
            header.set_size(data.len() as u64);
            header.set_cksum();
            tar.append(&header, *data).unwrap();
        }
        let mut file = tar.into_inner().unwrap().finish().unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        file
    }

    fn tried(entries: &[Entry<'_>], limits: Limits) -> (tempfile::TempDir, io::Result<()>) {
        let dir = tempfile::tempdir().unwrap();
        let into = dir.path().join("in/package");
        let never = AtomicBool::new(false);
        // The folder of a download that somebody removed is not made again.
        assert!(unpack(archive(entries), "top", &into, limits, &never).is_err());
        assert!(!dir.path().join("in").exists());
        std::fs::create_dir(dir.path().join("in")).unwrap();
        let done = unpack(archive(entries), "top", &into, limits, &never);
        (dir, done)
    }

    #[test]
    fn nothing_in_an_archive_leaves_its_folder() {
        let file = EntryType::Regular;
        let fine: Entry<'_> = ("top/a/b", file, b"text", "");
        let (dir, done) = tried(&[("top/", EntryType::Directory, b"", ""), fine], LIMITS);
        done.unwrap();
        let placed = dir.path().join("in/package/a/b");
        assert_eq!(std::fs::read_to_string(&placed).unwrap(), "text");
        let mode = std::os::unix::fs::MetadataExt::mode(&placed.metadata().unwrap());
        assert_eq!(mode & 0o7000, 0);

        for (wrong, why) in [
            (("top/../../x", file, &b"x"[..], ""), "leaves its folder"),
            (("../x", file, b"x", ""), "outside of top"),
            (("/x", file, b"x", ""), "outside of top"),
            (("other/x", file, b"x", ""), "outside of top"),
            (("x", file, b"x", ""), "outside of top"),
            (("top/x", EntryType::Symlink, b"", "/"), "no file or folder"),
            (("top/x", EntryType::Link, b"", "top/a/b"), "no file or"),
            (("top/x", EntryType::Fifo, b"", ""), "no file or folder"),
            (("top/x", EntryType::Char, b"", ""), "no file or folder"),
            (("top/a/b", file, b"again", ""), "exists"),
            (("top/a/b/c", file, b"below a file", ""), "exists"),
        ] {
            let (dir, done) = tried(&[fine, wrong], LIMITS);
            let error = done.unwrap_err().to_string();
            assert!(error.contains(why), "{}: {error}", wrong.0);
            let there: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
            assert_eq!(there.len(), 1, "{}", wrong.0);
            let there: Vec<_> = std::fs::read_dir(dir.path().join("in")).unwrap().collect();
            assert_eq!(there.len(), 1, "{}", wrong.0);
        }
    }

    #[test]
    fn an_archive_that_unpacks_to_too_much_is_refused() {
        let zeros = vec![0; 1 << 20];
        let large: Entry<'_> = ("top/zeros", EntryType::Regular, &zeros, "");
        for (bytes, entries) in [(1 << 19, 10), ((1 << 20) + 100, 10), (1 << 30, 0)] {
            let (_dir, done) = tried(&[large], Limits { bytes, entries });
            assert!(done.is_err(), "{bytes} {entries}");
        }
        let limits = Limits {
            bytes: 2 << 20,
            entries: 1,
        };
        tried(&[large], limits).1.unwrap();
    }

    #[test]
    fn a_program_says_which_machine_it_is_for() {
        let own = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        let os = std::env::consts::OS;
        assert_eq!(made_for(&own[..64]), Some((os, std::env::consts::ARCH)));
        let mac = [0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0, 0, 1];
        assert_eq!(made_for(&mac), Some(("macos", "aarch64")));
        assert_eq!(made_for(b"#!/bin/sh\necho"), None);
        assert_eq!(made_for(b""), None);

        let folder = tempfile::tempdir().unwrap();
        let at = folder.path();
        std::fs::write(at.join("VERSION"), "talia 1111111\nrelease 0.2.0\n").unwrap();
        std::fs::write(at.join("talia"), mac).unwrap();
        check(at, "0.2.0", "macos-arm64").unwrap();
        let other = check(at, "0.2.0", "linux-x64").unwrap_err();
        assert!(other.contains("macos on aarch64"), "{other}");
        let older = check(at, "0.2.1", "macos-arm64").unwrap_err();
        assert!(older.contains("holds version 0.2.0"), "{older}");
    }
}

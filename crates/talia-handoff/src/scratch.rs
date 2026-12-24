//! The files of a thread without a project, as one tar archive
//! (`HandoffScratch.ts`). Both sides hold the same limits, so an archive of the
//! other machine can put only plain files and folders into the folder made for
//! it.

use std::collections::HashSet;
use std::fs;
use std::io::{Cursor, Read as _, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _, OpenOptionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ignore::Match;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use talia_kernel::AgentToolFailure;

use crate::refusal::Refusal;

pub(crate) const MAX_BYTES: u64 = 50 * 1024 * 1024;
const MAX_ENTRIES: usize = 10_000;
/// The first bytes of every archive: the folder itself.
const ROOT: &[u8] = b"./";

fn too_large() -> Refusal {
    Refusal::refused("The No project folder exceeds the move limit of 50 MiB or 10,000 entries.")
}

fn unsupported() -> Refusal {
    Refusal::refused("A No project move cannot include links or special files.")
}

fn unreadable() -> Refusal {
    Refusal::failed("Could not read the No project folder.")
}

fn unpackable() -> Refusal {
    Refusal::failed("Could not pack the No project folder.")
}

fn invalid_name(name: &str) -> bool {
    matches!(name, "" | "." | "..")
        || name.eq_ignore_ascii_case(".git")
        || name.contains(['\\', ':'])
}

/// What a `.gitignore` above an entry, or beside it, says of it.
fn ignored(rules: &[Gitignore], path: &Path, directory: bool) -> bool {
    for rule in rules.iter().rev() {
        match rule.matched(path, directory) {
            Match::Ignore(_) => return true,
            Match::Whitelist(_) => return false,
            Match::None => {}
        }
    }
    false
}

struct Entry {
    relative: String,
    directory: bool,
}

/// Every entry to take, parents before what is in them.
fn listed(folder: &Path) -> Result<Vec<Entry>, Refusal> {
    let mut entries: Vec<Entry> = Vec::new();
    let mut bytes = 0_u64;
    let mut pending = vec![(String::new(), Vec::<Gitignore>::new())];
    while let Some((dir, mut rules)) = pending.pop() {
        let here = folder.join(&dir);
        let read = fs::read_dir(&here).map_err(|_| unreadable())?;
        let found: Vec<_> = read.collect::<Result<_, _>>().map_err(|_| unreadable())?;
        let gitignore = here.join(".gitignore");
        if let Ok(metadata) = fs::symlink_metadata(&gitignore)
            && metadata.is_file()
        {
            if metadata.len() > MAX_BYTES {
                return Err(too_large());
            }
            let text = fs::read_to_string(&gitignore).map_err(|_| unreadable())?;
            let mut builder = GitignoreBuilder::new(&here);
            for line in text.lines() {
                // A line git cannot read either ignores nothing.
                let _ = builder.add_line(None, line);
            }
            rules.push(builder.build().map_err(|_| unreadable())?);
        }
        let mut found: Vec<_> = found
            .into_iter()
            .map(|entry| (entry.file_name(), entry.file_type()))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in found {
            let kind = kind.map_err(|_| unreadable())?;
            let path = here.join(&name);
            let Some(name) = name.to_str() else {
                return Err(unreadable());
            };
            let relative = if dir.is_empty() {
                name.to_owned()
            } else {
                format!("{dir}/{name}")
            };
            let directory = kind.is_dir();
            if ignored(&rules, &path, directory)
                || name == "node_modules"
                || name == ".env"
                || name.starts_with(".env.")
            {
                continue;
            }
            if invalid_name(name) {
                return Err(Refusal::refused(format!(
                    "Cannot move \"{relative}\". No project moves exclude Git repositories and names with colons or backslashes."
                )));
            }
            if !directory && !kind.is_file() {
                return Err(unsupported());
            }
            if directory {
                pending.push((relative.clone(), rules.clone()));
            } else {
                bytes += fs::symlink_metadata(&path).map_err(|_| unreadable())?.len();
            }
            if bytes > MAX_BYTES || entries.len() >= MAX_ENTRIES {
                return Err(too_large());
            }
            entries.push(Entry {
                relative,
                directory,
            });
        }
    }
    Ok(entries)
}

fn header(kind: tar::EntryType, size: u64, mode: u32) -> tar::Header {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(kind);
    header.set_size(size);
    header.set_mode(mode & 0o777);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header
}

/// The date of last change. One before 1970 is written by hand, in the base
/// 256 the other side reads: the crate would write a huge number.
fn stamp(header: &mut tar::Header, seconds: i64) {
    match u64::try_from(seconds) {
        Ok(seconds) => header.set_mtime(seconds),
        Err(_) => {
            let field = &mut header.as_old_mut().mtime;
            field[..4].fill(0xff);
            field[4..].copy_from_slice(&seconds.to_be_bytes());
        }
    }
}

/// Dates an unpacked file or folder. A date that cannot be set is no error.
fn set_date(file: &fs::File, seconds: Option<i64>) {
    let time: Option<SystemTime> = seconds.and_then(|seconds| {
        let span = Duration::from_secs(seconds.unsigned_abs());
        if seconds < 0 {
            UNIX_EPOCH.checked_sub(span)
        } else {
            UNIX_EPOCH.checked_add(span)
        }
    });
    if let Some(time) = time {
        let _ = file.set_times(fs::FileTimes::new().set_modified(time));
    }
}

fn archive(folder: &Path) -> Result<Vec<u8>, Refusal> {
    let entries = listed(folder)?;
    let mut builder = tar::Builder::new(Vec::new());
    // Written by hand: the builder would drop the "./".
    let mut root = header(tar::EntryType::Directory, 0, 0o755);
    if let Some(name) = root.as_old_mut().name.get_mut(..ROOT.len()) {
        name.copy_from_slice(ROOT);
    }
    root.set_cksum();
    builder
        .append(&root, std::io::empty())
        .map_err(|_| unpackable())?;
    let mut bytes = 0_u64;
    for entry in entries {
        let path = folder.join(&entry.relative);
        let mut options = fs::OpenOptions::new();
        // A link put here since it was listed is not followed.
        options
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(&path).map_err(|_| unreadable())?;
        let metadata = file.metadata().map_err(|_| unreadable())?;
        if entry.directory {
            if !metadata.is_dir() {
                return Err(unsupported());
            }
            let mut header = header(tar::EntryType::Directory, 0, metadata.mode());
            stamp(&mut header, metadata.mtime());
            builder
                .append_data(&mut header, &entry.relative, std::io::empty())
                .map_err(|_| unpackable())?;
            continue;
        }
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(unsupported());
        }
        let mut content = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut content)
            .map_err(|_| unreadable())?;
        bytes += content.len() as u64;
        if bytes > MAX_BYTES {
            return Err(too_large());
        }
        let size = content.len() as u64;
        let mut header = header(tar::EntryType::Regular, size, metadata.mode());
        stamp(&mut header, metadata.mtime());
        builder
            .append_data(&mut header, &entry.relative, content.as_slice())
            .map_err(|_| unpackable())?;
    }
    let archive = builder.into_inner().map_err(|_| unpackable())?;
    if archive.len() as u64 > MAX_BYTES {
        return Err(too_large());
    }
    Ok(archive)
}

/// Packs `folder`, which must be a folder of its own directly in `root`: never
/// the shared scratch root, a link put in its place or another workspace. An
/// imported thread has its folder in `imported`, that of the other server.
pub(crate) async fn pack(
    root: String,
    imported: Option<PathBuf>,
    folder: Option<String>,
) -> Result<Vec<u8>, Refusal> {
    let work = move || {
        let own = folder.map(PathBuf::from).filter(|folder| {
            let straight = !folder.components().any(|it| it == Component::ParentDir);
            let theirs = || {
                let parent = fs::canonicalize(folder.parent()?).ok()?;
                let imported = fs::canonicalize(imported.as_ref()?).ok()?;
                Some(parent == imported)
            };
            straight
                && (folder.parent() == Some(Path::new(&root)) || theirs() == Some(true))
                && fs::symlink_metadata(folder).is_ok_and(|it| it.is_dir())
        });
        let Some(folder) = own else {
            return Err(Refusal::refused(
                "This thread needs its own No project folder to move.",
            ));
        };
        archive(&folder)
    };
    let packed = tokio::task::spawn_blocking(work).await;
    packed.map_err(|_| unpackable())?
}

fn unsafe_archive() -> AgentToolFailure {
    AgentToolFailure {
        code: "invalid_request",
        message: "The No project folder could not be unpacked safely.".to_owned(),
    }
}

/// Every name below `folder`.
fn walk(folder: &Path, below: &str, names: &mut HashSet<String>) -> std::io::Result<()> {
    for entry in fs::read_dir(folder.join(below))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = if below.is_empty() {
            name
        } else {
            format!("{below}/{name}")
        };
        if entry.file_type()?.is_dir() {
            walk(folder, &relative, names)?;
        }
        names.insert(relative);
    }
    Ok(())
}

fn extract(bytes: &[u8], folder: &Path) -> Result<(), AgentToolFailure> {
    // An archive begins with its "./" folder, which no compressed one does.
    if bytes.len() as u64 > MAX_BYTES || !bytes.starts_with(ROOT) {
        return Err(unsafe_archive());
    }
    let mut archive = tar::Archive::new(Cursor::new(bytes));
    let mut paths: HashSet<String> = HashSet::new();
    let mut total = 0_u64;
    let mut folders = Vec::new();
    for entry in archive.entries().map_err(|_| unsafe_archive())? {
        let mut entry = entry.map_err(|_| unsafe_archive())?;
        let kind = entry.header().entry_type();
        let name = String::from_utf8(entry.path_bytes().into_owned());
        let name = name.map_err(|_| unsafe_archive())?;
        if name == "./" && kind.is_dir() {
            continue;
        }
        let relative = name.strip_prefix("./").unwrap_or(&name);
        let relative = relative.strip_suffix('/').unwrap_or(relative).to_owned();
        let mode = entry.header().mode().map_err(|_| unsafe_archive())?;
        // Upstream's folders carry none; a field that cannot be read sets none.
        let modified = entry.header().mtime().ok().map(u64::cast_signed);
        total = total.saturating_add(entry.size());
        // `Regular` and `Directory` only: no link, device or sparse file.
        let plain = matches!(kind, tar::EntryType::Regular | tar::EntryType::Directory);
        if !plain
            || mode & 0o7000 != 0
            || relative.split('/').any(invalid_name)
            || relative.contains('\0')
            || paths.contains(&relative)
            || paths.len() >= MAX_ENTRIES
            || total > MAX_BYTES
        {
            return Err(unsafe_archive());
        }
        let path = folder.join(&relative);
        // Its folder came first and was made here: no link stands in the way.
        let parent = relative.rsplit_once('/').map(|(parent, _)| parent);
        if parent.is_some_and(|parent| !paths.contains(parent)) {
            return Err(unsafe_archive());
        }
        if kind.is_dir() {
            fs::DirBuilder::new()
                .mode(mode & 0o777 | 0o700)
                .create(&path)
                .map_err(|_| unsafe_archive())?;
            folders.push((path, modified));
        } else {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode & 0o777)
                .open(&path)
                .map_err(|_| unsafe_archive())?;
            let mut content = Vec::new();
            entry
                .read_to_end(&mut content)
                .map_err(|_| unsafe_archive())?;
            file.write_all(&content).map_err(|_| unsafe_archive())?;
            set_date(&file, modified);
        }
        paths.insert(relative);
    }
    // The file system here decides which names collide. Every entry must survive.
    let mut written = HashSet::new();
    walk(folder, "", &mut written).map_err(|_| unsafe_archive())?;
    if written != paths {
        return Err(AgentToolFailure {
            code: "invalid_request",
            message: "The destination cannot preserve all file names in this folder. Check for names that differ only by case.".to_owned(),
        });
    }
    // Last: what is put into a folder dates it anew.
    for (path, modified) in folders {
        let mut options = fs::OpenOptions::new();
        options
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW);
        if let Ok(folder) = options.open(path) {
            set_date(&folder, modified);
        }
    }
    Ok(())
}

/// Unpacks an archive of the other machine into an empty folder made for it.
pub(crate) async fn unpack(file: PathBuf, folder: PathBuf) -> Result<(), AgentToolFailure> {
    let work = move || {
        let size = fs::metadata(&file).map_err(|_| unsafe_archive())?.len();
        if size > MAX_BYTES {
            return Err(unsafe_archive());
        }
        let bytes = fs::read(&file).map_err(|_| unsafe_archive())?;
        extract(&bytes, &folder)
    };
    let unpacked = tokio::task::spawn_blocking(work).await;
    unpacked.map_err(|_| unsafe_archive())?
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt as _, symlink};

    use super::*;

    fn write(folder: &Path, name: &str, text: &str) {
        let path = folder.join(name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names = HashSet::new();
        walk(folder, "", &mut names).unwrap();
        let mut names: Vec<_> = names.into_iter().collect();
        names.sort();
        names
    }

    /// An archive with the entries given: name, kind, content.
    fn forged(entries: &[(&str, tar::EntryType, &str)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut root = header(tar::EntryType::Directory, 0, 0o755);
        root.as_old_mut().name[..2].copy_from_slice(ROOT);
        root.set_cksum();
        builder.append(&root, std::io::empty()).unwrap();
        for (name, kind, content) in entries {
            let mut entry = header(*kind, content.len() as u64, 0o644);
            // The builder refuses such names; the other machine may not.
            entry.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            entry.set_cksum();
            builder.append(&entry, content.as_bytes()).unwrap();
        }
        builder.into_inner().unwrap()
    }

    #[tokio::test]
    async fn a_folder_arrives_without_what_it_ignores() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("thread");
        write(&source, ".gitignore", "*.log\nbuild/\n");
        write(&source, "kept.txt", "kept");
        write(&source, "sub/.gitignore", "!keep.log\n");
        write(&source, "sub/keep.log", "kept too");
        write(&source, "sub/other.log", "no");
        write(&source, "build/out", "no");
        write(&source, "node_modules/x/y", "no");
        write(&source, ".env", "no");
        write(&source, ".env.local", "no");
        fs::create_dir(source.join("empty")).unwrap();
        write(&source, "run.sh", "#!/bin/sh\n");
        fs::set_permissions(source.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        let long = format!("{}/{}", "d".repeat(80), "f".repeat(80));
        write(&source, &long, "far");

        let folder = source.to_str().unwrap().to_owned();
        let packed = pack(root.path().to_str().unwrap().to_owned(), None, Some(folder))
            .await
            .unwrap();
        assert!(packed.starts_with(ROOT));
        let target = tempfile::tempdir().unwrap();
        extract(&packed, target.path()).unwrap();
        let mut expected = vec![
            ".gitignore".to_owned(),
            "d".repeat(80),
            long.clone(),
            "empty".to_owned(),
            "kept.txt".to_owned(),
            "run.sh".to_owned(),
            "sub".to_owned(),
            "sub/.gitignore".to_owned(),
            "sub/keep.log".to_owned(),
        ];
        expected.sort();
        assert_eq!(names(target.path()), expected);
        assert_eq!(fs::read_to_string(target.path().join(long)).unwrap(), "far");
        let mode = fs::metadata(target.path().join("run.sh")).unwrap().mode();
        assert_eq!(mode & 0o100, 0o100);
    }

    #[tokio::test]
    async fn links_repositories_and_other_folders_stay() {
        let root = tempfile::tempdir().unwrap();
        let top = root.path().to_str().unwrap().to_owned();
        let source = root.path().join("thread");
        write(&source, "a", "a");
        let folder = || Some(source.to_str().unwrap().to_owned());

        symlink("/etc/passwd", source.join("link")).unwrap();
        let refused = pack(top.clone(), None, folder()).await.unwrap_err();
        assert_eq!(refused.message, unsupported().message);
        fs::remove_file(source.join("link")).unwrap();

        fs::hard_link(source.join("a"), source.join("b")).unwrap();
        let refused = pack(top.clone(), None, folder()).await.unwrap_err();
        assert_eq!(refused.message, unsupported().message);
        fs::remove_file(source.join("b")).unwrap();

        write(&source, ".git/HEAD", "ref");
        let refused = pack(top.clone(), None, folder()).await.unwrap_err();
        assert!(refused.message.starts_with("Cannot move \".git\""));
        fs::remove_dir_all(source.join(".git")).unwrap();

        let own = "This thread needs its own No project folder to move.";
        for other in [
            top.clone(),
            format!("{top}/.."),
            format!("{top}/thread/inner"),
        ] {
            let refused = pack(top.clone(), None, Some(other)).await.unwrap_err();
            assert_eq!(refused.message, own);
        }

        // In the home it was imported from, also by the name of a link to that.
        let theirs = tempfile::tempdir().unwrap();
        let (home, link) = (theirs.path().join("home"), theirs.path().join("link"));
        write(&home, "scratch/thread/a", "a");
        write(&home, "worktrees/thread/a", "a");
        symlink(&home, &link).unwrap();
        for (folder, packs) in [
            (home.join("scratch/thread"), true),
            (link.join("scratch/thread"), true),
            (home.join("scratch"), false),
            (home.join("worktrees/thread"), false),
        ] {
            let folder = Some(folder.to_str().unwrap().to_owned());
            let packed = pack(top.clone(), Some(home.join("scratch")), folder.clone()).await;
            assert_eq!(packed.is_ok(), packs, "{folder:?}");
        }

        symlink(&source, root.path().join("alias")).unwrap();
        let refused = pack(top.clone(), None, Some(format!("{top}/alias")))
            .await
            .unwrap_err();
        assert_eq!(refused.message, own);
    }

    fn date(folder: &Path, name: &str) -> i64 {
        fs::symlink_metadata(folder.join(name)).unwrap().mtime()
    }

    #[tokio::test]
    async fn files_and_folders_keep_their_dates() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("thread");
        write(&source, "old", "old");
        write(&source, "sub/before-1970", "older");
        write(&source, "sub/far", "later");
        fs::create_dir(source.join("sub/empty")).unwrap();
        // Folders last, deepest first: what is put into one dates it anew.
        let dates = [
            ("old", 1_000_000_000),
            ("sub/before-1970", -86_400),
            ("sub/far", 10_000_000_000),
            ("sub/empty", 1_100_000_000),
            ("sub", 1_200_000_000),
        ];
        for (name, seconds) in dates {
            let file = fs::File::open(source.join(name)).unwrap();
            set_date(&file, Some(seconds));
        }
        // What the disk holds of each, which for the far one may be less.
        let held = dates.map(|(name, _)| (name, date(&source, name)));
        assert_eq!(held[1].1, -86_400);

        let folder = source.to_str().unwrap().to_owned();
        let packed = pack(root.path().to_str().unwrap().to_owned(), None, Some(folder))
            .await
            .unwrap();
        let target = tempfile::tempdir().unwrap();
        extract(&packed, target.path()).unwrap();
        let arrived = dates.map(|(name, _)| (name, date(target.path(), name)));
        assert_eq!(arrived, held);
    }

    /// Recorded from upstream's `pack` (`tests/upstream/scratch.mjs`).
    #[test]
    fn an_upstream_archive_keeps_the_dates_of_its_files() {
        let archive = include_bytes!("../tests/upstream/expected/scratch.tar");
        let target = tempfile::tempdir().unwrap();
        extract(archive, target.path()).unwrap();
        for (name, seconds) in [
            ("old", 1_000_000_000),
            ("sub/before-1970", -86_400),
            ("sub/ünï", 1_100_000_000),
        ] {
            assert_eq!(date(target.path(), name), seconds, "{name}");
        }
        // Upstream writes no date for a folder, so it stays as made.
        assert!(date(target.path(), "sub") > 1_300_000_000);
    }

    #[test]
    fn odd_dates_fail_nothing() {
        let fields: [[u8; 12]; 5] = [
            [0; 12],
            *b"00000000000\0",
            *b"not a date!\0",
            [0xff; 12],
            [
                0x80, 0, 0, 0, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
            ],
        ];
        for field in fields {
            let mut builder = tar::Builder::new(Vec::new());
            let mut root = header(tar::EntryType::Directory, 0, 0o755);
            root.as_old_mut().name[..2].copy_from_slice(ROOT);
            root.set_cksum();
            builder.append(&root, std::io::empty()).unwrap();
            for (name, kind) in [
                ("dir", tar::EntryType::Directory),
                ("file", tar::EntryType::Regular),
            ] {
                let mut entry = header(kind, 0, 0o755);
                entry.as_old_mut().mtime = field;
                builder
                    .append_data(&mut entry, name, std::io::empty())
                    .unwrap();
            }
            let target = tempfile::tempdir().unwrap();
            extract(&builder.into_inner().unwrap(), target.path()).unwrap();
            assert_eq!(names(target.path()), ["dir", "file"], "{field:?}");
        }
    }

    #[test]
    fn a_forged_archive_writes_nothing_outside_its_folder() {
        use tar::EntryType as Kind;
        let outside = tempfile::tempdir().unwrap();
        let cases: &[&[(&str, Kind, &str)]] = &[
            &[("../escape", Kind::Regular, "x")],
            &[("/absolute", Kind::Regular, "x")],
            &[("a/../../escape", Kind::Regular, "x")],
            &[(".git/config", Kind::Regular, "x")],
            &[("link", Kind::Symlink, "")],
            &[("link", Kind::Link, "")],
            &[("pipe", Kind::Fifo, "")],
            &[("twice", Kind::Regular, "x"), ("twice", Kind::Regular, "y")],
            &[("no-parent/file", Kind::Regular, "x")],
        ];
        for entries in cases {
            let target = outside.path().join("target");
            fs::create_dir(&target).unwrap();
            let failure = extract(&forged(entries), &target).unwrap_err();
            assert_eq!(failure.message, unsafe_archive().message, "{entries:?}");
            fs::remove_dir_all(&target).unwrap();
            assert_eq!(names(outside.path()), Vec::<String>::new(), "{entries:?}");
        }
        // A compressed archive does not begin with "./".
        let target = tempfile::tempdir().unwrap();
        assert!(extract(&[0x1f, 0x8b, 0, 0], target.path()).is_err());
    }
}

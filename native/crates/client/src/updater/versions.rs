//! SECURITY: a folder on this computer with newer versions of the app, which whoever builds talia
//! puts there: the second place an update comes from, beside the releases on GitHub. A version from
//! it passes all that a downloaded one passes ([`super`]): only where the bytes come from differs.
//!
//! What this protects against: a folder that another user of the computer can write to, a link that
//! leads elsewhere, and a copy that is cut short. What not: whoever can write as this user. On a Mac
//! the signature and Apple's notarization stand against that too. Linux has neither, so there a
//! folder is used only when the person names one.
//!
//! ```text
//! talia-signed/0.1.0-rehearsal.11/talia-mac-app-arm64.zip
//!                                 SHA256SUMS
//!                                 new.txt      one line: what is new
//!                                 withdrawn    only when it is bad: one line, why
//! ```
//!
//! `native/scripts/put-version` writes it, and gives it its name last.

use std::ffi::OsString;
use std::fs::{File, Metadata, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use super::fetch::{CHECKSUMS, LARGEST_SUMS, expected, kept};
use super::place::{self, Folder, failed};
use super::{Failure, Package, swap, unpack};
use crate::http::PROTOCOL;
use crate::releases::{self, Newer};
use crate::store::Store;

/// Names the folder, before the setting does.
pub const SETTING: &str = "TALIA_VERSIONS";
/// The setting: a file with the folder's path, beside what the app keeps.
const FILE: &str = "versions-folder";
/// Where it is on a Mac that was told nothing.
const USUAL: &str = "talia-signed";
const NEW: &str = "new.txt";
/// Whoever made a version found it bad after it was put there.
const WITHDRAWN: &str = "withdrawn";
const LONGEST_LINE: usize = 300;
const PIECE: usize = 1 << 20;
/// What a version says of itself beside its name, on its other output: the versions before this one
/// compare the name with all that is on the first.
const NEEDS: &str = "talia-needs protocol ";

/// The folder to look in. `named`: what [`SETTING`] says.
#[must_use]
pub fn folder(named: Option<OsString>, store: &Store, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(named) = named.filter(|named| !named.is_empty()) {
        return Some(named.into());
    }
    if let Ok(said) = std::fs::read_to_string(store.folder().join(FILE)) {
        let said = said.trim();
        let path = match (said.strip_prefix("~/"), home) {
            (Some(below), Some(home)) => home.join(below),
            _ => PathBuf::from(said),
        };
        return path.is_absolute().then_some(path);
    }
    let home = home.filter(|_| cfg!(target_os = "macos"))?;
    Some(home.join(USUAL))
}

/// The newest version in `folder` that is offered to `this`. Whether it can be trusted is asked
/// when it is taken: what is wrong with it is then said.
#[must_use]
pub fn newest(folder: &Path, this: &str, package: Package) -> Option<Newer> {
    let mut found: Option<String> = None;
    for entry in std::fs::read_dir(folder).ok()?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let has = |file: &str| entry.path().join(file).is_file();
        let later = |found: &String| releases::is_later(&name, found);
        if releases::offered(this, &name)
            && has(package.archive)
            && has(CHECKSUMS)
            && withdrawn(folder, &name).is_none()
            && found.as_ref().is_none_or(later)
        {
            found = Some(name);
        }
    }
    let version = found?;
    Some(Newer {
        notes: line(&folder.join(&version).join(NEW)),
        version,
        page: String::new(),
        folder: Some(folder.to_owned()),
    })
}

/// Why `version` in `folder` is not to be used any more. None: it is.
#[must_use]
pub fn withdrawn(folder: &Path, version: &str) -> Option<String> {
    let path = folder.join(version).join(WITHDRAWN);
    std::fs::symlink_metadata(&path).ok()?;
    let why = line(&path);
    let unsaid = || "No reason was given.".to_owned();
    Some(if why.is_empty() { unsaid() } else { why })
}

/// The first line with words in it.
fn line(path: &Path) -> String {
    let mut said = Vec::new();
    if let Ok(file) = open(path) {
        // What cannot be read is not said.
        let _ = file.take(4 << 10).read_to_end(&mut said);
    }
    let said = String::from_utf8_lossy(&said);
    let line = said.lines().map(str::trim).find(|line| !line.is_empty());
    let line = line.unwrap_or_default().chars();
    line.filter(|one| !one.is_control())
        .take(LONGEST_LINE)
        .collect()
}

/// Whether nobody but this user can change it.
fn is_ours(about: &Metadata) -> bool {
    about.uid() == rustix::process::geteuid().as_raw() && about.mode() & 0o022 == 0
}

/// A file, not what a link leads to, and nothing that opening it would wait for.
fn open(path: &Path) -> std::io::Result<File> {
    let flags = rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags.bits().cast_signed())
        .open(path)?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(std::io::ErrorKind::InvalidInput.into())
    }
}

fn open_ours(path: &Path) -> Result<File, Failure> {
    let no = |why: String| Failure::Versions(format!("{} {why}", path.display()));
    let file = open(path).map_err(|error| no(format!("cannot be read ({error})")))?;
    let about = file.metadata().map_err(|error| no(error.to_string()))?;
    if !is_ours(&about) {
        return Err(no("can be changed by others".to_owned()));
    }
    Ok(file)
}

/// Copies the archive of `version` out of `from` into the updater's own folder, where nobody else
/// reaches it, and compares its digest there.
pub(super) fn archive(
    from: &Path,
    largest: u64,
    package: Package,
    folder: &Folder,
    version: &str,
    given_up: &AtomicBool,
    heard: &mut dyn FnMut(f64),
) -> Result<File, Failure> {
    let of_it = from.join(version);
    // The person may have named a link; what lies in the folder is none.
    for (path, about) in [
        (from, std::fs::metadata(from)),
        (&of_it, std::fs::symlink_metadata(&of_it)),
    ] {
        let no = |why: &str| Failure::Versions(format!("{} {why}", path.display()));
        let about = about.map_err(|error| no(&format!("cannot be read ({error})")))?;
        if !about.is_dir() {
            return Err(no("is no folder"));
        }
        if !is_ours(&about) {
            return Err(no("can be changed by others"));
        }
    }
    let mut sums = Vec::new();
    open_ours(&of_it.join(CHECKSUMS))?
        .take(LARGEST_SUMS)
        .read_to_end(&mut sums)
        .map_err(|error| failed(&error))?;
    let wanted = expected(&sums, package.archive)?;
    let path = folder.download();
    if let Some(file) = kept(&path, &wanted) {
        return Ok(file);
    }
    let mut source = open_ours(&of_it.join(package.archive))?;
    let whole = source.metadata().map_err(|error| failed(&error))?.len();
    if whole > largest {
        return Err(Failure::TooLarge);
    }
    place::remove(&path).map_err(|error| failed(&error))?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| failed(&error))?;
    let mut piece = vec![0; PIECE];
    let mut all = 0;
    loop {
        if given_up.load(Ordering::SeqCst) {
            return Err(Failure::Stopped);
        }
        let read = source.read(&mut piece).map_err(|error| failed(&error))?;
        if read == 0 {
            break;
        }
        all += read as u64;
        // It grows while it is read.
        if all > whole {
            return Err(Failure::Sum);
        }
        file.write_all(&piece[..read])
            .map_err(|error| failed(&error))?;
        #[expect(clippy::cast_precision_loss, reason = "a percentage")]
        heard(all as f64 * 100.0 / whole.max(1) as f64);
    }
    if unpack::sum(&mut file).map_err(|error| failed(&error))? != wanted {
        return Err(Failure::Sum);
    }
    Ok(file)
}

/// What [`swap::RELEASE`] says beside the version.
#[must_use]
pub fn needs() -> String {
    format!("{NEEDS}{PROTOCOL}")
}

/// What a version that lies ready would mean for the servers and their data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    /// How it talks to servers. None: it is from before versions said so.
    pub protocol: Option<i64>,
    /// The state the data have with the server in the app that runs, and with the one in the new
    /// version. None where the package has no server.
    pub data: Option<(Option<i64>, Option<i64>)>,
}

impl Needs {
    /// Asks the version that lies ready for `app`. Only after [`swap::get`]: it runs its programs.
    #[must_use]
    pub fn of(package: Package, app: &Path) -> Self {
        let Ok(folder) = Folder::take_idle(app) else {
            return Self::default();
        };
        let staged = folder.staged(package);
        let said = swap::answers(&package.program(&staged), &[swap::RELEASE]);
        let said = said.map(|(_, aside)| aside).unwrap_or_default();
        let mut said = said.lines().filter_map(|line| line.strip_prefix(NEEDS));
        let last = |app: &Path| {
            let server = package.server(app)?;
            let (said, _) = swap::answers(&server, &["service", "last-migration"])?;
            said.trim().parse().ok()
        };
        Self {
            protocol: said.next().and_then(|said| said.trim().parse().ok()),
            data: package.server(app).map(|_| (last(app), last(&staged))),
        }
    }

    /// Why the version is not installed: nobody would find their way back by a press.
    ///
    /// `others`: the names of the servers that are connected and stay as they are when the app is
    /// replaced. `own`: the app starts the server that comes with it.
    #[must_use]
    pub fn refusal(&self, others: &[String], own: bool) -> Option<String> {
        let Some(protocol) = self.protocol else {
            return Some(
                "It does not say which servers it can talk to, as versions made before this one."
                    .to_owned(),
            );
        };
        if let Some(server) = others.first().filter(|_| protocol != PROTOCOL) {
            let than = if protocol > PROTOCOL {
                "a newer"
            } else {
                "an older"
            };
            return Some(format!(
                "It needs {than} server than {server} has, and could not connect to it."
            ));
        }
        match self.data.filter(|_| own) {
            Some((Some(now), Some(then))) if then == now => None,
            Some((Some(now), Some(then))) if then > now => Some(format!(
                "Its server would change your data ({now} to {then}), and no version before it \
                 could read them again."
            )),
            Some((Some(_), Some(_))) => {
                Some("Its server is older than your data and could not read them.".to_owned())
            }
            Some(_) => Some("It cannot be told what its server would do to your data.".to_owned()),
            None => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_the_named_one_then_the_setting_and_on_a_mac_the_usual_one() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path().join("app"));
        let find = |named: Option<&str>| folder(named.map(Into::into), &store, Some(home.path()));
        let usual = cfg!(target_os = "macos").then(|| home.path().join("talia-signed"));
        assert_eq!(find(None), usual);
        assert_eq!(find(Some("")), usual);
        assert_eq!(find(Some("/versions")), Some("/versions".into()));
        std::fs::create_dir_all(store.folder()).unwrap();
        for (said, expected) in [
            ("~/builds\n", Some(home.path().join("builds"))),
            ("/srv/builds", Some("/srv/builds".into())),
            // Nowhere, also on a Mac.
            ("\n", None),
            ("builds", None),
        ] {
            std::fs::write(store.folder().join(FILE), said).unwrap();
            assert_eq!(find(None), expected, "{said:?}");
        }
        assert_eq!(find(Some("/versions")), Some("/versions".into()));
    }

    #[test]
    fn a_version_that_leaves_servers_or_data_behind_is_refused() {
        let others = ["build box".to_owned()];
        let fits = Needs {
            protocol: Some(PROTOCOL),
            data: Some((Some(66), Some(66))),
        };
        let why =
            |needs: Needs, others: &[String], own| needs.refusal(others, own).unwrap_or_default();
        assert_eq!(why(fits, &others, true), "");
        assert!(why(Needs::default(), &[], false).contains("does not say"));

        let later = Needs {
            protocol: Some(PROTOCOL + 1),
            ..fits
        };
        assert!(why(later, &others, true).contains("a newer server than build box has"));
        // The server that comes with it is as new as it is.
        assert_eq!(why(later, &[], true), "");

        for (data, words) in [
            ((Some(66), Some(67)), "would change your data (66 to 67)"),
            ((Some(66), Some(65)), "older than your data"),
            ((Some(66), None), "cannot be told"),
            ((None, Some(66)), "cannot be told"),
        ] {
            let needs = Needs {
                data: Some(data),
                ..fits
            };
            assert!(why(needs, &others, true).contains(words), "{data:?}");
            // Its data are another server's, which stays.
            assert_eq!(why(needs, &others, false), "");
        }
        let no_server = Needs { data: None, ..fits };
        assert_eq!(why(no_server, &others, true), "");
    }

    #[test]
    fn what_is_new_is_one_line_without_control_characters() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(NEW);
        assert_eq!(line(&path), "");
        std::fs::write(&path, "\n  Faster \u{1b}[31mlists\t\nand more\n").unwrap();
        assert_eq!(line(&path), "Faster [31mlists");
        std::fs::write(&path, "é".repeat(5_000)).unwrap();
        assert_eq!(line(&path).chars().count(), LONGEST_LINE);
        let link = home.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(line(&link), "");
    }
}

//! The release that waits: fetched and checked ahead by a server that runs as
//! the service (`ahead.rs`), and installed when somebody presses for it. It is
//! beside the versions, in a folder that `scripts/install` passes over and
//! `talia uninstall` removes. Only whoever has the lock changes it.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::command::{APPS, Lock};
use crate::{Around, Refused, release, staging};

pub(crate) const NAME: &str = ".waiting";
const ABOUT: &str = "release.json";
const PACKAGE: &str = "package";
/// `release.json` is written beside it first.
const HALF: &str = "release.json.half";
pub(crate) const PARTS: [&str; 3] = [ABOUT, PACKAGE, HALF];

/// What is kept of the release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Release {
    /// talia's own version.
    pub version: String,
    /// What its server says as `serverVersion`: the upstream version that it is
    /// a server for, which a client waits for after an update.
    pub speaks: String,
    /// The SHA-256 of each file of its package, which a power cut or a broken
    /// disk can change while it waits.
    pub files: BTreeMap<String, String>,
}

/// The release that waits, if it is whole.
pub(crate) fn there(around: &Around) -> Option<Release> {
    let text = std::fs::read_to_string(folder(around).join(ABOUT)).ok()?;
    let release: Release = talia_json::from_str(&text).ok()?;
    release::is_exact(&release.version).then_some(release)
}

fn folder(around: &Around) -> PathBuf {
    around.home.join(APPS).join(NAME)
}

/// The package that waits, if it still is what was fetched. It is up to the
/// caller, who may have the lock, to throw another one away.
pub(crate) async fn package(around: &Around, release: &Release) -> Result<PathBuf, Refused> {
    let (os, arch) = around.machine;
    let package = folder(around).join(PACKAGE);
    let platform = release::platform(os, arch).unwrap_or_default();
    let folder = package.clone();
    let files = tokio::task::spawn_blocking(move || staging::digests(&folder, false));
    let files = files.await.map_err(std::io::Error::other).flatten();
    let is_whole = match files {
        Err(error) => Err(error.to_string()),
        Ok(files) if files != release.files => Err("its files have changed".to_owned()),
        Ok(_) => staging::check(&package, &release.version, platform),
    };
    is_whole.map_err(|why| {
        Refused(format!(
            "talia {} waited here and is not whole any more: {why}. It is fetched again within \
             the hour.",
            release.version
        ))
    })?;
    Ok(package)
}

/// Keeps `package` as the one that waits, in the place of an earlier one.
pub(crate) async fn keep(
    around: &Around,
    package: &Path,
    (version, speaks): (&str, String),
    lock: &Lock,
) -> std::io::Result<Release> {
    let from = package.to_owned();
    let files = tokio::task::spawn_blocking(move || staging::digests(&from, true));
    let release = Release {
        version: version.to_owned(),
        speaks,
        files: files.await.map_err(std::io::Error::other)??,
    };
    remove(around, lock)?;
    let folder = folder(around);
    std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
    std::fs::rename(package, folder.join(PACKAGE))?;
    std::fs::File::open(&folder)?.sync_all()?;
    // Last, and at once: without it nothing waits.
    let text = talia_json::to_string(&release).map_err(std::io::Error::other)?;
    let half = folder.join(HALF);
    let mut file = std::fs::File::create_new(&half)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(half, folder.join(ABOUT))?;
    std::fs::File::open(&folder)?.sync_all()?;
    Ok(release)
}

/// Nothing waits any more.
pub(crate) fn remove(around: &Around, _lock: &Lock) -> std::io::Result<()> {
    let folder = folder(around);
    let gone = |result: std::io::Result<()>| match result {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    };
    gone(std::fs::remove_file(folder.join(ABOUT)))?;
    match std::fs::symlink_metadata(&folder) {
        Ok(about) if about.is_dir() => gone(std::fs::remove_dir_all(&folder)),
        Ok(_) => gone(std::fs::remove_file(&folder)),
        Err(_) => Ok(()),
    }
}

//! The release that waits: fetched and checked ahead by a server that runs as
//! the service (`ahead.rs`), and installed when somebody presses for it. It is
//! beside the versions, in a folder that `scripts/install` passes over and
//! `talia uninstall` removes. Only whoever has the lock changes it.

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

/// The package that waits, if it still is that release for this machine.
pub(crate) fn package(around: &Around, release: &Release) -> Result<PathBuf, Refused> {
    let (os, arch) = around.machine;
    let package = folder(around).join(PACKAGE);
    let platform = release::platform(os, arch).unwrap_or_default();
    staging::check(&package, &release.version, platform).map_err(|why| {
        Refused(format!(
            "talia {} waited here and is not whole any more: {why}. It is fetched again within \
             the hour. Nothing was changed.",
            release.version
        ))
    })?;
    Ok(package)
}

/// Keeps `package` as the one that waits, in the place of an earlier one.
pub(crate) fn keep(
    around: &Around,
    package: &Path,
    release: &Release,
    lock: &Lock,
) -> std::io::Result<()> {
    remove(around, lock)?;
    let folder = folder(around);
    std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
    std::fs::rename(package, folder.join(PACKAGE))?;
    // Last, and at once: without it nothing waits.
    let text = talia_json::to_string(release).map_err(std::io::Error::other)?;
    let half = folder.join(HALF);
    let mut file = std::fs::File::create_new(&half)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(half, folder.join(ABOUT))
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

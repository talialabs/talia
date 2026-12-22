//! The server's own Codex on disk, laid out as upstream's:
//! `<base>/tools/codex/active.json` names a release, and
//! `<base>/tools/codex/<version>/` holds its package and the record that says
//! it was installed. Everything here only reads, and blocks.

use std::fs;
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Error;
use crate::codex::release::is_version;

pub const ACTIVE: &str = "active.json";
pub const RECORD: &str = ".install-complete.json";
const PACKAGE: &str = "codex-package.json";
const RECORD_BYTES: u64 = 8192;

/// The program of a package, below its folder.
pub const PROGRAM: &str = "bin/codex";
/// What else has to be in a package and be able to run.
const PARTS: [&str; 3] = [PROGRAM, "bin/codex-code-mode-host", "codex-path/rg"];

/// Why something could not be read: upstream's own words, or `None` where it
/// says what the step that asked says.
pub type Read<T> = Result<T, Option<Error>>;

#[derive(Debug, Serialize, Deserialize)]
pub struct Active {
    pub version: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Installed {
    pub version: String,
    pub target: String,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    layout_version: f64,
    version: String,
    target: String,
    entrypoint: String,
}

/// A release folder that holds what it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub directory: PathBuf,
    pub program: PathBuf,
}

/// `readRecord`: a small JSON file.
fn record<T: DeserializeOwned>(file: &Path) -> Read<T> {
    let invalid = || {
        Some(Error::new(
            "resolve",
            "The managed Codex installation record is invalid. Reinstall Codex.",
        ))
    };
    let info = fs::metadata(file).map_err(|_| None)?;
    if !info.is_file() || info.len() > RECORD_BYTES {
        return Err(invalid());
    }
    let mut text = String::new();
    let file = fs::File::open(file).map_err(|_| None)?;
    file.take(RECORD_BYTES)
        .read_to_string(&mut text)
        .map_err(|_| None)?;
    // Through a value first: of two equal keys the last counts, as in
    // JavaScript.
    let value: Value = serde_json::from_str(&text).map_err(|_| None)?;
    serde_json::from_value(value).map_err(|_| None)
}

/// `active.json`, if it names a version.
pub fn active(managed: &Path) -> Read<String> {
    let active: Active = record(&managed.join(ACTIVE))?;
    is_version(&active.version)
        .then_some(active.version)
        .ok_or(None)
}

/// The record of an installed release.
pub fn installed(directory: &Path) -> Read<Installed> {
    let record: Installed = record(&directory.join(RECORD))?;
    is_version(&record.version).then_some(record).ok_or(None)
}

fn can_run(file: &Path) -> Read<bool> {
    let info = fs::metadata(file).map_err(|_| None)?;
    Ok(info.is_file() && info.len() > 0 && info.permissions().mode() & 0o111 != 0)
}

/// `fromDirectory`: the program of the package in `directory`, if that is the
/// package of `version` for `target` and whole.
pub fn package(directory: &Path, version: &str, target: &str) -> Read<PathBuf> {
    let manifest: Manifest = record(&directory.join(PACKAGE))?;
    if !is_version(&manifest.version) || manifest.layout_version != 1.0 {
        return Err(None);
    }
    if manifest.version != version || manifest.target != target || manifest.entrypoint != PROGRAM {
        return Err(Some(Error::new(
            "verify",
            "The downloaded Codex package does not match the expected release.",
        )));
    }
    for name in PARTS {
        if !can_run(&directory.join(name))? {
            return Err(Some(Error::new(
                "verify",
                "The managed Codex package is incomplete. Reinstall Codex.",
            )));
        }
    }
    Ok(directory.join(PROGRAM))
}

/// `completedRelease`: the release `version` that was installed to its end.
pub fn completed(managed: &Path, version: &str) -> Read<Release> {
    if !is_version(version) {
        return Err(None);
    }
    let directory = managed.join(version);
    let record = installed(&directory)?;
    if record.version != version {
        return Err(Some(Error::new(
            "resolve",
            "The managed Codex installation record has the wrong version.",
        )));
    }
    let program = package(&directory, version, &record.target)?;
    Ok(Release {
        version: version.to_owned(),
        directory,
        program,
    })
}

/// The release that `active.json` names.
pub fn current(managed: &Path) -> Read<Release> {
    completed(managed, &active(managed)?)
}

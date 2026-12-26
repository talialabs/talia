//! What is left of a run over all machines when this app ends: a file in the app's own folder. It
//! is written whenever that changes, so that also a crash loses nothing, and read once by the next
//! start.

use std::io;

use serde::{Deserialize, Serialize};

use super::Handed;
use crate::store::Store;

const FILE: &str = "update-run.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptRun {
    /// The version that the run brings everything to.
    pub goal: Option<String>,
    pub app: Option<KeptApp>,
    pub steps: Vec<Kept>,
    /// The person has been told how it went.
    pub told: bool,
}

/// This app in that run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeptApp {
    pub to: String,
    /// Why it was not updated.
    pub failed: Option<String>,
    /// It ended to be replaced by that version.
    pub replaced: bool,
}

/// A machine of that run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub server: String,
    pub label: String,
    /// Why its agents' programs were not updated.
    pub programs: Option<String>,
    /// Why its server was not.
    pub failed: Option<String>,
    /// Its server is not done yet.
    pub handed: Option<Handed>,
}

/// None: nothing is left.
///
/// # Errors
/// The file could not be written.
pub fn keep(store: &Store, run: Option<&KeptRun>) -> io::Result<()> {
    let path = store.folder().join(FILE);
    let Some(run) = run else {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    };
    std::fs::create_dir_all(store.folder())?;
    let new = store.folder().join(format!("{FILE}.new"));
    std::fs::write(&new, serde_json::to_vec(run)?)?;
    std::fs::rename(new, path)
}

/// Once: what cannot be read or removed counts as nothing.
#[must_use]
pub fn take(store: &Store) -> Option<KeptRun> {
    let path = store.folder().join(FILE);
    let read = std::fs::read(&path);
    if std::fs::remove_file(&path).is_err() {
        return None;
    }
    read.ok().and_then(|run| serde_json::from_slice(&run).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_read_once_and_only_while_there_is_one() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path().join("not there yet"));
        keep(&store, None).unwrap();
        assert_eq!(take(&store), None);
        let failed = Kept {
            server: "one".to_owned(),
            label: "One".to_owned(),
            programs: Some("npm failed.".to_owned()),
            failed: Some("It is full.".to_owned()),
            handed: None,
        };
        let goes_on = Kept {
            failed: None,
            handed: Some(Handed {
                target: "0.1.17".to_owned(),
                update_id: Some("this".to_owned()),
                to: "0.2.0".to_owned(),
                talia: true,
                until: 5,
                ssh: false,
            }),
            ..failed.clone()
        };
        let run = KeptRun {
            goal: Some("0.2.0".to_owned()),
            app: Some(KeptApp {
                to: "0.2.0".to_owned(),
                failed: None,
                replaced: true,
            }),
            steps: vec![failed, goes_on],
            told: false,
        };
        keep(&store, Some(&run)).unwrap();
        assert_eq!(take(&store), Some(run.clone()));
        assert_eq!(take(&store), None);
        keep(&store, Some(&run)).unwrap();
        keep(&store, None).unwrap();
        assert_eq!(take(&store), None);
        std::fs::write(store.folder().join(FILE), "{").unwrap();
        assert_eq!(take(&store), None);
    }
}

//! What is left of a run over all machines while this app restarts: a file in the app's own folder,
//! written right before the app ends and read once by the next start.

use std::io;

use serde::{Deserialize, Serialize};

use super::Handed;
use crate::store::Store;

const FILE: &str = "update-run.json";

/// A machine of that run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Kept {
    pub server: String,
    pub label: String,
    /// Why it was not updated.
    pub failed: Option<String>,
    /// Its server is not done yet.
    pub handed: Option<Handed>,
}

/// Nothing is written when everything went well: the machines have said so.
///
/// # Errors
/// The file could not be written.
pub fn keep(store: &Store, run: &[Kept]) -> io::Result<()> {
    if { run.iter() }.all(|one| one.failed.is_none() && one.handed.is_none()) {
        return Ok(());
    }
    std::fs::write(store.folder().join(FILE), serde_json::to_vec(run)?)
}

/// Once: what cannot be read or removed counts as nothing.
#[must_use]
pub fn take(store: &Store) -> Vec<Kept> {
    let path = store.folder().join(FILE);
    let read = std::fs::read(&path);
    if std::fs::remove_file(&path).is_err() {
        return Vec::new();
    }
    { read.ok() }
        .and_then(|run| serde_json::from_slice(&run).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_read_once_and_only_when_there_is_something_to_say() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::new(home.path());
        let done = Kept {
            server: "one".to_owned(),
            label: "One".to_owned(),
            failed: None,
            handed: None,
        };
        keep(&store, std::slice::from_ref(&done)).unwrap();
        assert!(take(&store).is_empty());
        let failed = Kept {
            failed: Some("It is full.".to_owned()),
            ..done.clone()
        };
        let goes_on = Kept {
            handed: Some(Handed {
                target: "0.1.17".to_owned(),
                update_id: Some("this".to_owned()),
                to: "0.2.0".to_owned(),
                talia: true,
                until: 5,
            }),
            ..done.clone()
        };
        let run = [done, failed, goes_on];
        keep(&store, &run).unwrap();
        assert_eq!(take(&store), run);
        assert!(take(&store).is_empty());
        std::fs::write(home.path().join(FILE), "{").unwrap();
        assert!(take(&store).is_empty());
    }
}

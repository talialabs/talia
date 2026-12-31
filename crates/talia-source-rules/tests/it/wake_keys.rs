//! Two parts of the app with one wake-up key take each other's: the later one replaces the
//! earlier, and what waited for that never comes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).expect("the folder of the sources") {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|kind| kind == "rs") {
            found.push(path);
        }
    }
}

#[test]
fn every_wake_up_has_a_key_of_its_own() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../native/crates/app/src"),
        &mut files,
    );
    let mut keys: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in files {
        let text = fs::read_to_string(&file).expect("a source file");
        for after in text.split("WakeKey::new(").skip(1) {
            let key = after.split(')').next().unwrap_or_default().to_owned();
            keys.entry(key)
                .or_default()
                .push(file.display().to_string());
        }
    }
    assert!(keys.len() > 20, "the keys were not found: {keys:?}");
    keys.retain(|_, places| places.len() > 1);
    assert!(keys.is_empty(), "used more than once: {keys:#?}");
}

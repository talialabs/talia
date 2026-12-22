//! The state folder after a start, against upstream's (`record-keybindings.mjs`).

use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::reader::Started;

const RECORDED: &str = include_str!("../upstream/keybindings-start.json");
const FILES: [&str; 2] = ["keybindings.json", "keybindings-migrations"];

fn write(state: &Path, files: &Value) {
    for (name, contents) in files.as_object().unwrap() {
        if let Some(contents) = contents.as_str() {
            let path = state.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }
}

#[tokio::test]
async fn a_start_leaves_the_keybinding_files_upstream_leaves() {
    let cases: Vec<Value> = serde_json::from_str(RECORDED).unwrap();
    assert!(cases.len() >= 6);
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let state = tempfile::tempdir().unwrap();
        write(state.path(), &case["files"]);

        // Also when upstream's keybindings failed to start: the server does not.
        let _started = Started::new(state.path()).await;

        for file in FILES {
            let path = state.path().join(file);
            let left = path.is_file().then(|| fs::read_to_string(&path).unwrap());
            assert_eq!(
                left.as_deref(),
                case["after"][file].as_str(),
                "{name}: {file}"
            );
        }
    }
}

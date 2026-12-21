//! The launch arguments, compared with `tests/fixtures/launch.json`.

use std::path::Path;

use serde_json::{Value, json};
use talia_claude::launch;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/launch.json")).unwrap()
}

#[test]
fn words_and_flags_are_read_as_upstream_reads_them() {
    let fixture = fixture();
    let cases = fixture["words"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let args = case["launchArgs"].as_str().unwrap();
        let flags: Vec<_> = launch::flags(args).into_iter().collect();
        assert_eq!(json!(launch::tokenize(args)), case["tokens"], "{args:?}");
        assert_eq!(json!(flags), case["flags"], "{args:?}");
        assert_eq!(
            json!(launch::directories(args)),
            case["directories"],
            "{args:?}"
        );
        assert_eq!(
            json!(launch::plugin_directories(args)),
            case["pluginDirectories"],
            "{args:?}"
        );
    }
}

/// The outcome in the fixture's form, with the test's directory as `<dir>`.
fn outcome<T: serde::Serialize>(
    result: Result<Option<T>, launch::LaunchError>,
    dir: &Path,
) -> Value {
    match result {
        Ok(value) => json!({ "value": value }),
        Err(error) => {
            json!({ "error": error.to_string().replace(dir.to_str().unwrap(), "<dir>") })
        }
    }
}

#[test]
fn settings_and_prompt_files_are_read_or_refused_as_upstream_does() {
    let fixture = fixture();
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    for (name, text) in fixture["files"].as_object().unwrap() {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text.as_str().unwrap()).unwrap();
    }
    let work = dir.join("work");
    let cwd = work.to_str();
    let home = dir.join("home");
    let cases = fixture["reads"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let args = case["launchArgs"].as_str().unwrap();
        let settings = outcome(launch::settings(args, cwd, &home), dir);
        let append = outcome(launch::append_file(args, cwd, &home), dir);
        assert_eq!(settings, case["settings"], "--settings of {args:?}");
        assert_eq!(append, case["append"], "the prompt file of {args:?}");
    }
}

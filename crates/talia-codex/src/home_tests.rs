//! Homes of accounts, compared with what upstream makes of the same files
//! (`tests/fixtures/homes.json`, written by `tests/oracle/home.mjs`).

use std::path::Path;

use serde_json::{Map, Value, json};
use talia_codex_client::Env;

use crate::home::Layout;

/// The one case in which upstream removes something real.
const LOCKS: &str = "locks of its own";

fn fixture(root: &Path) -> Value {
    let text = include_str!("../tests/fixtures/homes.json");
    serde_json::from_str(&text.replace("$ROOT", &root.display().to_string())).unwrap()
}

fn build(root: &Path, files: &Map<String, Value>) {
    for (path, what) in files {
        let at = root.join(path);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        match what {
            Value::Null => std::fs::create_dir_all(at).unwrap(),
            Value::String(text) => std::fs::write(at, text).unwrap(),
            link => {
                std::os::unix::fs::symlink(link["link"].as_str().unwrap(), at).unwrap();
            }
        }
    }
}

fn tree(root: &Path, folder: &Path, out: &mut Map<String, Value>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let at = entry.unwrap().path();
        let path = at.strip_prefix(root).unwrap().display().to_string();
        let kind = at.symlink_metadata().unwrap().file_type();
        if kind.is_symlink() {
            out.insert(path, json!({ "link": std::fs::read_link(&at).unwrap() }));
        } else if kind.is_dir() {
            out.insert(path, Value::Null);
            tree(root, &at, out);
        } else {
            out.insert(path, std::fs::read_to_string(&at).unwrap().into());
        }
    }
}

#[test]
fn an_accounts_home_is_what_upstream_makes_of_it() {
    let names = fixture(Path::new("/"));
    let count = names["materialized"].as_array().unwrap().len();
    assert!(count > 5);
    for index in 0..count {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let case = &fixture(root)["materialized"][index];
        let name = case["name"].as_str().unwrap();
        let files = case["files"].as_object().unwrap();
        build(root, files);
        let path = |name: &str| root.join(name).display().to_string();
        let layout = Layout::new(&path("shared"), &path("own"), &root.join("user"));
        for _again in 0..2 {
            let error = layout.prepare().err().map(|error| error.to_string());
            assert_eq!(json!(error), case["error"], "{name}");
            let mut after = Map::new();
            tree(root, root, &mut after);
            // Whatever was real before is there, untouched.
            for (path, what) in files.iter().filter(|(_, what)| !what.is_object()) {
                assert_eq!(after.get(path), Some(what), "{name}: {path}");
            }
            if name != LOCKS && !case["after"].is_null() {
                assert_eq!(Value::Object(after), case["after"], "{name}");
            }
        }
    }
}

/// Upstream compares the names only, and would take the links out of the
/// user's one home.
#[test]
fn one_home_under_two_names_is_left_alone() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let link = |to: &str| json!({ "link": to });
    let files = json!({
        "shared/models_cache.json": link("/elsewhere/models_cache.json"),
        "own": link(&root.join("shared").display().to_string()),
    });
    build(root, files.as_object().unwrap());
    let path = |name: &str| root.join(name).display().to_string();
    let same = Layout::new(&path("shared"), &path("shared"), root);
    let named = Layout::new(&path("shared"), &path("own"), root);
    for layout in [same, named] {
        let error = layout.prepare().unwrap_err().to_string();
        assert!(error.contains("must be different"), "{error}");
        assert!(root.join("shared/models_cache.json").is_symlink());
    }
}

#[test]
fn homes_and_arguments_are_upstreams() {
    let fixture = fixture(Path::new("/r"));
    let cases = fixture["layouts"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let text = |key: &str| case[key].as_str().unwrap();
        let layout = Layout::new(
            text("homePath"),
            text("shadowHomePath"),
            Path::new("/r/user"),
        );
        assert_eq!(json!(layout.shared), case["shared"]);
        assert_eq!(json!(layout.effective()), case["effective"]);
        let args = ["", "--search"].map(|user| layout.launch_args(user));
        assert_eq!(json!(args), case["launchArgs"]);
        let sqlite = fixture["envs"].as_array().unwrap().iter().map(|vars| {
            let vars = vars.as_object().unwrap().iter();
            let mut env: Env = vars
                .map(|(name, value)| (name.into(), value.as_str().unwrap().into()))
                .collect();
            layout.apply(&mut env);
            env.get(std::ffi::OsStr::new("CODEX_SQLITE_HOME")).cloned()
        });
        let sqlite: Vec<_> = sqlite
            .map(|value| value.map(|value| value.into_string().unwrap()))
            .collect();
        assert_eq!(json!(sqlite), case["sqlite"]);
    }
}

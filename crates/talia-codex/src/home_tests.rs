//! Homes of accounts, compared with what upstream makes of the same files
//! (`tests/fixtures/homes.json`, written by `tests/oracle/home.mjs`).

use std::path::Path;

use serde_json::{Map, Value, json};
use talia_codex_client::Env;

use crate::home::Layout;

/// Upstream removes thread locks or runs on beside them.
const REFUSED: [&str; 2] = ["locks of its own", "a thread that is being written"];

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
        let now = || {
            let mut out = Map::new();
            tree(root, root, &mut out);
            Value::Object(out)
        };
        let before = now();
        for _again in 0..2 {
            let error = layout.prepare().err().map(|error| error.to_string());
            if REFUSED.contains(&name) {
                let own = path("own/thread-writer-locks");
                let words = format!("thread locks of its own in '{own}'");
                assert!(error.unwrap().contains(&words), "{name}");
            } else {
                assert_eq!(json!(error), case["error"], "{name}");
                if error.is_none() {
                    // Upstream leaves this link out until Codex has made the lock.
                    let mut expected = case["after"].clone();
                    let lock = path("shared/.sqlite-maintenance.lock");
                    expected["own/.sqlite-maintenance.lock"] = json!({ "link": lock });
                    assert_eq!(now(), expected, "{name}");
                    continue;
                }
            }
            // Upstream has written something by then.
            assert_eq!(now(), before, "{name}");
        }
    }
}

struct Two {
    root: tempfile::TempDir,
    layout: Layout,
}

impl Two {
    fn new(files: &Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let text = files.to_string();
        let text = text.replace("$ROOT", &root.path().display().to_string());
        let files: Value = serde_json::from_str(&text).unwrap();
        build(root.path(), files.as_object().unwrap());
        let path = |name: &str| root.path().join(name).display().to_string();
        let layout = Layout::new(&path("shared"), &path("own"), root.path());
        Self { root, layout }
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.root.path().join(name)
    }

    fn tree(&self) -> Map<String, Value> {
        let mut out = Map::new();
        tree(self.root.path(), self.root.path(), &mut out);
        out
    }

    fn is_refused(&self, words: &str) {
        let before = self.tree();
        let error = self.layout.prepare().unwrap_err().to_string();
        assert!(error.contains(words), "{error}");
        assert_eq!(self.tree(), before);
    }
}

/// The user's sessions are on another disk, and the two homes are set up once
/// one way round and once the other.
#[test]
fn homes_the_wrong_way_round_keep_what_the_user_linked() {
    let two = Two::new(&json!({
        "disk/sessions/one.jsonl": "{}",
        "shared/sessions": { "link": "$ROOT/disk/sessions" },
    }));
    two.layout.prepare().unwrap();
    let before = two.tree();
    let home = |name: &str| two.path(name).display().to_string();
    let swapped = Layout::new(&home("own"), &home("shared"), two.root.path());
    let error = swapped.prepare().unwrap_err().to_string();
    assert!(error.contains(&home("own/sessions")), "{error}");
    assert!(error.contains("the wrong way round"), "{error}");
    assert_eq!(two.tree(), before);
    // The right way round still works.
    two.layout.prepare().unwrap();
    assert_eq!(two.tree(), before);
}

#[test]
fn nothing_shared_may_lead_through_the_accounts_home() {
    let link = |to: &str| json!({ "link": to });
    for files in [
        // Straight, over another link, and to something that is not there yet.
        json!({ "own/skills/a": "", "shared/skills": link("../own/skills") }),
        json!({ "own/x/rules": "", "alias": link("own/x"), "shared/rules": link("$ROOT/alias/rules") }),
        json!({ "own": null, "shared/sessions": link("$ROOT/own/sessions") }),
        // The account's home is itself a link.
        json!({ "real/hooks": "", "own": link("real"), "shared/hooks": link("$ROOT/real/hooks") }),
        // Only passed: turning the account's link would lose it.
        json!({
            "disk/config.toml": "", "own/skills": link("$ROOT/disk"),
            "shared/config.toml": link("$ROOT/own/skills/config.toml"),
        }),
        // Not linked to, but the way there would be taken out.
        json!({
            "disk/db": "", "own/state_5.sqlite": link("$ROOT/disk/db"),
            "shared/state_5.sqlite": link("$ROOT/own/state_5.sqlite"),
        }),
        // One folder down.
        json!({
            "disk/skills/a/SKILL.md": "", "own/skills": link("$ROOT/disk/skills"),
            "shared/skills/a": link("$ROOT/own/skills/a"),
        }),
        // The whole shared home.
        json!({ "disk/shared": null, "own/cache": link("$ROOT/disk"), "shared": link("$ROOT/own/cache/shared") }),
    ] {
        Two::new(&files).is_refused("leads into the home of this account");
    }
    // None of these is lost.
    for files in [
        json!({ "shared/accounts/work": null, "own": link("$ROOT/shared/accounts/work") }),
        json!({ "own/main/docs/a": "", "own/main/a": link("docs/a"), "shared": link("$ROOT/own/main") }),
        json!({
            "disk/a": "", "disk/b": "", "own/skills": link("$ROOT/disk"),
            "shared/skills/a": link("$ROOT/disk/a"),
        }),
        json!({ "own/auth.json": "", "shared/auth.json": link("$ROOT/own/auth.json") }),
        json!({ "shared/self": link("self") }),
    ] {
        Two::new(&files).layout.prepare().unwrap();
    }
}

/// Codex opens its lock so (`try_ownership` in codex-rs/state).
#[test]
fn codex_makes_its_first_maintenance_lock_in_the_shared_home() {
    let two = Two::new(&json!({}));
    assert!(two.layout.prepare().unwrap().is_empty());
    let mut open = std::fs::OpenOptions::new();
    open.read(true).write(true).create(true).truncate(false);
    open.open(two.path("own/.sqlite-maintenance.lock")).unwrap();
    assert!(two.path("shared/.sqlite-maintenance.lock").is_file());
    assert!(two.path("own/.sqlite-maintenance.lock").is_symlink());
}

#[test]
fn locks_of_the_account_stay_and_are_told() {
    let two = Two::new(&json!({
        "own/mcp-oauth-locks/one.lock": "",
        "own/.sqlite-maintenance.lock": "",
    }));
    let mcp = two.path("own/mcp-oauth-locks");
    for _again in 0..2 {
        assert_eq!(two.layout.prepare().unwrap(), std::slice::from_ref(&mcp));
        assert!(mcp.join("one.lock").is_file());
    }
    std::fs::remove_dir_all(&mcp).unwrap();
    // Codex's own databases are shared, and this lock is beside them.
    assert!(two.layout.prepare().unwrap().is_empty());
    assert!(mcp.is_symlink());
    let lock = two.path("own/.sqlite-maintenance.lock");
    assert!(lock.symlink_metadata().unwrap().is_file());
}

/// The account's home is named by a link that ends in no name.
#[test]
fn a_home_is_found_through_a_link_to_a_folder_above() {
    let link = |to: &str| json!({ "link": to });
    for (name, to, real) in [
        ("work/sub/acct", "..", "work"),
        ("work/acct", ".", "work"),
        ("acct", "work/sub/..", "work"),
    ] {
        let mut files = json!({
            "disk/rules/a": "",
            "work/sub": null,
            "shared/rules": link("$ROOT/work/rules"),
        });
        files[name] = link(to);
        files[format!("{real}/rules")] = link("$ROOT/disk/rules");
        let mut two = Two::new(&files);
        let path = |name: &str| two.path(name).display().to_string();
        two.layout = Layout::new(&path("shared"), &path(name), two.root.path());
        two.is_refused("leads into the home of this account");
    }
}

/// Where a link of the user led is nowhere else once it is turned.
#[test]
fn the_log_keeps_where_a_link_led() {
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl std::io::Write for Log {
        fn write(&mut self, text: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend(text);
            Ok(text.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let two = Two::new(&json!({ "mine/a": "", "own/skills": { "link": "$ROOT/mine" } }));
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || two.layout.prepare().unwrap());
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    for path in ["own/skills", "mine"] {
        let path = two.path(path).display().to_string();
        assert!(text.contains(&path), "{text}");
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

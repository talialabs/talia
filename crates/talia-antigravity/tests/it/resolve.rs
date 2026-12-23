//! Which `agy` an instance runs.

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use talia_antigravity::launch::Instance;
use talia_antigravity::managed::{ACTIVE, EXECUTABLE, RECORD, Runtimes, VERSIONS};
use talia_prims::SystemClock;

/// An `agy` that says it is `version`.
fn says(version: &str) -> String {
    format!("#!/bin/sh\n[ \"$1\" = --version ] && echo {version}\nexit 0\n")
}

const BROKEN: &str = "#!/bin/sh\nexit 1\n";

fn program(folder: &Path, name: &str, script: &str) -> PathBuf {
    fs::create_dir_all(folder).unwrap();
    let path = folder.join(name);
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// The server's own release, in the folder of its runtime.
fn release(managed: &Path) -> PathBuf {
    let id = "a".repeat(64);
    let script = says("1.6.1");
    let folder = managed.join(VERSIONS).join(&id);
    let path = program(&folder, EXECUTABLE, &script);
    let record = format!(
        r#"{{"releaseId":"{id}","version":"1.6.1","executable":{{"name":"{EXECUTABLE}","bytes":{}}}}}"#,
        script.len()
    );
    fs::write(folder.join(RECORD), record).unwrap();
    fs::write(managed.join(ACTIVE), format!(r#"{{"releaseId":"{id}"}}"#)).unwrap();
    path
}

fn instance(root: &Path, path: &[&Path]) -> Instance {
    instance_of(root, path, &Arc::default())
}

fn instance_of(root: &Path, path: &[&Path], runtimes: &Arc<Runtimes>) -> Instance {
    let path = std::env::join_paths(path).unwrap();
    let env = [(OsString::from("PATH"), path)].into_iter().collect();
    Instance::read("antigravity", &Value::Null, &env, root, root)
        .unwrap()
        .with_runtime(
            root.join("managed"),
            Arc::clone(runtimes),
            Arc::new(SystemClock::new()),
        )
}

#[test]
fn agents_get_the_switch_of_the_scopes_only_where_it_turns_them_off() {
    let folder = Path::new("/folder");
    let names = [talia_agent_scope::SWITCH, "KEPT"];
    for (switch, kept) in [("1", false), ("0", true), ("", true)] {
        let env = [
            (names[0].into(), switch.into()),
            (names[1].into(), "1".into()),
        ]
        .into();
        let instance = Instance::read("antigravity", &Value::Null, &env, folder, folder).unwrap();
        let env = instance.version_command(folder).env;
        let has = |name: &str| env.contains_key(std::ffi::OsStr::new(name));
        assert_eq!(names.map(has), [kept, true], "{switch:?}");
    }
}

#[tokio::test]
async fn a_broken_agy_on_path_is_only_the_last_resort() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let broken = program(&root.join("bin"), "agy", BROKEN);
    let instance = instance(root, &[&root.join("bin")]);
    instance.probe_path(true).await;
    assert_eq!(instance.executable().unwrap(), broken);
    assert!(!instance.serves_from_path(&broken));
    let own = release(&root.join("managed"));
    assert_eq!(instance.executable().unwrap(), own);
}

#[tokio::test]
async fn every_agy_on_path_is_asked_up_to_the_first_that_serves() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let old = program(&root.join("old"), "agy", &says("1.4.9"));
    let new = program(&root.join("new"), "agy", &says("1.5.1"));
    let own = release(&root.join("managed"));
    let folders = [&*root.join("old"), &*root.join("new")];

    // Nothing is known of them before they are asked.
    let asked = instance(root, &folders);
    assert_eq!(asked.executable().unwrap(), own);
    asked.probe_path(false).await;
    assert_eq!(asked.executable().unwrap(), new);
    assert!(asked.serves_from_path(&new));

    // Without one that serves, the server's own comes before one too old.
    let only_old = instance(root, &[&root.join("old")]);
    only_old.probe_path(false).await;
    assert_eq!(only_old.executable().unwrap(), own);
    fs::remove_file(root.join("managed").join(ACTIVE)).unwrap();
    assert_eq!(only_old.executable().unwrap(), old);
}

#[tokio::test]
async fn a_damaged_runtime_says_what_is_wrong() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let own = release(&root.join("managed"));
    fs::write(&own, "cut short").unwrap();
    let error = instance(root, &[]).executable().unwrap_err();
    assert!(error.contains("changed on disk"), "{error}");
}

/// A release is in use from the moment it is chosen, not only once it runs.
#[tokio::test]
async fn the_chosen_release_is_leased_until_it_is_started() {
    let temporary = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temporary.path()).unwrap();
    let own = release(&root.join("managed"));
    let runtimes = Arc::new(Runtimes::default());
    let instance = instance_of(&root, &[], &runtimes);
    let (command, lease) = instance.command(&root, &[], None).unwrap();
    assert_eq!(Path::new(&command.program), own);
    assert!(runtimes.is_leased(own.parent().unwrap()));
    drop(lease);
    assert!(!runtimes.any_leased());
}

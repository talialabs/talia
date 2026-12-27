//! Against `tests/fixtures/session-files.json`, which upstream's function
//! wrote.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::Arc;

use rusqlite::Connection;
use serde_json::Value;
use talia_acp::flavor::Flavor;
use talia_antigravity::catalog::Catalog;
use talia_antigravity::flavor::Antigravity;
use talia_antigravity::launch::Instance;
use talia_antigravity::session_files::{belongs_to_other_workspace, remove};

fn varint(out: &mut Vec<u8>, mut value: usize) {
    while value >= 0x80 {
        out.push(u8::try_from(value & 0x7f).unwrap() | 0x80);
        value >>= 7;
    }
    out.push(u8::try_from(value).unwrap());
}

fn field(out: &mut Vec<u8>, number: usize, value: &[u8]) {
    varint(out, number * 8 + 2);
    varint(out, value.len());
    out.extend_from_slice(value);
}

fn blob(row: &Value, root: &str) -> Vec<u8> {
    if row["corrupt"] == true {
        return vec![0xff; 10];
    }
    let addresses = |key: &str| {
        let list = row[key].as_array().unwrap().iter();
        list.map(|it| it.as_str().unwrap().replace("{root}", root))
            .collect::<Vec<_>>()
    };
    let noise = row["noise"] == true;
    let mut out = Vec::new();
    if noise {
        varint(&mut out, 2 * 8);
        varint(&mut out, 300);
        varint(&mut out, 3 * 8 + 1);
        out.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    }
    for address in addresses("workspaces") {
        let mut nested = Vec::new();
        field(&mut nested, 1, address.as_bytes());
        field(&mut out, 1, &nested);
    }
    if let Some(session) = row["session"].as_str() {
        field(&mut out, 6, session.as_bytes());
    }
    for address in addresses("flat") {
        field(&mut out, 7, address.as_bytes());
    }
    if noise {
        varint(&mut out, 9 * 8 + 5);
        out.extend_from_slice(&[1, 2, 3, 4]);
    }
    out
}

/// What a case has on disk.
fn lay(root: &Path, profile: &Path, case: &Value) {
    let text = root.to_str().unwrap();
    for name in ["checkout", "worktree", "attachments", "with space"] {
        fs::create_dir(root.join(name)).unwrap();
    }
    symlink(root.join("checkout"), root.join("link")).unwrap();
    let conversations = profile.join("antigravity-acp/conversations");
    fs::create_dir_all(&conversations).unwrap();
    let id = case["id"].as_str().unwrap();
    if let Some(rows) = case["rows"].as_array() {
        let file = conversations.join(format!("{id}.db"));
        let linked = case["linked"] == true;
        let target = if linked {
            root.join("elsewhere.db")
        } else {
            file.clone()
        };
        let database = Connection::open(&target).unwrap();
        database
            .execute(
                "CREATE TABLE trajectory_metadata_blob (id TEXT PRIMARY KEY, data BLOB)",
                [],
            )
            .unwrap();
        for (at, row) in rows.iter().enumerate() {
            database
                .execute(
                    "INSERT INTO trajectory_metadata_blob (id, data) VALUES (?1, ?2)",
                    rusqlite::params![at.to_string(), blob(row, text)],
                )
                .unwrap();
        }
        drop(database);
        if linked {
            symlink(target, file).unwrap();
        }
    }
    if let Some(meta) = case["meta"].as_str() {
        let file = conversations.join(format!("{id}.meta"));
        fs::write(file, meta.replace("{root}", text)).unwrap();
    }
}

#[test]
fn a_session_of_another_folder_is_told_as_upstream_tells_it() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/session-files.json")).unwrap();
    for case in cases {
        let temporary = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temporary.path()).unwrap();
        lay(&root, &root.join("profile"), &case);
        let cwd = case["cwd"]
            .as_str()
            .unwrap()
            .replace("{root}", root.to_str().unwrap());
        let id = case["id"].as_str().unwrap();
        let elsewhere = belongs_to_other_workspace(&root.join("profile"), id, &cwd);
        assert_eq!(elsewhere, case["elsewhere"] == true, "{}", case["name"]);
    }
}

/// The flavor looks in its own instance's profile.
#[tokio::test]
async fn the_adapter_does_not_resume_a_session_of_another_folder() {
    let temporary = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(temporary.path()).unwrap();
    let env = Default::default();
    let instance = Instance::read("antigravity", &Value::Null, &env, &root, &root).unwrap();
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("../fixtures/session-files.json")).unwrap();
    lay(&root, &instance.profile, &cases[0]);
    let id = cases[0]["id"].as_str().unwrap().to_owned();
    let flavor = Antigravity {
        catalog: Arc::new(Catalog::open(root.join("catalog.json"), "oauth-personal")),
        attachments_dir: root.clone(),
        random: Arc::new(talia_prims::SystemRandom),
        theirs: Default::default(),
        instance: Arc::new(instance),
    };
    let folder = |name: &str| root.join(name).display().to_string();
    let same = flavor.reopen_refusal(&id, &folder("checkout")).await;
    assert!(same.is_none(), "{same:?}");
    let other = flavor.reopen_refusal(&id, &folder("worktree")).await;
    assert_eq!(other.unwrap().code(), Some(-32602));
}

/// `removeAntigravitySessionFiles` takes only what is surely its own.
#[test]
fn a_session_of_more_folders_than_ours_stays() {
    const SESSION: &str = "00000000-0000-4000-8000-000000000001";
    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let conversations = root.join("antigravity-acp/conversations");
    fs::create_dir_all(&conversations).unwrap();
    let ours = root.join("setup");
    fs::create_dir(&ours).unwrap();
    let database = conversations.join(format!("{SESSION}.db"));
    let sidecar = conversations.join(format!("{SESSION}.meta"));
    let is_removed = |folders: &[&str]| {
        let _ = fs::remove_file(&database);
        let row = serde_json::json!({"workspaces": folders, "flat": [], "session": SESSION});
        let made = Connection::open(&database).unwrap();
        made.execute_batch("CREATE TABLE trajectory_metadata_blob (data BLOB)")
            .unwrap();
        let blob = blob(&row, root.to_str().unwrap());
        made.execute("INSERT INTO trajectory_metadata_blob VALUES (?1)", [blob])
            .unwrap();
        drop(made);
        remove(&root, SESSION, &ours);
        !database.exists()
    };
    let (own, other) = ("file://{root}/setup", "file://{root}");
    assert!(is_removed(&[own]));
    assert!(is_removed(&[own, own]));
    assert!(!is_removed(&[own, other]));
    assert!(!is_removed(&[]));
    // It is there and cannot be read, so whose it is stays unknown.
    fs::create_dir(&sidecar).unwrap();
    assert!(!is_removed(&[own]));
}

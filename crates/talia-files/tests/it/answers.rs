//! Each recorded request, asked of talia over the same files.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use talia_app::{RpcError, Want};
use talia_contracts::ServerSettings;
use talia_files::Files;
use talia_kernel::{Cause, SettingsReader, WorktreeRestore};
use talia_model::Thread;
use talia_store::{Query, Store};

use crate::home::in_empty_home;
use crate::sandbox::Sandbox;

#[derive(Deserialize)]
struct Recorded {
    name: String,
    payload: Value,
    exit: Value,
    /// What a save left in the file, in base64.
    after: Option<String>,
}

fn sha256(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Long file contents and listings are recorded as their length and hash.
fn short(value: Value) -> Value {
    match value {
        Value::String(text) if text.encode_utf16().count() > 2000 => {
            json!({ "sha256": sha256(&text), "length": text.encode_utf16().count() })
        }
        Value::Array(items) if items.len() > 300 => {
            let count = items.len();
            json!({ "sha256": sha256(&Value::Array(items).to_string()), "items": count })
        }
        Value::Array(items) => items.into_iter().map(short).collect(),
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(name, item)| (name, short(item)))
                .collect::<Map<_, _>>(),
        ),
        other => other,
    }
}

fn replace(value: &Value, from: &str, to: &str) -> Value {
    serde_json::from_str(&value.to_string().replace(from, to)).expect("still JSON")
}

/// Asks `ask` every recorded request and compares the exit, keys in order.
async fn compare<F, Fut>(tree: &str, expected: &str, ask: F)
where
    F: Fn(Arc<Files>, Value) -> Fut,
    Fut: Future<Output = Result<Value, RpcError>>,
{
    let sandbox = Sandbox::new(tree);
    let wrong = differences(&sandbox, &sandbox.files().await, expected, &ask).await;
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The recorded requests `ask` answers differently.
async fn differences<F, Fut>(
    sandbox: &Sandbox,
    files: &Arc<Files>,
    expected: &str,
    ask: &F,
) -> Vec<String>
where
    F: Fn(Arc<Files>, Value) -> Fut,
    Fut: Future<Output = Result<Value, RpcError>>,
{
    let recorded: Vec<Recorded> = serde_json::from_str(expected).expect("recorded answers");
    let mut wrong = Vec::new();
    for case in recorded {
        let payload = replace(&case.payload, "<root>", sandbox.root_text());
        let exit = match ask(Arc::clone(files), payload.clone()).await {
            Ok(value) => json!({ "_tag": "Success", "value": value }),
            Err(RpcError::Fail(error)) => {
                json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] })
            }
            Err(other) => json!({ "defect": other.to_string() }),
        };
        if let Some(theirs) = &case.after {
            let written = payload["cwd"]
                .as_str()
                .zip(exit["value"]["relativePath"].as_str())
                .and_then(|(cwd, path)| std::fs::read(Path::new(cwd).join(path)).ok())
                .map(|bytes| STANDARD.encode(bytes));
            if written.as_ref() != Some(theirs) {
                wrong.push(format!("{}: the file holds {written:?}", case.name));
            }
        }
        let ours = short(replace(&exit, sandbox.root_text(), "<root>")).to_string();
        let theirs = case.exit.to_string();
        if ours != theirs {
            wrong.push(format!(
                "{}\n  upstream: {theirs}\n  talia:    {ours}",
                case.name
            ));
        }
    }
    wrong
}

#[tokio::test]
async fn reads_as_upstream_does() {
    compare(
        include_str!("../upstream/trees/read.json"),
        include_str!("../upstream/expected/read.json"),
        |files, payload| async move { files.read_file(&payload).await },
    )
    .await;
}

#[tokio::test]
async fn browses_as_upstream_does() {
    compare(
        include_str!("../upstream/trees/browse.json"),
        include_str!("../upstream/expected/browse.json"),
        |files, payload| async move { files.browse(&payload).await },
    )
    .await;
}

#[tokio::test]
async fn describes_paths_as_upstream_does() {
    compare(
        include_str!("../upstream/trees/metadata.json"),
        include_str!("../upstream/expected/metadata.json"),
        |files, payload| async move { files.get_metadata(&payload).await },
    )
    .await;
}

/// The recorded searches for this CPU. The engine's matcher scores some paths
/// otherwise on ARM than on x86-64, upstream's as ours, on a Mac as on Linux:
/// upstream's ARM answers that differ are in `search.arm64.json`.
fn recorded_searches() -> String {
    let x86 = include_str!("../upstream/expected/search.json");
    if !cfg!(target_arch = "aarch64") {
        return x86.to_owned();
    }
    let arm = include_str!("../upstream/expected/search.arm64.json");
    let mut recorded: Vec<Value> = serde_json::from_str(x86).expect("recorded answers");
    let arm: Vec<Value> = serde_json::from_str(arm).expect("recorded answers");
    for other in arm {
        let case = recorded
            .iter_mut()
            .find(|case| case["name"] == other["name"])
            .expect("a case of that name");
        *case = other;
    }
    Value::Array(recorded).to_string()
}

#[test]
fn searches_as_upstream_does() {
    in_empty_home("answers::searches_as_upstream_does", async {
        compare(
            include_str!("../upstream/trees/ranked.json"),
            &recorded_searches(),
            |files, payload| async move { files.search_entries(&payload).await },
        )
        .await;
    });
}

/// With a submodule and an excluded file, which only upstream's engine lists:
/// the answers hold the same entries, but equally ranked ones may swap.
#[test]
fn hides_what_only_upstreams_walker_lists() {
    in_empty_home("answers::hides_what_only_upstreams_walker_lists", async {
        let sandbox = Sandbox::new(include_str!("../upstream/trees/find.json"));
        let files = sandbox.files().await;
        let recorded: Vec<Recorded> =
            serde_json::from_str(include_str!("../upstream/expected/walkers.json"))
                .expect("recorded answers");
        for case in recorded {
            let payload = replace(&case.payload, "<root>", sandbox.root_text());
            let ours = files.search_entries(&payload).await.expect("an answer");
            let theirs = &case.exit["value"];
            assert_eq!(ours["truncated"], theirs["truncated"], "{}", case.name);
            assert_eq!(sorted(&ours), sorted(theirs), "{}", case.name);
        }
    });
}

fn sorted(listing: &Value) -> Vec<String> {
    let mut entries: Vec<String> = listing["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(Value::to_string)
        .collect();
    entries.sort();
    entries
}

/// Asks for each recorded folder's content index until it is built.
async fn build_content_indexes(sandbox: &Sandbox, files: &Files, expected: &str) {
    let recorded: Vec<Recorded> = serde_json::from_str(expected).expect("recorded answers");
    let deadline = Instant::now() + Duration::from_secs(20);
    for case in recorded {
        let payload = replace(&case.payload, "<root>", sandbox.root_text());
        let cwd = payload["cwd"].as_str().expect("a folder");
        while !files.content_index_ready(cwd).await {
            assert!(Instant::now() < deadline, "no content index for {cwd}");
            tokio::task::yield_now().await;
        }
    }
}

#[test]
fn searches_contents_as_upstream_does() {
    in_empty_home("answers::searches_contents_as_upstream_does", async {
        let sandbox = Sandbox::new(include_str!("../upstream/trees/grep.json"));
        let files = sandbox.files().await;
        let expected = include_str!("../upstream/expected/contents.json");
        build_content_indexes(&sandbox, &files, expected).await;
        let wrong = differences(&sandbox, &files, expected, &|files, payload| async move {
            files.search_contents(&payload).await
        })
        .await;
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

#[test]
fn searches_contents_before_the_index_as_upstream_does() {
    in_empty_home(
        "answers::searches_contents_before_the_index_as_upstream_does",
        async {
            let sandbox = Sandbox::new(include_str!("../upstream/trees/grep.json"));
            let files = sandbox.files().await;
            let expected = include_str!("../upstream/expected/gitgrep.json");
            // A folder git cannot search waits for the index.
            build_content_indexes(&sandbox, &files, expected).await;
            let wrong = differences(&sandbox, &files, expected, &|files, payload| async move {
                files.search_contents_before_index(&payload).await
            })
            .await;
            assert!(wrong.is_empty(), "{}", wrong.join("\n"));
        },
    );
}

#[test]
fn lists_as_upstream_does() {
    in_empty_home("answers::lists_as_upstream_does", async {
        compare(
            include_str!("../upstream/trees/find.json"),
            include_str!("../upstream/expected/list.json"),
            |files, payload| async move { files.list_entries(&payload).await },
        )
        .await;
    });
}

#[test]
fn lists_ignored_files_as_upstream_does() {
    in_empty_home("answers::lists_ignored_files_as_upstream_does", async {
        compare(
            include_str!("../upstream/trees/find.json"),
            include_str!("../upstream/expected/ignored.json"),
            |files, payload| async move { files.list_ignored_files(&payload).await },
        )
        .await;
    });
}

#[test]
fn ranks_recent_work_as_upstream_does() {
    in_empty_home("answers::ranks_recent_work_as_upstream_does", async {
        let sandbox = Sandbox::new(include_str!("../upstream/trees/recent.json"));
        let files = sandbox.files().await;
        let expected = include_str!("../upstream/expected/recent.json");
        let ask =
            |files: Arc<Files>, payload: Value| async move { files.search_entries(&payload).await };
        // The engine reads git's status behind the first search.
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let wrong = differences(&sandbox, &files, expected, &ask).await;
            if wrong.is_empty() {
                return;
            }
            assert!(Instant::now() < deadline, "{}", wrong.join("\n"));
            tokio::task::yield_now().await;
        }
    });
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

/// The project, the threads and the settings `cases/write.mjs` makes
/// upstream's server know.
async fn known_to_the_server(sandbox: &Sandbox) -> Arc<Files> {
    let store: Store = sandbox.store().await;
    let root = sandbox.root_text().to_owned();
    store
        .write(move |tx| {
            let tracked = json!([{ "path": format!("{root}/write/tracked"), "name": "tracked" }]);
            tx.run(
                "INSERT INTO projection_projects
                   (project_id, title, workspace_root, scripts_json, tracked_folders_json,
                    created_at, updated_at)
                 VALUES ('project:write', 'Write', ?1, '[]', ?2, 'x', 'x')",
                [format!("{root}/write/registered"), tracked.to_string()],
            )?;
            for thread in ["threadwt", "stray"] {
                let payload = json!({ "worktreePath": format!("{root}/write/{thread}") });
                tx.run(
                    "INSERT INTO orchestration_v2_projection_threads
                       (thread_id, project_id, title, default_provider, runtime_mode,
                        interaction_mode, created_at, updated_at, payload_json)
                     VALUES (?1, 'project:write', ?1, 'claudeAgent', 'full-access', 'default',
                             'x', 'x', ?2)",
                    [format!("thread:{thread}"), payload.to_string()],
                )?;
            }
            Ok::<_, talia_store::Error>(())
        })
        .await
        .expect("the rows");
    let settings: ServerSettings = serde_json::from_value(json!({
        "worktreesDirectory": "~/wt",
        "previousWorktreesDirectories": ["~/old-wt"],
    }))
    .expect("settings");
    sandbox.files_with(store, Want::ready(Arc::new(Settings(Arc::new(settings)))))
}

#[test]
fn writes_as_upstream_does() {
    in_empty_home("answers::writes_as_upstream_does", async {
        let sandbox = Sandbox::new(include_str!("../upstream/trees/write.json"));
        let files = known_to_the_server(&sandbox).await;
        let expected = include_str!("../upstream/expected/write.json");
        let wrong = differences(&sandbox, &files, expected, &|files, payload| async move {
            files.write_file(&payload).await
        })
        .await;
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    });
}

/// The projects `cases/favicon.mjs` makes upstream's server know, with the
/// icon each names, and `vanished` without its folder.
async fn projects_with_icons(sandbox: &Sandbox, recorded: &[Recorded]) -> Arc<Files> {
    let store = sandbox.store().await;
    let root = sandbox.root_text().to_owned();
    let names: Vec<String> = recorded
        .iter()
        .map(|case| case.name.clone())
        .filter(|name| name != "elsewhere" && name != "nowhere")
        .collect();
    let folder = format!("{root}/favicon");
    store
        .write(move |tx| {
            for name in names {
                let named = match name.as_str() {
                    "named" => Some("brand/own.webp".to_owned()),
                    "gone" => Some("brand/missing.png".to_owned()),
                    "outsider" => Some(format!("{folder}/elsewhere/shared.png")),
                    "wrong" => Some("notes.txt".to_owned()),
                    _ => None,
                };
                tx.run(
                    "INSERT INTO projection_projects
                       (project_id, title, workspace_root, scripts_json, favicon_path,
                        created_at, updated_at)
                     VALUES (?1, ?1, ?2, '[]', ?3, 'x', 'x')",
                    (&name, format!("{folder}/{name}"), named),
                )?;
            }
            Ok::<_, talia_store::Error>(())
        })
        .await
        .expect("the rows");
    std::fs::remove_dir_all(sandbox.root.join("favicon/vanished")).expect("removed");
    sandbox.files_with(store, Want::absent())
}

/// The name and the path of the icon, the error, and the bytes that would be
/// served. What `talia-web` makes of them is its own test's.
#[tokio::test]
async fn finds_icons_as_upstream_does() {
    let sandbox = Sandbox::new(include_str!("../upstream/trees/favicon.json"));
    let recorded: Vec<Recorded> =
        serde_json::from_str(include_str!("../upstream/expected/favicon.json"))
            .expect("recorded answers");
    let files = projects_with_icons(&sandbox, &recorded).await;
    let favicons = files.favicons();
    let mut wrong = Vec::new();
    for case in recorded {
        let payload = replace(&case.payload, "<root>", sandbox.root_text());
        let mut served = None;
        let exit = match favicons.locate(&payload["resource"]).await {
            Ok(found) => {
                served = Some(favicons.file(&found.source).await);
                let mut value = json!({ "name": found.name });
                if let Some(path) = found.source_path {
                    value["sourcePath"] = path.into();
                }
                json!({ "_tag": "Success", "value": value })
            }
            Err(error) => {
                json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] })
            }
        };
        let ours = replace(&exit, sandbox.root_text(), "<root>").to_string();
        let theirs = case.exit.to_string();
        if ours != theirs {
            wrong.push(format!(
                "{}\n  upstream: {theirs}\n  talia:    {ours}",
                case.name
            ));
        }
        let (Some(file), Some(theirs)) = (served, case.after) else {
            continue;
        };
        let ours = match file {
            None => "404".to_owned(),
            // The image inside is picked where it is served.
            Some(path) if path.extension().is_some_and(|x| x == "icns") => continue,
            Some(path) => {
                let bytes = std::fs::read(path).expect("the icon");
                let hash: String = Sha256::digest(bytes)
                    .iter()
                    .map(|byte| format!("{byte:02x}"))
                    .collect();
                let kind = theirs.split(' ').next().unwrap_or_default();
                format!("{kind} {hash}")
            }
        };
        if ours != theirs {
            wrong.push(format!("{}: serves {ours}, upstream {theirs}", case.name));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn finds_a_new_file_as_soon_as_it_is_saved() {
    in_empty_home("answers::finds_a_new_file_as_soon_as_it_is_saved", async {
        let sandbox = Sandbox::new(r#"[{"path":"base/worktrees/repo/feat/kept.txt"}]"#);
        let files = sandbox.files().await;
        let cwd = format!("{}/base/worktrees/repo/feat", sandbox.root_text());
        let search = json!({ "cwd": cwd, "query": "quux", "limit": 10 });
        let found = files.search_entries(&search).await.expect("a search");
        assert_eq!(found["entries"], json!([]));
        let save = json!({ "cwd": cwd, "relativePath": "src/quux.ts", "contents": "x" });
        files.write_file(&save).await.expect("a save");
        let found = files.search_entries(&search).await.expect("a search");
        assert_eq!(found["entries"][0]["path"], "src/quux.ts", "{found}");
    });
}

#[test]
fn a_save_that_says_what_it_read_overwrites_nothing_newer() {
    let test = "answers::a_save_that_says_what_it_read_overwrites_nothing_newer";
    in_empty_home(test, async {
        let sandbox = Sandbox::new(r#"[{"path":"base/worktrees/repo/feat/kept.txt"}]"#);
        let files = sandbox.files().await;
        let cwd = format!("{}/base/worktrees/repo/feat", sandbox.root_text());
        let file = std::path::Path::new(&cwd).join("kept.txt");
        let on_disk = || std::fs::read(&file).expect("the file");
        let save = |contents: &str, expected: Value| {
            let payload = json!({ "cwd": cwd, "relativePath": "kept.txt", "contents": contents,
                "expected": expected });
            let files = Arc::clone(&files);
            async move { files.write_file(&payload).await }
        };
        let is_changed = |answer: Result<Value, RpcError>| {
            let Err(RpcError::Fail(error)) = answer else {
                panic!("written: {answer:?}");
            };
            assert_eq!(error["_tag"], "ProjectFileChangedError", "{error}");
        };

        // As it was read, without its byte order mark, which stays.
        std::fs::write(&file, "\u{feff}a longer text").expect("a write");
        let read = json!({ "cwd": cwd, "relativePath": "kept.txt" });
        let read = files.read_file(&read).await.expect("a read");
        let known = sha256(read["contents"].as_str().expect("contents"));
        save("mine", json!(known)).await.expect("a save");
        assert_eq!(on_disk(), "\u{feff}mine".as_bytes());

        // The agent wrote in between, or deleted the file.
        std::fs::write(&file, "the agent's").expect("a write");
        is_changed(save("mine too", json!(sha256("mine"))).await);
        assert_eq!(on_disk(), b"the agent's");
        std::fs::remove_file(&file).expect("gone");
        is_changed(save("mine too", json!(sha256("the agent's"))).await);
        assert!(!file.exists());

        // One that cannot be a hash is no save without a check.
        std::fs::write(&file, "the agent's").expect("a write");
        assert!(save("mine too", json!(null)).await.is_err());
        assert_eq!(on_disk(), b"the agent's");
    });
}

/// Which worktrees are unfinished is talia-vcs's to know.
struct Half;

#[async_trait::async_trait]
impl WorktreeRestore for Half {
    async fn removed(&self, _thread: &Thread) -> Option<String> {
        None
    }
    async fn restore(&self, _thread: &Thread) -> Result<(), Cause> {
        Ok(())
    }
    async fn set_up(&self, _thread: &Thread) -> Result<bool, Cause> {
        Ok(false)
    }
    async fn unfinished(&self, folder: &std::path::Path) -> Option<String> {
        let half = folder.components().any(|it| it.as_os_str() == "half");
        half.then(|| "git did not finish it.".to_owned())
    }
}

#[test]
fn nothing_is_written_into_an_unfinished_worktree() {
    let test = "answers::nothing_is_written_into_an_unfinished_worktree";
    in_empty_home(test, async {
        let sandbox = Sandbox::new(
            r#"[{"path":"base/worktrees/repo/half/kept.txt","text":"kept"},
                {"path":"base/worktrees/repo/whole/kept.txt","text":"kept"}]"#,
        );
        let files = sandbox.files().await;
        files.heed(Want::ready(Arc::new(Half)));
        let repo = format!("{}/base/worktrees/repo", sandbox.root_text());
        // The project is the half worktree, or the file lies in one below it.
        for (cwd, path) in [("half", "kept.txt"), ("half", "new/file.txt")] {
            let cwd = format!("{repo}/{cwd}");
            let save = json!({ "cwd": cwd, "relativePath": path, "contents": "mine" });
            let Err(RpcError::Fail(error)) = files.write_file(&save).await else {
                panic!("written: {path}");
            };
            assert_eq!(error["_tag"], "ProjectWriteFileError", "{error}");
            assert_eq!(error["message"], "git did not finish it.", "{error}");
        }
        let half = std::path::Path::new(&repo).join("half");
        assert!(!half.join("new").exists());
        let kept = std::fs::read_to_string(half.join("kept.txt")).expect("the file");
        assert_eq!(kept, "kept");
        let cwd = format!("{repo}/whole");
        let save = json!({ "cwd": cwd, "relativePath": "kept.txt", "contents": "mine" });
        files.write_file(&save).await.expect("a save");
    });
}

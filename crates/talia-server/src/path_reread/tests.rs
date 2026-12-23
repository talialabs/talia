use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;

use talia_prims::ManualClock;

use super::*;
use crate::login_path::{add_names, changes, read_shell};

const CASES: &str = include_str!("../../tests/login_path/cases.json");
/// What upstream's `refreshPathFromLoginShell` made of them.
const EXPECTED: &str = include_str!("../../tests/login_path/expected.json");
const TEN_SECONDS: std::time::Duration = std::time::Duration::from_secs(10);

/// A "login shell" that has `path` as a program started with it has, runs
/// `body` for a profile and then the command, without reading anybody's own.
fn write_shell(at: &Path, path: &str, body: &str) {
    let script = format!("#!/bin/sh\nPATH='{path}'\nexport PATH\n{body}\nexec /bin/sh -c \"$2\"\n");
    std::fs::write(at, script).unwrap();
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The `PATH` a start takes up, with its names.
async fn started(
    state: &Path,
    shell: &Path,
    inherited: &str,
    body: &str,
) -> (String, Option<String>) {
    write_shell(shell, inherited, body);
    let read = read_shell(shell.to_str().map(str::to_owned), None).await;
    let set = |name: &str| (name == "PATH").then(|| inherited.to_owned());
    let mut changes = changes(&set, &read, None, &[]);
    let folder = folder_for(state).unwrap();
    let found = read.get("PATH").map(String::as_str);
    add_names(&mut changes, set("PATH"), found, &folder);
    let path = changes.iter().find(|(name, _)| *name == "PATH");
    let multishell = read.get("FNM_MULTISHELL_PATH").cloned();
    (path.unwrap().1.clone(), multishell)
}

/// The folders a lookup goes through, each once.
fn effective(path: &str) -> String {
    let mut folders: Vec<String> = Vec::new();
    for folder in without_links(path).split(':') {
        if !folders.iter().any(|it| it == folder) {
            folders.push(folder.to_owned());
        }
    }
    folders.join(":")
}

#[tokio::test]
async fn the_folders_are_upstreams_in_upstreams_order() {
    // Folders that were there keep their places, the start's among them: these
    // three differ from upstream in that alone.
    let own: HashMap<&str, &[&str]> = HashMap::from([
        (
            "ahead and last at once, with one that was there",
            &["/p/own:/usr/bin:/bin", "/p/a:/p/own:/usr/bin:/bin:/p/b"][..],
        ),
        (
            "fnm gives each shell a folder of its own",
            &[
                "/p/fnm/1/bin:/usr/bin:/bin",
                "/p/fnm/2/bin:/p/fnm/1/bin:/usr/bin:/bin",
                "/p/fnm/3/bin:/p/fnm/1/bin:/usr/bin:/bin",
            ][..],
        ),
        (
            "between two folders that were there",
            &["/usr/bin:/bin", "/usr/bin:/bin:/p/between"][..],
        ),
    ]);
    let cases: Vec<serde_json::Value> = serde_json::from_str(CASES).unwrap();
    let expected: HashMap<String, Vec<String>> = serde_json::from_str(EXPECTED).unwrap();
    assert_eq!(cases.len(), expected.len());
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let shell = tmp.path().join("bash");
        let shells: Vec<&str> = case["shells"]
            .as_array()
            .unwrap()
            .iter()
            .map(|body| body.as_str().unwrap())
            .collect();
        let inherited = case["inherited"].as_str().unwrap();
        let (path, multishell) = started(tmp.path(), &shell, inherited, shells[0]).await;
        let clock = ManualClock::default();
        let reread = Reread::new(
            &path,
            shell.to_str().map(str::to_owned),
            multishell,
            Arc::new(clock.clone()),
        );
        let mut found = vec![effective(&path)];
        for body in &shells[1..] {
            write_shell(&shell, &path, body);
            clock.advance(TEN_SECONDS).await;
            reread.reread(Rescan::Providers).await;
            found.push(effective(&path));
        }
        match own.get(name) {
            Some(own) => assert_eq!(found, *own, "{name}"),
            None => assert_eq!(found, expected[name], "{name}"),
        }
    }
}

struct Counted {
    _tmp: tempfile::TempDir,
    runs: PathBuf,
    reread: Reread,
    clock: ManualClock,
    path: String,
}

impl Counted {
    async fn new(body: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let shell = tmp.path().join("bash");
        let runs = tmp.path().join("runs");
        let (path, _) = started(tmp.path(), &shell, "/usr/bin:/bin", "").await;
        let counted = format!("echo run >> '{}'\n{body}", runs.display());
        write_shell(&shell, &path, &counted);
        let clock = ManualClock::default();
        let reread = Reread::new(
            &path,
            shell.to_str().map(str::to_owned),
            None,
            Arc::new(clock.clone()),
        );
        Self {
            _tmp: tmp,
            runs,
            reread,
            clock,
            path,
        }
    }

    fn runs(&self) -> usize {
        std::fs::read_to_string(&self.runs).map_or(0, |runs| runs.lines().count())
    }
}

#[tokio::test]
async fn rescans_at_once_run_one_shell_and_each_kind_keeps_its_answer() {
    let at = Counted::new("").await;
    tokio::join!(
        at.reread.reread(Rescan::Providers),
        at.reread.reread(Rescan::SourceControl),
        at.reread.reread(Rescan::Providers),
    );
    assert_eq!(at.runs(), 1);
    at.reread.reread(Rescan::Providers).await;
    at.reread.reread(Rescan::SourceControl).await;
    assert_eq!(at.runs(), 1);
    at.clock.advance(TEN_SECONDS).await;
    at.reread.reread(Rescan::SourceControl).await;
    assert_eq!(at.runs(), 2);
    // The other's answer is as old as its own read.
    at.reread.reread(Rescan::Providers).await;
    assert_eq!(at.runs(), 3);
}

#[tokio::test]
async fn a_shell_that_takes_too_long_changes_nothing() {
    let at = Arc::new(Counted::new("PATH=/p/late:$PATH; sleep 600").await);
    let reading = {
        let at = Arc::clone(&at);
        tokio::spawn(async move { at.reread.reread(Rescan::Providers).await })
    };
    while at.clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    at.clock.advance(LIMIT).await;
    reading.await.unwrap();
    assert_eq!(effective(&at.path), "/usr/bin:/bin");
}

#[test]
fn a_talia_started_by_one_takes_its_names_as_the_folders_they_lead_to() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = folder_for(tmp.path()).unwrap();
    link(&folder, &["/p/ahead".to_owned()], &["/p/after".to_owned()]).unwrap();
    let path = start_path("/usr/bin", Some("/usr/bin"), &folder).unwrap();
    assert_eq!(path.split(':').count(), 2 * BLOCK + 1);
    assert_eq!(without_links(&path), "/p/ahead:/usr/bin:/p/after");
}

#[test]
fn the_links_of_servers_that_are_gone_are_taken_away() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join(MARK);
    // No process has so high an id; the first one is running.
    let (gone, running) = (root.join("999999999"), root.join("1"));
    for folder in [&gone, &running] {
        link(folder, &["/p".to_owned()], &[]).unwrap();
    }
    clear(tmp.path());
    assert!(!gone.exists() && running.exists());
}

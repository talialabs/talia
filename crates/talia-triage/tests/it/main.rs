//! A server's triage sessions, with a source repository on disk.

#![allow(clippy::unwrap_used)]

mod prune;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::{Need, ServerOptions};
use talia_contracts_rpc::ServerPrepareTriageInput;
use talia_kernel::Env;
use talia_prims::{ManualClock, SystemRandom, Uuids};
use talia_triage::{Triage, TriageFeature};
use tempfile::TempDir;

/// 2026-01-02T03:04:05.060Z.
const START: i64 = 1_767_323_045_060;

fn variables(home: &Path) -> talia_git::Env {
    let mut variables = talia_git::Env::new();
    variables.insert("PATH".into(), std::env::var_os("PATH").unwrap());
    variables.insert("HOME".into(), home.into());
    variables.insert("GIT_CONFIG_NOSYSTEM".into(), "1".into());
    for name in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] {
        variables.insert(name.into(), "t".into());
    }
    for name in ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] {
        variables.insert(name.into(), "t@example.invalid".into());
    }
    variables
}

fn git(home: &Path, cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(variables(home))
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

struct Machine {
    folder: TempDir,
    repository: PathBuf,
    /// The commit the server says it was built from, the middle of three.
    built: String,
    newest: String,
    clock: Arc<ManualClock>,
}

impl Machine {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().to_owned();
        let repository = folder.path().join("repository");
        std::fs::create_dir(&repository).unwrap();
        git(&home, &repository, &["init", "--quiet", "-b", "main"]);
        let commit = |a: &str| {
            std::fs::write(repository.join("a"), a).unwrap();
            git(&home, &repository, &["add", "--all"]);
            git(&home, &repository, &["commit", "--quiet", "-m", a]);
        };
        // A file that the newest commit moves and changes.
        let lines: String = (0..20).map(|line| format!("line {line}\n")).collect();
        commit("zero");
        std::fs::write(repository.join("here"), &lines).unwrap();
        commit("one");
        let built = git(&home, &repository, &["rev-parse", "--short", "HEAD"]);
        std::fs::remove_file(repository.join("here")).unwrap();
        std::fs::write(repository.join("there"), lines + "more\n").unwrap();
        commit("two");
        let newest = git(&home, &repository, &["rev-parse", "HEAD"]);
        Self {
            folder,
            repository,
            built,
            newest,
            clock: Arc::new(ManualClock::at(START)),
        }
    }

    fn base(&self) -> PathBuf {
        self.folder.path().join("base")
    }

    fn server(&self, version: Option<String>, repository: &Path) -> Triage {
        let clock = Arc::clone(&self.clock);
        let env = Env {
            clock: clock.clone(),
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
        };
        let options = ServerOptions {
            host: None,
            port: 0,
            base_dir: self.base(),
            state_dir: self.base().join("userdata"),
            cwd: self.folder.path().to_owned(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        };
        let feature = TriageFeature {
            repository: repository.to_string_lossy().into_owned(),
            version,
            variables: variables(self.folder.path()),
        };
        Triage::new(
            Need::ready(Arc::new(env)),
            Need::ready(Arc::new(options)),
            feature,
        )
    }

    fn context(&self) -> String {
        std::fs::read_to_string(
            self.base()
                .join("userdata/triage/2026-01-02T03-04-05-060Z/context.md"),
        )
        .unwrap()
    }
}

fn input() -> ServerPrepareTriageInput {
    serde_json::from_value(json!({ "client": { "label": "Desk" } })).unwrap()
}

fn prompt(machine: &Machine) -> Value {
    let file = machine
        .base()
        .join("userdata/triage/2026-01-02T03-04-05-060Z/triage-playbook.md");
    json!({ "prompt": format!("Read [triage-playbook.md]({}) and follow it. ", file.display()) })
}

#[tokio::test]
async fn a_session_has_its_files_and_the_source_it_was_built_from() {
    let machine = Machine::new();
    let version = Some(format!("talia {}\nweb app x\n", machine.built));
    let triage = machine.server(version, &machine.repository);

    assert_eq!(triage.prepare(input()).await.unwrap(), prompt(&machine));
    let directory = machine.base().join("source").join(&machine.built);
    let context = machine.context();
    assert!(
        context.contains("Started from: Desk (the client"),
        "{context}"
    );
    assert!(context.contains(&format!(
        "The server is cloning the source it was built from:\n\n    {}  (commit {})",
        directory.display(),
        machine.built
    )));
    assert!(context.contains(&format!("talia {}); this session", machine.built)));
    let playbook = std::fs::read_to_string(
        machine
            .base()
            .join("userdata/triage/2026-01-02T03-04-05-060Z/triage-playbook.md"),
    )
    .unwrap();
    assert!(playbook.contains("# talia triage playbook"));
    assert!(!playbook.contains("T3 Code"));

    triage.drain().await;
    assert_eq!(std::fs::read_to_string(directory.join("a")).unwrap(), "one");
    let left = std::fs::read_dir(machine.base().join("source-staging")).unwrap();
    assert_eq!(left.count(), 0);

    triage.prepare(input()).await.unwrap();
    assert!(
        machine
            .context()
            .contains("The server cloned the source it was built from")
    );
}

#[tokio::test]
async fn a_server_that_does_not_know_its_commit_takes_main() {
    let machine = Machine::new();
    let triage = machine.server(None, &machine.repository);
    triage.prepare(input()).await.unwrap();
    assert!(
        machine
            .context()
            .contains("main, since it does not know which commit it was built from")
    );
    triage.drain().await;
    let directory = machine.base().join("source").join(&machine.newest);
    assert_eq!(std::fs::read_to_string(directory.join("a")).unwrap(), "two");
}

#[tokio::test]
async fn a_source_that_cannot_be_had_is_said_and_the_session_still_starts() {
    let machine = Machine::new();
    let nowhere = machine.folder.path().join("nowhere");
    let triage = machine.server(None, &nowhere);
    assert_eq!(triage.prepare(input()).await.unwrap(), prompt(&machine));
    assert!(
        machine
            .context()
            .contains("The server could not clone its source: "),
        "{}",
        machine.context()
    );

    // A folder somebody else left half done is not taken for the clone.
    let directory = machine.base().join("source").join(&machine.built);
    std::fs::create_dir_all(&directory).unwrap();
    let version = Some(format!("talia {}", machine.built));
    let triage = machine.server(version, &machine.repository);
    triage.prepare(input()).await.unwrap();
    assert!(machine.context().contains("is not a complete checkout of"));
}

#[tokio::test]
async fn files_that_cannot_be_written_fail_the_call() {
    let machine = Machine::new();
    std::fs::create_dir_all(machine.base()).unwrap();
    std::fs::write(machine.base().join("userdata"), "not a folder").unwrap();
    let triage = machine.server(None, &machine.repository);
    assert!(triage.prepare(input()).await.is_err());
    triage.stop().await;
}

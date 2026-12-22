//! The one-click update of a made-up npm installation: a scripted `npm` stands
//! in for the registry and the installer.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_maintenance::{Instances, Maintenance, Program, Runner};
use talia_prims::ManualClock;

use crate::installs::{NoNetwork, executable};

const NPM: &str = r#"#!/bin/sh
case "$1" in
view) echo '"2.0.0"' ;;
outdated) echo '{"@openai/codex":{"latest":"2.0.0"}}'; exit 1 ;;
install)
    if [ -e "$ROOT/broken" ]; then
        echo 'npm error code EACCES' >&2
        echo 'npm error syscall rename' >&2
        echo 'npm error Error: EACCES: permission denied' >&2
        echo 'npm error A complete log of this run can be found in: x' >&2
        exit 243
    fi
    echo "changed 1 package"
    : > "$ROOT/updated" ;;
esac
"#;

struct Machine {
    root: PathBuf,
    working: bool,
    states: Mutex<Vec<Value>>,
}

impl Machine {
    fn version(&self) -> &'static str {
        if self.root.join("updated").exists() {
            "2.0.0"
        } else {
            "1.0.0"
        }
    }

    fn env(&self) -> talia_claude_cli::options::Env {
        let path = format!("{}:/bin:/usr/bin", self.root.join("node/bin").display());
        [
            ("PATH".into(), path.into()),
            ("ROOT".into(), self.root.clone().into()),
        ]
        .into_iter()
        .collect()
    }
}

#[async_trait]
impl Instances for Machine {
    fn program(&self, _instance: &str) -> Option<Program> {
        Some(Program {
            driver: "codex".to_owned(),
            binary: "codex".to_owned(),
            env: self.env(),
            server: self.env(),
            home: self.root.join("home"),
            version: Some(self.version().to_owned()),
        })
    }

    fn enabled(&self) -> Vec<String> {
        vec!["codex".to_owned()]
    }

    fn list(&self) -> Vec<Value> {
        vec![
            self.states
                .lock()
                .unwrap()
                .last()
                .cloned()
                .unwrap_or_default(),
        ]
    }

    fn show(&self, instances: &[String], state: Option<Value>) {
        assert_eq!(instances, ["codex"]);
        self.states.lock().unwrap().push(state.unwrap_or_default());
    }

    async fn check(&self, _instance: &str) -> Option<Value> {
        Some(json!({"installed": true, "status": "ready", "version": self.version()}))
    }

    async fn working(&self, _instances: &[String]) -> bool {
        self.working
    }
}

fn machine(root: &Path, working: bool) -> Arc<Machine> {
    let package = root.join("node/lib/node_modules/@openai/codex/bin/codex.js");
    executable(&package, "#!/bin/sh\n");
    executable(&root.join("node/bin/npm"), NPM);
    std::os::unix::fs::symlink(&package, root.join("node/bin/codex")).unwrap();
    Arc::new(Machine {
        root: root.to_owned(),
        working,
        states: Mutex::default(),
    })
}

fn maintenance() -> Arc<Maintenance> {
    let clock = Arc::new(ManualClock::at(0));
    Arc::new(Maintenance::new(Arc::new(NoNetwork), clock))
}

/// What each state said, after an update of `machine`.
async fn update(machine: &Arc<Machine>) -> Vec<(String, String)> {
    let clock = Arc::new(ManualClock::at(0));
    let instances: Arc<dyn Instances> = machine.clone();
    let runner = Runner::with_drain(maintenance(), instances, clock, Duration::ZERO);
    runner.update("codex", None).await.unwrap();
    let states = machine.states.lock().unwrap();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    states
        .iter()
        .map(|state| (text(&state["status"]), text(&state["message"])))
        .collect()
}

fn last(states: &[(String, String)]) -> (&str, &str) {
    let (status, message) = states.last().unwrap();
    (status, message)
}

#[tokio::test]
async fn an_update_runs_the_installer_and_checks_what_it_left() {
    let folder = tempfile::tempdir().unwrap();
    let machine = machine(&std::fs::canonicalize(folder.path()).unwrap(), false);
    let states = update(&machine).await;
    let messages: Vec<&str> = states.iter().map(|(_, message)| &**message).collect();
    assert_eq!(messages[0], "Checking for the latest version");
    assert_eq!(messages[1], "Waiting for running provider work to finish.");
    assert!(messages[2].starts_with("Running npm install -g --prefix "));
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
    let done = machine.states.lock().unwrap().last().cloned().unwrap();
    assert_eq!(done["output"], "changed 1 package");
    assert_eq!(done["finishedAt"], "1970-01-01T00:00:00.000Z");
    assert_eq!(
        last(&update(&machine).await),
        ("succeeded", "Already up to date.")
    );
}

#[tokio::test]
async fn a_failed_installer_is_quoted() {
    let folder = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(folder.path()).unwrap();
    std::fs::write(root.join("broken"), "").unwrap();
    let states = update(&machine(&root, false)).await;
    assert_eq!(
        last(&states),
        (
            "failed",
            "Update command exited with code 243: npm error Error: EACCES: permission denied"
        )
    );
}

#[tokio::test]
async fn nothing_is_installed_under_a_working_agent() {
    let folder = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(folder.path()).unwrap();
    let states = update(&machine(&root, true)).await;
    assert_eq!(last(&states).0, "failed");
    assert!(
        last(&states)
            .1
            .starts_with("Active turns or a running server")
    );
    assert!(!root.join("updated").exists());
}

#[tokio::test]
async fn the_advisory_says_that_a_newer_release_is_out() {
    let folder = tempfile::tempdir().unwrap();
    let machine = machine(&std::fs::canonicalize(folder.path()).unwrap(), false);
    let program = machine.program("codex").unwrap();
    let at = "1970-01-01T00:00:00.000Z";
    let advisory = maintenance().advise(&program, true, at).await;
    assert_eq!(advisory["status"], "behind_latest");
    assert_eq!(advisory["latestVersion"], "2.0.0");
    assert_eq!(advisory["canUpdate"], true);
    assert_eq!(
        advisory["message"],
        "Install the update now or review provider settings."
    );
    let unasked = maintenance().advise(&program, false, at).await;
    assert_eq!(unasked["status"], "unknown");
    assert_eq!(unasked["latestVersion"], Value::Null);
    assert_eq!(unasked["canUpdate"], true);
}

#[test]
fn versions_are_ordered_as_upstream_orders_them() {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let compare = talia_maintenance::semver::compare;
    assert_eq!(compare("1.2", "1.2.0"), Equal);
    assert_eq!(compare("v1.10.0", "1.9.0"), Greater);
    assert_eq!(compare("1.0.0-beta.2", "1.0.0-beta.11"), Less);
    assert_eq!(compare("1.0.0-rc", "1.0.0"), Less);
    assert_eq!(compare("1.0.0+build", "1.0.0"), Equal);
}

//! The one-click update of made-up installations: a scripted `npm` or `brew`
//! stands in for the registry and the installer.

use std::any::Any;
use std::collections::VecDeque;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use async_trait::async_trait;
use futures_util::FutureExt as _;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use talia_maintenance::{
    Downloads, Gate, Instances, Maintenance, Program, Runner, Seen, Unasked, sweep,
};
use talia_prims::ManualClock;
use tokio::sync::Notify;

use crate::installs::{Answers, Channel, NoNetwork, executable};

const AT: &str = "1970-01-01T00:00:00.000Z";
const CHANGED: &str = "Provider installation changed. Refresh and try again.";
const UNVERIFIED: &str =
    "Could not verify the latest provider version. Check the network connection and try again.";
const INCOMPATIBLE: &str = "The latest provider version is incompatible with this T3 Code release. Review provider settings.";
const QUEUED: &str = "Waiting for another provider update to finish.";
const NOT_CHOSEN: &str = "This version is no longer recommended or this installer cannot install a specific version. Refresh provider settings.";

const NPM: &str = r#"#!/bin/sh
case "$1" in
view)
    if [ -e "$ROOT/view" ]; then cat "$ROOT/view"; else echo '"2.0.0"'; fi ;;
outdated)
    if [ -e "$ROOT/outdated" ]; then
        cat "$ROOT/outdated"
    else
        echo '{"@openai/codex":{"latest":"2.0.0"}}'
    fi
    exit 1 ;;
install)
    if [ -e "$ROOT/broken" ]; then
        echo 'npm error code EACCES' >&2
        echo 'npm error syscall rename' >&2
        echo 'npm error Error: EACCES: permission denied' >&2
        echo 'npm error A complete log of this run can be found in: x' >&2
        exit 243
    fi
    if [ -e "$ROOT/hang" ]; then
        sleep 60 > "$ROOT/alive" &
        wait
    fi
    echo "changed 1 package"
    echo "$*" > "$ROOT/updated" ;;
esac
"#;

/// It leaves behind what it was run with.
const BREW: &str = r#"#!/bin/sh
case "$1" in
--prefix) echo "$ROOT/brew" ;;
info)
    pwd > "$ROOT/asked"
    echo '{"casks":[],"formulae":[{"versions":{"stable":"2.0.0"}}]}' ;;
upgrade)
    cat "$HOMEBREW_CURLRC" > "$ROOT/limits"
    ls "$TMPDIR/t3code-provider-updates" > "$ROOT/locks"
    pwd > "$ROOT/folder"
    : > "$ROOT/updated" ;;
esac
"#;

#[derive(Default)]
struct Machine {
    root: PathBuf,
    /// The driver, which is the id of its instance too.
    driver: &'static str,
    /// The folder of its programs, under `root`.
    bin: &'static str,
    /// The version before an update.
    before: &'static str,
    /// The folder, under `root`, that the version was read in.
    read_in: &'static str,
    /// The release of a server that somebody runs beside the program.
    server: Option<&'static str>,
    /// The driver restarts that server after an update, so that it runs the
    /// program.
    restarts: bool,
    restarted: AtomicBool,
    /// Instances that are on beside the driver's own.
    also: Vec<&'static str>,
    /// Instances that are off.
    off: Vec<&'static str>,
    working: AtomicBool,
    /// The version that the manifest recommends.
    recommended: Option<&'static str>,
    /// How often a state was said to be about a chosen version.
    kept: AtomicUsize,
    /// The newest release the instances' advisory names.
    advised: Option<&'static str>,
    /// What the server answers when asked whether it may update unasked; yes
    /// once they run out.
    allows: Mutex<VecDeque<bool>>,
    /// The program is the server's own download.
    download: bool,
    /// A turn takes an agent while the idle ones are ended.
    slips: bool,
    /// Another installation answers to the name once running work was asked
    /// after.
    moves: bool,
    /// A refresh elsewhere brings Homebrew's metadata to this release while
    /// the update waits for running work.
    lands: Option<&'static str>,
    /// The next check fails as a fault in the server would.
    fault: AtomicBool,
    /// Whose advisory the instances show, instead of a made-up one.
    advises: Option<Arc<Maintenance>>,
    advisory: Mutex<Option<Value>>,
    states: Mutex<Vec<Value>>,
    told: Notify,
    /// What the update asked of the instances, in order.
    asked: Arc<Mutex<Vec<String>>>,
}

/// Says when the hold ends.
struct Released(Arc<Mutex<Vec<String>>>);

impl Drop for Released {
    fn drop(&mut self) {
        self.0.lock().unwrap().push("released".to_owned());
    }
}

impl Machine {
    /// What is installed: what the installer was told, or else the newest.
    fn version(&self) -> String {
        let Ok(told) = std::fs::read_to_string(self.root.join("updated")) else {
            return self.before.to_owned();
        };
        let chosen = self
            .recommended
            .filter(|version| told.contains(&format!("@{version}")));
        chosen.unwrap_or("2.0.0").to_owned()
    }

    fn env(&self, bin: &str) -> talia_claude_cli::options::Env {
        let path = format!("{}:/bin:/usr/bin", self.root.join(bin).display());
        [
            ("PATH".into(), path.into()),
            ("ROOT".into(), self.root.clone().into()),
            ("HOME".into(), self.root.join("home").into()),
            ("TMPDIR".into(), self.root.join("tmp").into()),
        ]
        .into_iter()
        .collect()
    }

    fn note(&self, what: String) {
        self.asked.lock().unwrap().push(what);
    }

    fn said(&self) -> Vec<(String, String)> {
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let states = self.states.lock().unwrap();
        // One that is taken back is `null`.
        states
            .iter()
            .filter(|state| !state.is_null())
            .map(|state| (text(&state["status"]), text(&state["message"])))
            .collect()
    }

    /// Returns when a state says that the update is over.
    async fn ended(&self) {
        while !self
            .said()
            .last()
            .is_some_and(|(status, _)| !matches!(&**status, "queued" | "running"))
        {
            self.told.notified().await;
        }
    }
}

#[async_trait]
impl Instances for Machine {
    fn program(&self, instance: &str) -> Option<Program> {
        // `slow` is one that Homebrew owns, which has to be asked.
        let bin = if instance == "slow" {
            "brew/bin"
        } else {
            self.bin
        };
        let binary = match self.driver {
            "antigravity" => self.root.join("home/.local/bin/agy").display().to_string(),
            other => other.to_owned(),
        };
        Some(Program {
            driver: self.driver.to_owned(),
            binary,
            env: self.env(bin),
            server: self.env(bin),
            home: self.root.join("home"),
            folder: self.root.join(self.read_in),
            version: Some(self.version()).filter(|it| !it.is_empty()),
            downloaded: self.download,
        })
    }

    fn enabled(&self) -> Vec<String> {
        let on = [self.driver].into_iter().chain(self.also.iter().copied());
        on.map(str::to_owned).collect()
    }

    fn configured(&self) -> Vec<String> {
        let off = self.off.iter().map(|&id| id.to_owned());
        self.enabled().into_iter().chain(off).collect()
    }

    fn hold(&self, instances: &[String]) -> Box<dyn Any + Send + Sync> {
        self.note(format!("hold {}", instances.join(",")));
        Box::new(Released(Arc::clone(&self.asked)))
    }

    async fn close_idle(&self, instances: &[String]) {
        let when = if self.root.join("updated").exists() {
            "after"
        } else {
            "before"
        };
        self.note(format!("close {} {when} the install", instances.join(",")));
    }

    fn list(&self) -> Vec<Value> {
        let last = self.states.lock().unwrap().last().cloned();
        let latest = self.advised.unwrap_or("2.0.0");
        let made_up = json!({
            "status": "behind_latest",
            "canUpdate": true,
            "latestVersion": latest,
        });
        let shown = self.advisory.lock().unwrap().clone();
        vec![json!({
            "instanceId": self.driver,
            "enabled": true,
            "versionAdvisory": shown.unwrap_or(made_up),
            "updateState": last.unwrap_or_default(),
        })]
    }

    async fn refresh(&self) -> Vec<Value> {
        if let Some(maintenance) = &self.advises {
            let program = self.program(self.driver).unwrap();
            let advisory = maintenance.advise(&program, true, AT).await;
            *self.advisory.lock().unwrap() = Some(advisory);
        }
        self.list()
    }

    fn show(&self, instances: &[String], state: Option<Value>) {
        assert_eq!(instances, [self.driver]);
        self.states.lock().unwrap().push(state.unwrap_or_default());
        self.told.notify_one();
    }

    async fn after_update(&self, _instance: &str) {
        self.restarted.store(self.restarts, Ordering::Relaxed);
    }

    async fn check(&self, _instance: &str) -> Option<Value> {
        assert!(
            !self.fault.swap(false, Ordering::Relaxed),
            "a made-up fault"
        );
        let mut found = json!({"installed": true, "status": "ready", "version": self.version()});
        if let Some(server) = self.server {
            found["installedVersion"] = self.version().into();
            let restarted = self.restarted.load(Ordering::Relaxed);
            found["version"] = if restarted {
                self.version()
            } else {
                server.to_owned()
            }
            .into();
        }
        Some(found)
    }

    fn recommends(&self, driver: &str, version: &str) -> bool {
        driver == self.driver && self.recommended == Some(version)
    }

    fn keep(&self, _instances: &[String]) {
        self.kept.fetch_add(1, Ordering::Relaxed);
    }

    async fn working(&self, instances: &[String]) -> bool {
        self.note(format!("working {}", instances.join(",")));
        if let Some(release) = self.lands {
            std::fs::write(self.root.join("metadata"), release).unwrap();
        }
        if self.moves {
            let other = "other/lib/node_modules/@openai/codex/bin/codex.js";
            let other = self.root.join(other);
            executable(&other, "#!/bin/sh\n");
            let name = self.root.join("node/bin/codex");
            std::fs::remove_file(&name).unwrap();
            std::os::unix::fs::symlink(other, name).unwrap();
        }
        let ended = || {
            let asked = self.asked.lock().unwrap();
            asked.iter().any(|what| what.starts_with("close"))
        };
        self.working.load(Ordering::Relaxed) || self.slips && ended()
    }
}

fn link(root: &Path, target: &str, name: &str) {
    executable(&root.join(target), "#!/bin/sh\n");
    std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(root.join(target), root.join(name)).unwrap();
}

fn folders(root: &Path) {
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("tmp")).unwrap();
}

/// Codex, installed by npm.
fn machine(root: &Path) -> Machine {
    folders(root);
    let package = "node/lib/node_modules/@openai/codex/bin/codex.js";
    link(root, package, "node/bin/codex");
    executable(&root.join("node/bin/npm"), NPM);
    Machine {
        root: root.to_owned(),
        driver: "codex",
        bin: "node/bin",
        before: "1.0.0",
        ..Machine::default()
    }
}

/// Codex, installed by Homebrew.
fn homebrew(root: &Path) {
    folders(root);
    link(root, "brew/Cellar/codex/1.0.0/bin/codex", "brew/bin/codex");
    executable(&root.join("brew/bin/brew"), BREW);
}

/// A temporary folder by its real name.
fn folder() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(folder.path()).unwrap();
    (folder, root)
}

fn maintenance() -> Arc<Maintenance> {
    let clock = Arc::new(ManualClock::at(0));
    Arc::new(Maintenance::new(Arc::new(NoNetwork), clock))
}

fn runner(machine: &Arc<Machine>, clock: &ManualClock) -> Arc<Runner> {
    let instances: Arc<dyn Instances> = machine.clone();
    let clock = Arc::new(clock.clone());
    Runner::with_drain(maintenance(), instances, clock, Duration::ZERO)
}

/// What each state said, after an update of `machine`.
async fn update(machine: &Arc<Machine>) -> Vec<(String, String)> {
    let runner = runner(machine, &ManualClock::at(0));
    runner.update(machine.driver, None).await.unwrap();
    machine.said()
}

fn last(states: &[(String, String)]) -> (&str, &str) {
    let (status, message) = states.last().unwrap();
    (status, message)
}

#[tokio::test]
async fn an_update_runs_the_installer_and_checks_what_it_left() {
    let (_folder, root) = folder();
    let machine = Arc::new(machine(&root));
    let states = update(&machine).await;
    let messages: Vec<&str> = states.iter().map(|(_, message)| &**message).collect();
    assert_eq!(messages[0], "Checking for the latest version");
    assert_eq!(messages[1], "Waiting for running provider work to finish.");
    assert!(messages[2].starts_with("Running npm install -g --prefix "));
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
    let done = machine.states.lock().unwrap().last().cloned().unwrap();
    assert_eq!(done["output"], "changed 1 package");
    assert_eq!(done["finishedAt"], AT);
    assert_eq!(
        last(&update(&machine).await),
        ("succeeded", "Already up to date.")
    );
}

/// What each state said, after an install of `version`.
async fn choose(machine: &Arc<Machine>, version: &str) -> Vec<(String, String)> {
    let runner = runner(machine, &ManualClock::at(0));
    runner.update(machine.driver, Some(version)).await.unwrap();
    machine.said()
}

#[tokio::test]
async fn the_recommended_version_is_installed_and_no_other() {
    let (_folder, root) = folder();
    let machine = Arc::new(Machine {
        recommended: Some("1.5.0"),
        ..machine(&root)
    });
    let states = choose(&machine, "1.4.0").await;
    assert_eq!(last(&states), ("failed", NOT_CHOSEN));
    assert!(!root.join("updated").exists());

    let states = choose(&machine, "1.5.0").await;
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
    let told = std::fs::read_to_string(root.join("updated")).unwrap();
    assert!(told.ends_with(" @openai/codex@1.5.0\n"), "{told}");
    assert!(
        states
            .iter()
            .any(|(_, message)| message.ends_with("@openai/codex@1.5.0"))
    );
    assert!(machine.kept.load(Ordering::Relaxed) > 0);
}

/// The installer says that it did it, and another version is there.
#[tokio::test]
async fn a_chosen_version_that_is_not_there_afterwards_is_not_a_success() {
    let (_folder, root) = folder();
    let machine = Arc::new(Machine {
        recommended: Some("1.5.0"),
        ..machine(&root)
    });
    std::fs::write(
        root.join("node/bin/npm"),
        NPM.replace("echo \"$*\" >", "echo something-else >"),
    )
    .unwrap();
    let states = choose(&machine, "1.5.0").await;
    let unverified = "Update command completed, but T3 Code could not verify the provider version.";
    assert_eq!(last(&states), ("unchanged", unverified));
}

#[tokio::test]
async fn homebrew_installs_no_chosen_version() {
    let (_folder, root) = folder();
    homebrew(&root);
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "codex",
        bin: "brew/bin",
        before: "1.0.0",
        recommended: Some("1.5.0"),
        ..Machine::default()
    });
    assert_eq!(
        last(&choose(&machine, "1.5.0").await),
        ("failed", NOT_CHOSEN)
    );
    assert!(!root.join("updated").exists());
}

#[tokio::test]
async fn a_failed_installer_is_quoted() {
    let (_folder, root) = folder();
    std::fs::write(root.join("broken"), "").unwrap();
    let states = update(&Arc::new(machine(&root))).await;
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
    let (_folder, root) = folder();
    let working = Machine {
        working: AtomicBool::new(true),
        ..machine(&root)
    };
    let states = update(&Arc::new(working)).await;
    assert_eq!(last(&states).0, "failed");
    assert!(
        last(&states)
            .1
            .starts_with("Active turns or a running server")
    );
    assert!(!root.join("updated").exists());
}

/// Agents that are off count too, none starts from the check to the end, and
/// the idle ones stop before their files change.
#[tokio::test]
async fn idle_agents_stop_and_none_starts_while_the_program_is_replaced() {
    let (_folder, root) = folder();
    let machine = Arc::new(Machine {
        off: vec!["codex_off"],
        ..machine(&root)
    });
    assert_eq!(last(&update(&machine).await).0, "succeeded");
    assert_eq!(
        *machine.asked.lock().unwrap(),
        [
            "hold codex,codex_off",
            "working codex,codex_off",
            "close codex,codex_off before the install",
            "working codex,codex_off",
            "released",
        ]
    );
}

#[tokio::test]
async fn an_agent_that_a_turn_took_keeps_the_program_as_it_is() {
    let (_folder, root) = folder();
    let slipping = Machine {
        slips: true,
        ..machine(&root)
    };
    let states = update(&Arc::new(slipping)).await;
    assert_eq!(last(&states).0, "failed");
    assert!(!root.join("updated").exists());
}

#[tokio::test]
async fn an_installation_that_changed_during_the_wait_is_left_alone() {
    let (_folder, root) = folder();
    let moving = Machine {
        moves: true,
        ..machine(&root)
    };
    let states = update(&Arc::new(moving)).await;
    assert_eq!(last(&states), ("failed", CHANGED));
    assert!(!root.join("updated").exists());
}

/// OpenCode 2 converts its database for good, so no 1.x is taken there.
#[tokio::test]
async fn an_opencode_1_is_neither_offered_nor_given_a_2() {
    let (_folder, root) = folder();
    folders(&root);
    let package = "node/lib/node_modules/opencode-ai/bin/opencode";
    link(&root, package, "node/bin/opencode");
    executable(&root.join("node/bin/npm"), NPM);
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "opencode",
        bin: "node/bin",
        before: "1.14.20",
        ..Machine::default()
    });
    let says = |text: &str| std::fs::write(root.join("outdated"), text).unwrap();
    let program = machine.program("opencode").unwrap();

    says(r#"{"opencode-ai":{"latest":"2.0.20"}}"#);
    let advisory = maintenance().advise(&program, true, AT).await;
    assert_eq!(advisory["status"], "unknown");
    assert_eq!(advisory["latestVersion"], Value::Null);
    assert_eq!(advisory["canUpdate"], false);
    assert_eq!(advisory["updateCommand"], Value::Null);
    assert_eq!(last(&update(&machine).await), ("failed", INCOMPATIBLE));

    // What the registry does not say could be a 2.x as well.
    says(r#"{"error":{}}"#);
    assert_eq!(last(&update(&machine).await), ("failed", UNVERIFIED));
    assert!(!root.join("updated").exists());

    says(r#"{"opencode-ai":{"latest":"1.15.0"}}"#);
    let advisory = maintenance().advise(&program, true, AT).await;
    assert_eq!(advisory["status"], "behind_latest");
    assert_eq!(advisory["canUpdate"], true);
}

/// OpenCode's installer takes the newest release of any major unless it is told
/// one, so it is told where one is known, and left out where it must be and is
/// not known.
#[tokio::test]
async fn opencodes_own_installer_stays_within_the_installed_generation() {
    let (_folder, root) = folder();
    folders(&root);
    let program = "#!/bin/sh\necho \"$*\" >\"$ROOT/upgraded\"\n: >\"$ROOT/updated\"\n";
    executable(&root.join("home/.opencode/bin/opencode"), program);
    executable(&root.join("home/.opencode/bin/npm"), NPM);
    let says = |text: &str| std::fs::write(root.join("view"), text).unwrap();
    let opencode = |before| {
        let _ = std::fs::remove_file(root.join("updated"));
        let _ = std::fs::remove_file(root.join("upgraded"));
        Arc::new(Machine {
            root: root.clone(),
            driver: "opencode",
            bin: "home/.opencode/bin",
            before,
            ..Machine::default()
        })
    };
    let ran = || std::fs::read_to_string(root.join("upgraded")).ok();

    for (before, latest) in [("1.14.20", "1.15.0"), ("2.0.20", "2.4.0")] {
        says(&format!("\"{latest}\""));
        update(&opencode(before)).await;
        assert_eq!(ran(), Some(format!("upgrade {latest} --method curl\n")));
    }
    // A release of the other generation is not installed.
    says("\"2.4.0\"");
    let states = update(&opencode("1.14.20")).await;
    assert_eq!(last(&states), ("failed", INCOMPATIBLE));
    assert_eq!(ran(), None);
    says("\"1.15.0\"");
    let states = update(&opencode("2.0.20")).await;
    assert_eq!(last(&states), ("succeeded", "Already up to date."));
    assert_eq!(ran(), None);
    // No release can be named: only a 2 may take whatever is newest.
    says("{}");
    let states = update(&opencode("1.14.20")).await;
    assert_eq!(last(&states), ("failed", UNVERIFIED));
    assert_eq!(ran(), None);
    update(&opencode("2.0.20")).await;
    assert_eq!(ran(), Some("upgrade --method curl\n".to_owned()));
    // Nor is one whose version cannot be read given anything.
    let states = update(&opencode("")).await;
    assert_eq!(last(&states), ("failed", UNVERIFIED));
    assert_eq!(ran(), None);
}

#[tokio::test]
async fn an_opencode_2_is_updated_within_2() {
    let (_folder, root) = folder();
    folders(&root);
    let package = "node/lib/node_modules/@opencode/cli/bin/opencode";
    link(&root, package, "node/bin/opencode");
    executable(&root.join("node/bin/npm"), NPM);
    let latest = r#"{"@opencode/cli":{"latest":"2.4.0"}}"#;
    std::fs::write(root.join("outdated"), latest).unwrap();
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "opencode",
        bin: "node/bin",
        before: "2.0.0",
        advised: Some("2.0.0"),
        ..Machine::default()
    });
    let program = machine.program("opencode").unwrap();

    let advisory = maintenance().advise(&program, true, AT).await;
    assert_eq!(advisory["latestVersion"], "2.4.0");
    assert_eq!(advisory["canUpdate"], true);
    update(&machine).await;
    assert!(root.join("updated").exists());
}

/// The program counts, not the server that somebody still runs with the old one.
#[tokio::test]
async fn an_older_server_beside_the_program_is_to_be_restarted() {
    let (_folder, root) = folder();
    folders(&root);
    let package = "node/lib/node_modules/opencode-ai/bin/opencode";
    link(&root, package, "node/bin/opencode");
    executable(&root.join("node/bin/npm"), NPM);
    let latest = r#"{"opencode-ai":{"latest":"1.15.0"}}"#;
    std::fs::write(root.join("outdated"), latest).unwrap();
    let opencode = |before| {
        Arc::new(Machine {
            root: root.clone(),
            driver: "opencode",
            bin: "node/bin",
            before,
            server: Some("1.14.20"),
            ..Machine::default()
        })
    };
    let restart = "OpenCode CLI updated. Restart the configured local OpenCode server to use the new version.";
    // The program is the newest one already.
    let states = update(&opencode("1.15.0")).await;
    assert_eq!(last(&states), ("succeeded", restart));
    assert!(!root.join("updated").exists());

    let states = update(&opencode("1.14.20")).await;
    assert_eq!(last(&states), ("succeeded", restart));
    assert!(root.join("updated").exists());

    // The driver does what follows an update before the check that verifies it.
    std::fs::remove_file(root.join("updated")).unwrap();
    let mut restarted = opencode("1.14.20");
    Arc::get_mut(&mut restarted).unwrap().restarts = true;
    let states = update(&restarted).await;
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
}

#[tokio::test]
async fn a_fault_does_not_block_the_next_update() {
    let (_folder, root) = folder();
    let machine = Arc::new(Machine {
        fault: AtomicBool::new(true),
        ..machine(&root)
    });
    let runner = runner(&machine, &ManualClock::at(0));
    runner.update("codex", None).await.unwrap();
    runner.update("codex", None).await.unwrap();
    assert_eq!(last(&machine.said()), ("succeeded", "Provider updated."));
}

/// The caller leaves while the other instances are still looked at.
#[tokio::test]
async fn an_update_goes_on_when_its_caller_leaves() {
    let (_folder, root) = folder();
    homebrew(&root);
    let machine = Arc::new(Machine {
        also: vec!["slow"],
        ..machine(&root)
    });
    let runner = runner(&machine, &ManualClock::at(0));
    assert!(runner.update("codex", None).now_or_never().is_none());
    let ended = tokio::time::timeout(Duration::from_secs(60), machine.ended());
    ended.await.expect("the update goes on");
    runner.update("codex", None).await.unwrap();
    assert_eq!(last(&machine.said()), ("succeeded", "Already up to date."));
}

/// The folder T3 Code would lock for the same installation.
fn lock_of(root: &Path, key: &str) -> PathBuf {
    let digest = Sha256::digest(key.as_bytes());
    let name: String = digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    root.join("tmp/t3code-provider-updates")
        .join(format!("{name}.lock"))
}

fn made_at(folder: &Path, seconds: u64) {
    std::fs::create_dir_all(folder).unwrap();
    let at = UNIX_EPOCH + Duration::from_secs(seconds);
    std::fs::File::open(folder)
        .unwrap()
        .set_modified(at)
        .unwrap();
}

#[tokio::test]
async fn an_update_waits_while_another_server_holds_the_installation() {
    let (_folder, root) = folder();
    let machine = Arc::new(machine(&root));
    let prefix = root.join("node").display().to_string().to_lowercase();
    let theirs = lock_of(&root, &format!("npm-global:{prefix}"));
    made_at(&theirs, 1_000);
    let clock = ManualClock::at(1_000_000);
    let runner = runner(&machine, &clock);
    let update = tokio::spawn(async move { runner.update("codex", None).await });
    while clock.sleepers() == 0 && !update.is_finished() {
        tokio::task::yield_now().await;
    }
    assert_eq!(last(&machine.said()), ("queued", QUEUED));
    assert!(!root.join("updated").exists());

    std::fs::remove_dir(&theirs).unwrap();
    clock.advance(Duration::from_secs(1)).await;
    update.await.unwrap().unwrap();
    assert_eq!(last(&machine.said()), ("succeeded", "Provider updated."));
    assert!(!theirs.exists());
}

/// A server that died left its lock.
#[tokio::test]
async fn a_lock_that_nobody_renews_is_taken_over() {
    let (_folder, root) = folder();
    let machine = Arc::new(machine(&root));
    let prefix = root.join("node").display().to_string().to_lowercase();
    let left = lock_of(&root, &format!("npm-global:{prefix}"));
    made_at(&left, 900);
    let runner = runner(&machine, &ManualClock::at(1_000_000));
    runner.update("codex", None).await.unwrap();
    let said = machine.said();
    assert!(said.iter().all(|(status, _)| status != "queued"));
    assert_eq!(last(&said), ("succeeded", "Provider updated."));
    assert!(!left.exists());
}

#[tokio::test]
async fn homebrew_runs_at_home_with_download_limits_under_the_shared_lock() {
    let (_folder, root) = folder();
    homebrew(&root);
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "codex",
        bin: "brew/bin",
        before: "1.0.0",
        ..Machine::default()
    });
    assert_eq!(
        last(&update(&machine).await),
        ("succeeded", "Provider updated.")
    );
    let left = |file: &str| std::fs::read_to_string(root.join(file)).unwrap();
    assert_eq!(
        left("limits"),
        "connect-timeout = 30\nspeed-limit = 1\nspeed-time = 120\n"
    );
    // The name upstream's Node gives the lock of `homebrew`.
    assert_eq!(left("locks"), "12c87370d1b5472793e67682596b60ef.lock\n");
    let home = format!("{}\n", root.join("home").display());
    assert_eq!(left("asked"), home);
    assert_eq!(left("folder"), home);
    // Neither the lock nor the file of the limits is left behind.
    let temporary: Vec<_> = std::fs::read_dir(root.join("tmp"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(temporary, ["t3code-provider-updates"]);
}

/// `info` reads what `metadata` says, which `update` brings up to `released`
/// and `upgrade` does too unless it is told not to, as Homebrew does. A file
/// `next` comes out right after an `update`.
const MOVING_BREW: &str = r#"#!/bin/sh
case "$1" in
--prefix) echo "$ROOT/brew" ;;
config) cat "$ROOT/config" 2>/dev/null || echo 'HOMEBREW_VERSION: 4' ;;
info)
    release=$(cat "$ROOT/metadata")
    echo "{\"casks\":[{\"version\":\"$release\"}],\"formulae\":[{\"versions\":{\"stable\":\"$release\"}}]}" ;;
update)
    [ -e "$ROOT/offline" ] && exit 1
    cp "$ROOT/released" "$ROOT/metadata"
    if [ -e "$ROOT/next" ]; then mv "$ROOT/next" "$ROOT/released"; fi ;;
upgrade)
    echo "$*" > "$ROOT/upgraded"
    if [ -z "$HOMEBREW_NO_AUTO_UPDATE" ]; then cp "$ROOT/released" "$ROOT/metadata"; fi
    cp "$ROOT/metadata" "$ROOT/installed"
    : > "$ROOT/updated" ;;
esac
"#;

/// OpenCode 1.14.0 from a Homebrew whose metadata says so.
fn moving_brew(root: &Path, released: &str) -> Arc<Machine> {
    folders(root);
    let keg = "brew/Cellar/opencode/1.14.0/bin/opencode";
    link(root, keg, "brew/bin/opencode");
    executable(&root.join("brew/bin/brew"), MOVING_BREW);
    std::fs::write(root.join("metadata"), "1.14.0").unwrap();
    std::fs::write(root.join("released"), released).unwrap();
    Arc::new(Machine {
        root: root.to_owned(),
        driver: "opencode",
        bin: "brew/bin",
        before: "1.14.0",
        ..Machine::default()
    })
}

#[tokio::test]
async fn homebrew_is_refreshed_before_it_is_asked_for_its_release() {
    let (_folder, root) = folder();
    let states = update(&moving_brew(&root, "2.0.20")).await;
    assert_eq!(last(&states), ("failed", INCOMPATIBLE));
    assert!(!root.join("installed").exists());
}

#[tokio::test]
async fn brew_upgrade_installs_the_release_that_was_checked_and_no_later_one() {
    let (_folder, root) = folder();
    let machine = moving_brew(&root, "1.15.0");
    std::fs::write(root.join("next"), "2.0.20").unwrap();
    update(&machine).await;
    let installed = std::fs::read_to_string(root.join("installed")).unwrap();
    assert_eq!(installed, "1.15.0");
}

#[tokio::test]
async fn homebrew_is_not_refreshed_where_the_user_turned_that_off() {
    let (_folder, root) = folder();
    let machine = moving_brew(&root, "1.15.0");
    std::fs::write(root.join("config"), "HOMEBREW_NO_AUTO_UPDATE: set\n").unwrap();
    assert_eq!(
        last(&update(&machine).await),
        ("succeeded", "Already up to date.")
    );
    let metadata = std::fs::read_to_string(root.join("metadata")).unwrap();
    assert_eq!(metadata, "1.14.0");
}

#[tokio::test]
async fn homebrew_is_asked_again_after_the_wait() {
    let (_folder, root) = folder();
    let mut machine = moving_brew(&root, "1.15.0");
    Arc::get_mut(&mut machine).unwrap().lands = Some("2.0.20");
    assert_eq!(last(&update(&machine).await), ("failed", INCOMPATIBLE));
    assert!(!root.join("installed").exists());
}

/// Offline, `brew upgrade` installs what was checked, which is what the old
/// metadata names.
#[tokio::test]
async fn a_refresh_that_fails_leaves_homebrew_on_what_it_knew() {
    let (_folder, root) = folder();
    let machine = moving_brew(&root, "2.0.20");
    std::fs::write(root.join("offline"), "").unwrap();
    std::fs::write(root.join("metadata"), "1.15.0").unwrap();
    update(&machine).await;
    let installed = std::fs::read_to_string(root.join("installed")).unwrap();
    assert_eq!(installed, "1.15.0");
}

#[tokio::test]
async fn a_cask_is_refreshed_checked_and_upgraded_as_one() {
    let (_folder, root) = folder();
    folders(&root);
    let caskroom = "brew/Caskroom/codex/1.14.0/codex";
    link(&root, caskroom, "brew/bin/codex");
    executable(&root.join("brew/bin/brew"), MOVING_BREW);
    std::fs::write(root.join("metadata"), "1.14.0").unwrap();
    std::fs::write(root.join("released"), "1.15.0").unwrap();
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "codex",
        bin: "brew/bin",
        before: "1.14.0",
        ..Machine::default()
    });
    update(&machine).await;
    let read = |name: &str| std::fs::read_to_string(root.join(name)).unwrap();
    assert_eq!(read("installed"), "1.15.0");
    assert_eq!(read("upgraded").trim(), "upgrade --cask codex");
}

/// A package manager that hangs has children, which go with it.
#[tokio::test]
async fn a_question_that_is_given_up_leaves_no_process() {
    let (_folder, root) = folder();
    homebrew(&root);
    let alive = root.join("alive");
    let made = std::process::Command::new("mkfifo").arg(&alive).status();
    assert!(made.unwrap().success());
    // The child holds the pipe open for as long as it lives.
    let hangs = "#!/bin/sh\nsleep 60 > \"$ROOT/alive\" &\nwait\n";
    executable(&root.join("brew/bin/brew"), hangs);
    let machine = Machine {
        root: root.clone(),
        driver: "codex",
        bin: "brew/bin",
        before: "1.0.0",
        ..Machine::default()
    };
    let program = machine.program("codex").unwrap();
    let maintenance = maintenance();
    let mut asking = Box::pin(maintenance.advise(&program, true, AT));
    let opened = tokio::task::spawn_blocking(move || std::fs::File::open(alive));
    let mut pipe = tokio::select! {
        _ = &mut asking => panic!("it answered"),
        pipe = opened => pipe.unwrap().unwrap(),
    };
    drop(asking);
    let read = tokio::task::spawn_blocking(move || pipe.read_to_end(&mut Vec::new()));
    let ended = tokio::time::timeout(Duration::from_secs(30), read).await;
    ended.expect("the child is gone").unwrap().unwrap();
}

/// `codex update` installs what its own channel names, which can lag npm.
#[tokio::test]
async fn codex_s_own_installer_is_behind_its_channel() {
    let (_folder, root) = folder();
    let release = "home/.codex/packages/standalone/releases/1.0.0/codex";
    link(&root, release, "home/.local/bin/codex");
    let machine = Machine {
        root: root.clone(),
        driver: "codex",
        bin: "home/.local/bin",
        before: "1.0.0",
        ..Machine::default()
    };
    let fetch = Arc::new(Answers(&[(
        "https://releases.openai.com/codex/channels/latest",
        r#"{"tag_name":"rust-v1.0.1"}"#,
    )]));
    let maintenance = Maintenance::new(fetch, Arc::new(ManualClock::at(0)));
    let program = machine.program("codex").unwrap();
    let advisory = maintenance.advise(&program, true, AT).await;
    assert_eq!(advisory["latestVersion"], "1.0.1");
    assert_eq!(advisory["status"], "behind_latest");
}

/// fx, at `file`, run by its setup script's name.
fn fx(root: &Path, file: &str) -> Arc<Machine> {
    folders(root);
    let upgrade = "#!/bin/sh\n[ \"$1\" = upgrade ] && : > \"$ROOT/updated\"\n";
    executable(&root.join(file), upgrade);
    let name = root.join("home/.local/bin/fx");
    if name != root.join(file) {
        std::fs::create_dir_all(name.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(root.join(file), name).unwrap();
    }
    Arc::new(Machine {
        root: root.to_owned(),
        driver: "fx",
        bin: "home/.local/bin",
        before: "1.0.0",
        ..Machine::default()
    })
}

#[tokio::test]
async fn fx_upgrades_itself() {
    let (_folder, root) = folder();
    let states = update(&fx(&root, "home/.local/bin/fx")).await;
    assert!(states.iter().any(|(_, said)| said == "Running fx upgrade"));
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
    assert!(root.join("updated").exists());
}

#[tokio::test]
async fn what_mise_keeps_is_not_updated_by_the_server() {
    let (_folder, root) = folder();
    let machine = fx(&root, "home/.local/share/mise/installs/fx/1.0.0/bin/fx");
    let runner = runner(&machine, &ManualClock::at(0));
    assert_eq!(
        runner.update("fx", None).await,
        Err("This provider does not support one-click updates.")
    );
    assert!(!root.join("updated").exists());
}

#[tokio::test]
async fn an_installation_is_asked_about_once_an_hour() {
    let (_folder, root) = folder();
    folders(&root);
    let keg = "brew/Cellar/opencode/1.0.0/bin/opencode";
    link(&root, keg, "brew/bin/opencode");
    let brew = "#!/bin/sh\n[ \"$1\" = --prefix ] && echo asked >> \"$ROOT/asked\" && echo \"$ROOT/brew\"\n";
    executable(&root.join("brew/bin/brew"), brew);
    let machine = Machine {
        root: root.clone(),
        driver: "opencode",
        bin: "brew/bin",
        before: "1.0.0",
        ..Machine::default()
    };
    let program = machine.program("opencode").unwrap();
    let clock = ManualClock::at(0);
    let maintenance = Maintenance::new(Arc::new(NoNetwork), Arc::new(clock.clone()));
    let asked = || {
        std::fs::read_to_string(root.join("asked"))
            .unwrap()
            .lines()
            .count()
    };
    for _ in 0..2 {
        assert!(maintenance.resolve(&program).await.is_some());
    }
    assert_eq!(asked(), 1);
    clock.advance(Duration::from_secs(60 * 60)).await;
    maintenance.resolve(&program).await;
    assert_eq!(asked(), 2);
    // An update does not act on what was found before.
    maintenance.resolve_now(&program).await;
    assert_eq!(asked(), 3);
}

/// `folder` named from where the tests run.
fn from_here(folder: &Path) -> String {
    let up = std::env::current_dir().unwrap().components().count() - 1;
    let below = folder.strip_prefix("/").unwrap().display();
    format!("{}{below}", "../".repeat(up))
}

/// An update runs in the home folder, where a relative name is another file.
#[tokio::test]
async fn a_program_found_by_a_relative_name_is_updated_by_its_absolute_one() {
    let (_folder, root) = folder();
    folders(&root);
    executable(&root.join("home/.local/bin/pi"), "a program\n");
    let bin = from_here(&root.join("home/.local/bin"));
    // Named in the settings, and found through a relative entry of `PATH`.
    for (binary, path) in [(format!("{bin}/pi"), "/usr/bin"), ("pi".to_owned(), &*bin)] {
        let env: talia_claude_cli::options::Env = [
            ("PATH".into(), path.into()),
            ("HOME".into(), root.join("home").into()),
        ]
        .into_iter()
        .collect();
        let program = Program {
            driver: "pi".to_owned(),
            binary,
            env: env.clone(),
            server: env,
            home: root.join("home"),
            folder: root.join("home"),
            version: Some("1.0.0".to_owned()),
            downloaded: false,
        };
        let install = maintenance().resolve(&program).await.unwrap();
        let executable = &install.update().unwrap().executable;
        assert!(Path::new(executable).is_absolute(), "{executable}");
    }
}

/// `agy` as Google's installer leaves it: a program, here a shell, so that
/// `agy update` reads the file `update` in the folder it runs in.
fn agy(root: &Path) -> Arc<Machine> {
    folders(root);
    let file = root.join("home/.local/bin/agy");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::copy("/bin/sh", &file).unwrap();
    let update =
        "echo \"${AGY_CLI_DISABLE_AUTO_UPDATE-unset}\" > \"$ROOT/held\"\n: > \"$ROOT/updated\"\n";
    std::fs::write(root.join("home/update"), update).unwrap();
    Arc::new(Machine {
        root: root.to_owned(),
        driver: "antigravity",
        bin: "home/.local/bin",
        before: "1.0.0",
        ..Machine::default()
    })
}

/// An update of `machine` where the channel answers as `channel` does.
async fn update_from(machine: &Arc<Machine>, channel: Arc<dyn Downloads>) -> Vec<(String, String)> {
    let maintenance = maintenance();
    maintenance.downloads_from(channel);
    let instances: Arc<dyn Instances> = machine.clone();
    let clock = Arc::new(ManualClock::at(0));
    let runner = Runner::with_drain(maintenance, instances, clock, Duration::ZERO);
    runner.update(machine.driver, None).await.unwrap();
    machine.said()
}

#[tokio::test]
async fn agy_updates_itself_and_is_let_to() {
    let (_folder, root) = folder();
    let states = update_from(&agy(&root), Arc::new(Channel(Some("2.0.0")))).await;
    assert!(states.iter().any(|(_, said)| said == "Running agy update"));
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
    // What talia sets for its own sessions is not in the updater's way.
    let held = std::fs::read_to_string(root.join("held")).unwrap();
    assert_eq!(held, "unset\n");
}

/// `agy update` takes what its channel names, so that has to be known.
#[tokio::test]
async fn agy_is_not_updated_to_an_unknown_release() {
    let (_folder, root) = folder();
    let states = update_from(&agy(&root), Arc::new(Channel(None))).await;
    assert_eq!(last(&states), ("failed", UNVERIFIED));
    assert!(!root.join("updated").exists());
}

/// Stands in for the server's download: it says a step and leaves 2.0.0.
struct Installs(PathBuf);

#[async_trait]
impl Downloads for Installs {
    async fn releases(&self, driver: &str) -> (Option<String>, Option<String>) {
        let updated = self.0.join("updated").exists();
        let installed = if updated { "2.0.0" } else { "1.0.0" };
        // The offer of a Codex whose pin is older than what is installed.
        let newest = if self.0.join("behind-the-install").exists() {
            "0.9.0"
        } else {
            "2.0.0"
        };
        assert!(driver == "antigravity" || driver == "codex", "{driver}");
        (Some(installed.to_owned()), Some(newest.to_owned()))
    }

    async fn channel_release(&self, _: &str) -> Option<String> {
        None
    }

    async fn install(
        &self,
        driver: &str,
        told: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), String> {
        if self.0.join("broken").exists() {
            return Err("The download did not match.".to_owned());
        }
        told(format!("Downloading {driver}."));
        std::fs::write(self.0.join("updated"), "").unwrap();
        Ok(())
    }
}

#[tokio::test]
async fn the_server_s_own_download_is_replaced_while_sessions_go_on() {
    let (_folder, root) = folder();
    folders(&root);
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "antigravity",
        bin: "home/.local/bin",
        before: "1.0.0",
        download: true,
        working: AtomicBool::new(true),
        ..Machine::default()
    });
    std::fs::write(root.join("broken"), "").unwrap();
    let states = update_from(&machine, Arc::new(Installs(root.clone()))).await;
    assert_eq!(last(&states), ("failed", "The download did not match."));

    std::fs::remove_file(root.join("broken")).unwrap();
    let states = update_from(&machine, Arc::new(Installs(root.clone()))).await;
    let said: Vec<&str> = states.iter().map(|(_, message)| &**message).collect();
    assert!(said.contains(&"Installing the latest version"));
    assert!(said.contains(&"Downloading antigravity."));
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
    // Nothing is held or ended: the new release lands beside the old one.
    assert!(machine.asked.lock().unwrap().is_empty());
    let states = update_from(&machine, Arc::new(Installs(root.clone()))).await;
    assert_eq!(last(&states), ("succeeded", "Already up to date."));
}

/// The Codex the server installed goes the same way (`CodexManagedProvider.ts`),
/// with releases compared as versions.
#[tokio::test]
async fn the_server_s_own_codex_is_replaced_the_same_way() {
    let (_folder, root) = folder();
    folders(&root);
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "codex",
        bin: "bin",
        before: "1.0.0",
        download: true,
        working: AtomicBool::new(true),
        ..Machine::default()
    });
    let downloads = || Arc::new(Installs(root.clone()));
    let program = machine.program("codex").unwrap();
    let maintenance = maintenance();
    maintenance.downloads_from(downloads());
    let offered = maintenance.advise(&program, true, AT).await;
    assert_eq!(offered["status"], "behind_latest");
    assert_eq!(offered["currentVersion"], "1.0.0");
    assert_eq!(offered["latestVersion"], "2.0.0");
    assert_eq!(offered["canUpdate"], true);
    assert_eq!(offered["updateCommand"], Value::Null);
    assert_eq!(
        offered["message"],
        "Install the update now or review provider settings."
    );
    // With update checks off nothing is said of it, and nothing offered.
    let unasked = maintenance.advise(&program, false, AT).await;
    assert_eq!(unasked["status"], "unknown");
    assert_eq!(unasked["latestVersion"], Value::Null);
    assert_eq!(unasked["canUpdate"], false);

    let states = update_from(&machine, downloads()).await;
    let said: Vec<&str> = states.iter().map(|(_, message)| &**message).collect();
    assert!(said.contains(&"Downloading codex."), "{said:?}");
    assert_eq!(last(&states), ("succeeded", "Provider updated."));
    assert!(machine.asked.lock().unwrap().is_empty());

    // What an install would bring is older: that is no update.
    std::fs::write(root.join("behind-the-install"), "").unwrap();
    let current = maintenance
        .advise(&machine.program("codex").unwrap(), true, AT)
        .await;
    assert_eq!(current["status"], "current");
    assert_eq!(current["message"], Value::Null);
    let states = update_from(&machine, downloads()).await;
    assert_eq!(last(&states), ("succeeded", "Already up to date."));
}

#[tokio::test]
async fn the_advisory_says_that_a_newer_release_is_out() {
    let (_folder, root) = folder();
    let program = machine(&root).program("codex").unwrap();
    let advisory = maintenance().advise(&program, true, AT).await;
    assert_eq!(advisory["status"], "behind_latest");
    assert_eq!(advisory["latestVersion"], "2.0.0");
    assert_eq!(advisory["canUpdate"], true);
    assert_eq!(
        advisory["message"],
        "Install the update now or review provider settings."
    );
    let unasked = maintenance().advise(&program, false, AT).await;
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

const DAY: i64 = 86_400_000;

#[async_trait]
impl Gate for Machine {
    async fn open(&self) -> bool {
        self.allows.lock().unwrap().pop_front().unwrap_or(true)
    }
}

/// Sweeps at the release's first sight and a day later.
async fn unasked(machine: &Arc<Machine>) -> (Unasked, Seen) {
    let fleet = Unasked {
        runner: runner(machine, &ManualClock::at(0)),
        gate: machine.clone(),
    };
    let mut seen = Seen::default();
    sweep(&fleet, 0, &mut seen).await;
    assert!(machine.said().is_empty());
    sweep(&fleet, DAY, &mut seen).await;
    (fleet, seen)
}

#[tokio::test]
async fn a_release_that_waited_its_day_is_installed_unasked() {
    let (_folder, root) = folder();
    let machine = Arc::new(machine(&root));
    unasked(&machine).await;
    assert_eq!(last(&machine.said()), ("succeeded", "Provider updated."));
}

/// Nothing is installed and the instances show what they showed before.
fn dropped(root: &Path, machine: &Machine) {
    assert!(!root.join("updated").exists());
    assert_eq!(machine.states.lock().unwrap().last(), Some(&Value::Null));
}

#[tokio::test]
async fn an_unasked_update_is_dropped_without_a_word_while_agents_work() {
    let (_folder, root) = folder();
    let machine = Arc::new(Machine {
        working: AtomicBool::new(true),
        ..machine(&root)
    });
    let (fleet, mut seen) = unasked(&machine).await;
    dropped(&root, &machine);
    // It counts for no attempt: the next sweep tries again.
    machine.working.store(false, Ordering::Relaxed);
    sweep(&fleet, DAY, &mut seen).await;
    assert_eq!(last(&machine.said()), ("succeeded", "Provider updated."));
}

#[tokio::test]
async fn an_unasked_update_installs_no_release_but_the_one_that_waited() {
    let (_folder, root) = folder();
    let machine = Arc::new(Machine {
        advised: Some("1.5.0"),
        ..machine(&root)
    });
    unasked(&machine).await;
    dropped(&root, &machine);
    assert!(
        !machine
            .asked
            .lock()
            .unwrap()
            .iter()
            .any(|it| it.starts_with("hold"))
    );
}

/// The settings are switched off, or work starts elsewhere, while the update
/// waits its turn or for this server's agents.
#[tokio::test]
async fn an_unasked_update_asks_again_right_before_it_installs() {
    for allows in [vec![true, true, false], vec![true, true, true, false]] {
        let (_folder, root) = folder();
        let drained = allows.len() == 4;
        // The first sweep asks once.
        let machine = Arc::new(Machine {
            allows: Mutex::new(std::iter::once(true).chain(allows).collect()),
            ..machine(&root)
        });
        unasked(&machine).await;
        dropped(&root, &machine);
        assert!(machine.allows.lock().unwrap().is_empty());
        let asked = machine.asked.lock().unwrap();
        assert_eq!(asked.iter().any(|it| it.starts_with("hold")), drained);
        assert!(!asked.iter().any(|it| it.starts_with("close")));
    }
}

/// Upstream goes on without the lock against other servers; an update that
/// nobody asked for does not.
#[tokio::test]
async fn without_a_lock_only_an_update_that_was_asked_for_goes_on() {
    let (_folder, root) = folder();
    let machine = Arc::new(machine(&root));
    std::fs::write(root.join("tmp/t3code-provider-updates"), "").unwrap();
    unasked(&machine).await;
    dropped(&root, &machine);
    assert_eq!(
        last(&update(&machine).await),
        ("succeeded", "Provider updated.")
    );
}

#[tokio::test]
async fn a_server_that_stops_kills_the_installer() {
    let (_folder, root) = folder();
    let machine = Arc::new(machine(&root));
    let alive = root.join("alive");
    let made = std::process::Command::new("mkfifo").arg(&alive).status();
    assert!(made.unwrap().success());
    std::fs::write(root.join("hang"), "").unwrap();
    let runner = runner(&machine, &ManualClock::at(0));
    let update = tokio::spawn({
        let runner = Arc::clone(&runner);
        async move { runner.update("codex", None).await.map(drop) }
    });
    // The installer's child holds the pipe open for as long as it lives.
    let mut pipe = tokio::task::spawn_blocking(move || std::fs::File::open(alive))
        .await
        .unwrap()
        .unwrap();
    runner.stop_installers();
    let read = tokio::task::spawn_blocking(move || pipe.read_to_end(&mut Vec::new()));
    let ended = tokio::time::timeout(Duration::from_secs(30), read).await;
    ended.expect("its child is gone").unwrap().unwrap();
    update.await.unwrap().unwrap();
    assert_eq!(last(&machine.said()).0, "failed");
    assert!(!root.join("updated").exists());
}

/// Sweeps at the release's first sight and a day later, deciding by the
/// advisory that the server would show.
async fn swept(mut machine: Arc<Machine>, maintenance: Arc<Maintenance>) -> Arc<Machine> {
    Arc::get_mut(&mut machine).unwrap().advises = Some(Arc::clone(&maintenance));
    let instances: Arc<dyn Instances> = machine.clone();
    let clock = Arc::new(ManualClock::at(0));
    let fleet = Unasked {
        runner: Runner::with_drain(maintenance, instances, clock, Duration::ZERO),
        gate: machine.clone(),
    };
    let mut seen = Seen::default();
    sweep(&fleet, 0, &mut seen).await;
    sweep(&fleet, DAY, &mut seen).await;
    machine
}

fn fx_released() -> Arc<Maintenance> {
    let answers = Answers(&[("https://releases.fx.sh/latest.txt", "2.0.0")]);
    let clock = Arc::new(ManualClock::at(0));
    Arc::new(Maintenance::new(Arc::new(answers), clock))
}

#[tokio::test]
async fn the_sweep_upgrades_fx_only_where_fx_may_upgrade_itself() {
    let (_folder, root) = folder();
    swept(fx(&root, "home/.local/bin/fx"), fx_released()).await;
    assert!(root.join("updated").exists());

    let (_folder, root) = self::folder();
    let kept = fx(&root, "home/.local/share/mise/installs/fx/1.0.0/bin/fx");
    let machine = swept(kept, fx_released()).await;
    assert!(!root.join("updated").exists());
    assert!(machine.said().is_empty());
}

#[tokio::test]
async fn the_sweep_replaces_the_server_s_download_only_of_a_newer_release() {
    for (behind, newer) in [(true, true), (false, false)] {
        let (_folder, root) = folder();
        folders(&root);
        if !behind {
            std::fs::write(root.join("updated"), "").unwrap();
        }
        let maintenance = maintenance();
        maintenance.downloads_from(Arc::new(Installs(root.clone())));
        let machine = Arc::new(Machine {
            root: root.clone(),
            driver: "antigravity",
            bin: "home/.local/bin",
            before: "1.0.0",
            download: true,
            ..Machine::default()
        });
        let machine = swept(machine, maintenance).await;
        assert_eq!(!machine.said().is_empty(), newer, "{:?}", machine.said());
    }
}

/// An `agy` that another manager put there is for its owner.
#[tokio::test]
async fn the_sweep_leaves_an_agy_that_google_s_installer_did_not_put_there() {
    for standalone in [true, false] {
        let (_folder, root) = folder();
        let machine = agy(&root);
        if !standalone {
            let name = root.join("home/.local/bin/agy");
            std::fs::create_dir_all(root.join("opt")).unwrap();
            std::fs::rename(&name, root.join("opt/agy")).unwrap();
            std::os::unix::fs::symlink(root.join("opt/agy"), &name).unwrap();
        }
        let maintenance = maintenance();
        maintenance.downloads_from(Arc::new(Channel(Some("2.0.0"))));
        swept(machine, maintenance).await;
        assert_eq!(root.join("updated").exists(), standalone);
    }
}

/// mise as it answers in each folder: `project` pins the release in
/// `$ROOT/pinned`, everywhere else follows `latest`, which stands at 1.0.0. It
/// notes where it was asked what.
const MISE: &str = r#"#!/bin/sh
here=${PWD##*/}
echo "$here $*" >> "$ROOT/asked"
read -r tool < "$ROOT/tool"
release=1.0.0
requested=latest
[ -e "$ROOT/updated" ] && release=2.0.0
if [ "$here" = project ]; then
    read -r release < "$ROOT/pinned"
    requested=$release
fi
folder="$ROOT/home/.local/share/mise/installs/$tool/$release"
install="{\"version\":\"$release\",\"install_path\":\"$folder\",\"requested_version\":\"$requested\",\"active\":true}"
case "$*" in
"which $tool") echo "$folder/bin/$tool" ;;
"ls --json --installed $tool") echo "[$install]" ;;
"ls --json --installed") echo "{\"$tool\":[$install]}" ;;
"latest $tool") echo 2.0.0 ;;
"upgrade $tool") : > "$ROOT/updated" ;;
*) exit 1 ;;
esac
"#;

/// Puts a scripted `npm` and `script` beside each other in `bin`.
fn managed(root: &Path, bin: &str, name: &str, script: &str) {
    folders(root);
    for folder in ["home", "project", "work"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    executable(&root.join(bin).join("npm"), NPM);
    executable(&root.join(bin).join(name), script);
}

/// `driver` behind a shim of mise, its version `before` read in `read_in`.
fn kept_by_mise(
    root: &Path,
    driver: &'static str,
    read_in: &'static str,
    before: &'static str,
    pinned: &str,
) -> Arc<Machine> {
    let shims = "home/.local/share/mise/shims";
    managed(root, shims, "mise", MISE);
    std::os::unix::fs::symlink("mise", root.join(shims).join(driver)).unwrap();
    std::fs::write(root.join("tool"), format!("{driver}\n")).unwrap();
    std::fs::write(root.join("pinned"), format!("{pinned}\n")).unwrap();
    Arc::new(Machine {
        root: root.to_owned(),
        driver,
        bin: shims,
        before,
        read_in,
        ..Machine::default()
    })
}

fn asked_of_it(root: &Path) -> String {
    std::fs::read_to_string(root.join("asked")).unwrap_or_default()
}

async fn has_no_button(machine: &Arc<Machine>) {
    let said = runner(machine, &ManualClock::at(0))
        .update(machine.driver, None)
        .await;
    assert_eq!(
        said,
        Err("This provider does not support one-click updates."),
        "{}",
        asked_of_it(&machine.root)
    );
    assert!(!machine.root.join("updated").exists());
}

#[tokio::test]
async fn mise_is_asked_and_run_where_the_version_was_read() {
    let (_folder, root) = folder();
    let machine = kept_by_mise(&root, "codex", "work", "1.0.0", "1.0.0");
    let said = update(&machine).await;
    assert_eq!(last(&said).0, "succeeded", "{said:?}");
    let asked = asked_of_it(&root);
    assert!(asked.contains("work latest codex"), "{asked}");
    assert!(asked.contains("work upgrade codex"), "{asked}");
    assert!(
        asked.lines().all(|line| line.starts_with("work ")),
        "{asked}"
    );
}

#[tokio::test]
async fn what_a_project_pins_is_not_upgraded() {
    // The pinned release is the one that was read; `mise upgrade` from
    // elsewhere would take the global one, and a 1.x of OpenCode into 2.
    for (driver, pinned) in [
        ("codex", "1.0.0"),
        ("opencode", "2.0.0"),
        ("opencode", "1.0.0"),
    ] {
        let (_folder, root) = folder();
        has_no_button(&kept_by_mise(&root, driver, "project", pinned, pinned)).await;
    }
}

#[tokio::test]
async fn a_release_other_than_the_one_read_is_not_upgraded() {
    for (driver, before) in [("codex", "0.9.0"), ("opencode", "2.0.0")] {
        let (_folder, root) = folder();
        has_no_button(&kept_by_mise(&root, driver, "home", before, "1.0.0")).await;
    }
}

#[tokio::test]
async fn volta_installs_where_the_version_was_read_and_only_over_that_release() {
    let volta = "#!/bin/sh\necho \"${PWD##*/} $*\" >> \"$ROOT/asked\"\n: > \"$ROOT/updated\"\n";
    for (before, offered) in [("1.0.0", true), ("0.9.0", false)] {
        let (_folder, root) = folder();
        let bin = "home/.volta/bin";
        managed(&root, bin, "volta", volta);
        executable(&root.join(bin).join("volta-shim"), "#!/bin/sh\n");
        std::os::unix::fs::symlink("volta-shim", root.join(bin).join("codex")).unwrap();
        let held = "home/.volta/tools/image/packages/@openai/codex/lib/node_modules/@openai/codex";
        std::fs::create_dir_all(root.join(held)).unwrap();
        std::fs::write(
            root.join(held).join("package.json"),
            r#"{"version":"1.0.0"}"#,
        )
        .unwrap();
        let machine = Arc::new(Machine {
            root: root.clone(),
            driver: "codex",
            bin,
            before,
            read_in: "work",
            ..Machine::default()
        });
        if !offered {
            has_no_button(&machine).await;
            continue;
        }
        let said = update(&machine).await;
        assert_eq!(last(&said).0, "succeeded", "{said:?}");
        assert_eq!(asked_of_it(&root), "work install @openai/codex@latest\n");
    }
}

#[tokio::test]
async fn vite_plus_is_asked_and_run_where_the_version_was_read() {
    let vp = r#"#!/bin/sh
echo "${PWD##*/} vp $*" >> "$ROOT/asked"
case "$1" in
env) echo "{\"node\":{\"source\":\"managed\",\"bin_path\":\"$ROOT/vp/node\",\"installed\":true}}" ;;
i) : > "$ROOT/updated" ;;
esac
"#;
    let npm =
        "#!/bin/sh\necho \"${PWD##*/} npm $1\" >> \"$ROOT/asked\"\necho openai-codex-2.0.0.tgz\n";
    let (_folder, root) = folder();
    let bin = "home/.vite-plus/bin";
    managed(&root, bin, "vp", vp);
    executable(&root.join(bin).join("codex"), "#!/bin/sh\n");
    executable(&root.join("vp/npm"), npm);
    let machine = Arc::new(Machine {
        root: root.clone(),
        driver: "codex",
        bin,
        before: "1.0.0",
        read_in: "work",
        ..Machine::default()
    });
    let said = update(&machine).await;
    assert_eq!(last(&said).0, "succeeded", "{said:?}");
    let asked = asked_of_it(&root);
    assert!(asked.contains("work vp i -g @openai/codex\n"), "{asked}");
    assert!(asked.contains("work npm pack\n"), "{asked}");
    assert!(
        asked.lines().all(|line| line.starts_with("work ")),
        "{asked}"
    );
}

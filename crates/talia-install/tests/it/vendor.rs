//! The vendors' scripts, with a `curl` of the test's own that hands out the
//! script, so that nothing is fetched and the command is the real one.

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_app::RpcError;
use talia_claude_cli::Env;
use talia_contracts::ServerSettings;
use talia_install::state::{InstallState, Phase};
use talia_install::vendor::{Check, Cli, Job, Vendors};
use talia_install::{Installs, Parts};
use talia_kernel::SettingsReader;
use talia_prims::{SystemRandom, clock::SystemClock, uuid::Uuids};

use crate::install::{Base, installer, private_codex};
use crate::releases::{Release, Releases};

struct Machine {
    root: tempfile::TempDir,
}

fn program(path: &Path, script: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Machine {
    /// `script` is what every address serves.
    fn new(script: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let machine = Self { root };
        std::fs::create_dir_all(machine.home()).unwrap();
        let served = machine.root.path().join("served.sh");
        std::fs::write(&served, script).unwrap();
        program(
            &machine.root.path().join("bin/curl"),
            &format!(
                "echo \"$@\" >>'{}'\ncat '{}'",
                machine.asked_log().display(),
                served.display()
            ),
        );
        machine
    }

    fn home(&self) -> PathBuf {
        self.root.path().join("home")
    }

    fn asked_log(&self) -> PathBuf {
        self.root.path().join("asked")
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.asked_log()).unwrap_or_default()
    }

    fn env(&self) -> Env {
        let bin = self.root.path().join("bin");
        let path = format!("{}:/usr/bin:/bin", bin.display());
        [("PATH", path), ("HOME", self.home().display().to_string())]
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect()
    }

    fn vendors(&self) -> Arc<Vendors> {
        let clock = Arc::new(SystemClock::new());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
        Vendors::new(self.home(), clock, uuids)
    }
}

/// A script that leaves a program `binary` which answers `--version`.
fn leaves(binary: &str, says: &str) -> String {
    format!(
        "mkdir -p \"$HOME/.local/bin\"\nprintf '#!/bin/sh\\necho \"{says}\"\\n' >\"$HOME/.local/bin/{binary}\"\nchmod 755 \"$HOME/.local/bin/{binary}\""
    )
}

/// The environment as the service makes it, with the vendors' folder on PATH.
fn job(machine: &Machine, cli: Cli) -> Job {
    let mut env = machine.env();
    talia_antigravity::launch::add_install_path(&mut env, &machine.home());
    Job {
        cli,
        env,
        check: Check::Answers,
        fallback: None,
    }
}

/// Every state of the operation that `job` starts.
async fn run(vendors: &Arc<Vendors>, job: Job) -> Vec<InstallState> {
    let cli = job.cli;
    let (_, mut changes) = vendors.watch(cli);
    let started = vendors.start(job).await.unwrap();
    let mut states = Vec::new();
    loop {
        let state = changes.recv().await.unwrap();
        if state.operation_id != started.operation_id {
            continue;
        }
        let over = matches!(
            state.phase,
            Phase::Succeeded | Phase::Failed | Phase::Cancelled
        );
        states.push(state);
        if over {
            return states;
        }
    }
}

fn told(states: &[InstallState]) -> Vec<(Phase, Option<&str>)> {
    states
        .iter()
        .map(|it| (it.phase, it.message.as_deref()))
        .collect()
}

#[tokio::test]
async fn the_vendors_script_is_run_and_its_program_checked() {
    let machine = Machine::new(&leaves("claude", "2.1.300 (Claude Code)"));
    let vendors = machine.vendors();
    let states = run(&vendors, job(&machine, Cli::Claude)).await;
    assert_eq!(
        told(&states),
        [
            (Phase::Verifying, Some("Checking for Claude Code.")),
            (
                Phase::Downloading,
                Some("Running the Claude Code installer.")
            ),
            (Phase::Verifying, Some("Checking the new Claude Code CLI.")),
            (Phase::Succeeded, None),
        ]
    );
    let last = states.last().unwrap();
    let installed = machine.home().join(".local/bin/claude");
    assert_eq!(last.installed_version.as_deref(), Some("2.1.300"));
    assert_eq!(last.version, last.installed_version);
    assert_eq!(last.source, Some(Some("local")));
    assert_eq!(
        last.executable_path,
        Some(Some(installed.display().to_string()))
    );
    assert_eq!(machine.asked(), "-fsSL https://claude.ai/install.sh\n");

    // A program that works is not installed over.
    let again = run(&vendors, job(&machine, Cli::Claude)).await;
    assert_eq!(
        told(&again),
        [
            (Phase::Verifying, Some("Checking for Claude Code.")),
            (Phase::Succeeded, None),
        ]
    );
    assert_eq!(machine.asked().lines().count(), 1);
}

#[tokio::test]
async fn a_script_that_brings_nothing_fails_in_upstreams_words() {
    for (script, message) in [
        ("exit 3", "The Codex installer failed (exit code 3)."),
        (
            "true",
            "The Codex installer finished, but T3 Code cannot find the CLI.",
        ),
        (
            "mkdir -p \"$HOME/.local/bin\"; printf '#!/bin/sh\\nexit 1\\n' >\"$HOME/.local/bin/codex\"; chmod 755 \"$HOME/.local/bin/codex\"",
            "The Codex CLI was installed but does not start.",
        ),
    ] {
        let machine = Machine::new(script);
        let states = run(&machine.vendors(), job(&machine, Cli::Codex)).await;
        let last = states.last().unwrap();
        assert_eq!(
            (last.phase, last.message.as_deref()),
            (Phase::Failed, Some(message))
        );
    }
}

/// Whether any process runs with `marker` in its command line.
#[cfg(target_os = "linux")]
fn runs(marker: &str) -> bool {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            std::fs::read(entry.path().join("cmdline"))
                .is_ok_and(|line| String::from_utf8_lossy(&line).contains(marker))
        })
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cancelled_script_leaves_nothing_running() {
    // A number that no other process on the machine sleeps for.
    let marker = format!("8{}", std::process::id());
    let machine = Machine::new(&format!(
        "setsid sleep {marker} &\ntouch \"$HOME/started\"\nsleep {marker}"
    ));
    let vendors = machine.vendors();
    let started = vendors.start(job(&machine, Cli::Claude)).await.unwrap();
    let operation = started.operation_id.unwrap();
    // The script runs on real time.
    while !machine.home().join("started").exists() {
        tokio::task::yield_now().await;
    }
    assert!(vendors.cancel(Cli::Codex, &operation).await.is_err());
    let after = vendors.cancel(Cli::Claude, &operation).await.unwrap();
    assert_eq!(
        (after.phase, after.message.as_deref()),
        (Phase::Cancelled, Some("Installation cancelled."))
    );
    // What the kill reaches is gone as soon as the kernel has ended it.
    let sleeps = format!("sleep\0{marker}");
    while runs(&sleeps) {
        tokio::task::yield_now().await;
    }
}

struct Settings(Arc<ServerSettings>);

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        Arc::clone(&self.0)
    }
}

fn service(machine: &Machine, base: &Base, releases: &Releases) -> Arc<Installs> {
    let settings = serde_json::from_value(json!({
        "providerInstances": {
            "private": {"driver": "codex", "config": {"setupMode": "managed"}},
        },
    }));
    let (antigravity, _) = installer(base, releases);
    Arc::new(Installs::new(Parts {
        antigravity,
        codex: private_codex(&machine.home(), releases),
        vendors: machine.vendors(),
        host: machine.env(),
        home: machine.home(),
        settings: Some(Arc::new(Settings(Arc::new(settings.unwrap())))),
        snapshots: None,
    }))
}

fn detail(answer: Result<Value, RpcError>) -> String {
    let Err(RpcError::Fail(error)) = answer else {
        panic!("{answer:?}");
    };
    error["detail"].as_str().unwrap().to_owned()
}

/// What is said to a subscriber until a state satisfies `until`.
struct Until<F>(Vec<Value>, F);

#[async_trait::async_trait]
impl<F: Fn(&Value) -> bool + Send> talia_app::RpcSink for Until<F> {
    async fn send(&mut self, items: Vec<Value>) -> Result<(), talia_app::SinkClosed> {
        for item in items {
            let done = (self.1)(&item);
            self.0.push(item);
            if done {
                return Err(talia_app::SinkClosed);
            }
        }
        Ok(())
    }
}

async fn heard(installs: &Installs, id: &str, until: impl Fn(&Value) -> bool + Send) -> Vec<Value> {
    let mut sink = Until(Vec::new(), until);
    let stop = tokio_util::sync::CancellationToken::new();
    installs.subscribe(id, &mut sink, &stop).await.unwrap();
    sink.0
}

#[tokio::test]
async fn googles_script_comes_first_and_the_servers_runtime_takes_over() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let machine = Machine::new("exit 1");
    let installs = service(&machine, &base, &releases);
    let started = installs.start("antigravity").await.unwrap();
    let operation = started["operationId"].clone();
    let states = heard(&installs, "antigravity", |it| it["phase"] == "succeeded").await;
    let last = states.last().unwrap();
    // One operation, whoever does the work.
    assert_eq!(last["operationId"], operation);
    assert_eq!(last["source"], "managed");
    assert_eq!(last["installedVersion"], "1.6.1");
    assert_eq!(last["canRemove"], true);
    assert_eq!(
        machine.asked(),
        "-fsSL https://antigravity.google/cli/install.sh\n"
    );

    // Removing the runtime makes the operation's result old news.
    installs.remove("antigravity").await.unwrap();
    let states = heard(&installs, "antigravity", |it| {
        it["operationId"] != operation && it["canRemove"] == false
    })
    .await;
    assert_eq!(states.last().unwrap()["phase"], "idle");
}

#[tokio::test]
async fn an_agy_that_googles_script_installs_is_the_one() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let machine = Machine::new(&leaves("agy", "1.6.1"));
    let installs = service(&machine, &base, &releases);
    installs.start("antigravity").await.unwrap();
    let states = heard(&installs, "antigravity", |it| it["phase"] == "succeeded").await;
    let last = states.last().unwrap();
    assert_eq!(last["source"], "local");
    assert_eq!(
        last["executablePath"],
        machine.home().join(".local/bin/agy").display().to_string()
    );
    assert!(!base.managed().exists());
}

#[tokio::test]
async fn what_the_server_did_not_install_it_does_not_remove() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let machine = Machine::new("true");
    let installs = service(&machine, &base, &releases);
    for id in ["claudeAgent", "codex"] {
        assert_eq!(
            detail(installs.remove(id).await),
            "T3 Code did not install this CLI, so it cannot remove it. Use the vendor's uninstall steps."
        );
    }
    // A private Codex is the server's own to install and to remove.
    let started = installs.start("private").await.unwrap();
    assert_eq!(started["driver"], "codex");
    assert_eq!(started["phase"], "downloading");
}

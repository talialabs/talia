//! Downloading, unpacking and removing a binary agent, from archives made here.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use indexmap::IndexMap;
use sha2::{Digest as _, Sha256};
use talia_acp_registry::agents::Agents;
use talia_acp_registry::binaries::Binaries;
use talia_acp_registry::catalog::Catalog;
use talia_acp_registry::fetch::{Body, Fetch, FetchError};
use talia_acp_registry::index::{self, Agent, Binary};
use talia_acp_registry::packages::Packages;
use talia_acp_registry::settings::Instance;
use talia_claude_cli::Env;
use talia_prims::ManualClock;

/// Serves these bytes at every address, or nothing.
struct Serves(Mutex<Option<Vec<u8>>>);

struct Whole(Option<Vec<u8>>);

#[async_trait]
impl Body for Whole {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, FetchError> {
        Ok(self.0.take())
    }
}

#[async_trait]
impl Fetch for Serves {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        let served = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match served {
            Some(bytes) => Ok(Box::new(Whole(Some(bytes)))),
            None => Err(FetchError::Status(404)),
        }
    }
}

fn agent() -> Agent {
    Agent {
        id: "packed".to_owned(),
        name: "Packed".to_owned(),
        version: "1.0.0+build".to_owned(),
        description: String::new(),
        authors: Vec::new(),
        license: None,
        website: None,
        repository: None,
        icon: None,
        binary: IndexMap::new(),
        npx: None,
        uvx: None,
    }
}

fn download(name: &str, command: &str, sha256: Option<String>) -> Binary {
    Binary {
        archive: format!("https://files.test/{name}"),
        command: command.to_owned(),
        sha256,
        args: Vec::new(),
        env: IndexMap::new(),
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A `.tar.gz` of what `fill` puts into a folder.
fn tarball(fill: impl FnOnce(&Path)) -> Vec<u8> {
    let folder = tempfile::tempdir().expect("a folder");
    let content = folder.path().join("content");
    std::fs::create_dir_all(&content).expect("a folder");
    fill(&content);
    let archive = folder.path().join("a.tar.gz");
    let made = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&content)
        .arg(".")
        .env("COPYFILE_DISABLE", "1")
        .status()
        .expect("tar");
    assert!(made.success());
    std::fs::read(archive).expect("an archive")
}

struct Machine {
    folder: tempfile::TempDir,
    served: Arc<Serves>,
    clock: ManualClock,
    binaries: Binaries,
}

impl Machine {
    fn new(served: Option<Vec<u8>>) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let served = Arc::new(Serves(Mutex::new(served)));
        let clock = ManualClock::at(1_000_000);
        let fetch = Arc::clone(&served) as Arc<dyn Fetch>;
        let binaries = Binaries::new(folder.path(), fetch, Arc::new(clock.clone()));
        Self {
            folder,
            served,
            clock,
            binaries,
        }
    }

    fn versions(&self) -> PathBuf {
        self.folder.path().join("tools/packed/1.0.0%2Bbuild")
    }

    async fn install(
        &self,
        binary: &Binary,
    ) -> Result<PathBuf, talia_acp_registry::refusal::Refusal> {
        let env: Env = [("PATH".into(), "/usr/bin:/bin".into())]
            .into_iter()
            .collect();
        self.binaries
            .install(&agent(), binary, "linux-x86_64", &env)
            .await
    }

    /// Nothing is left of an install that failed.
    fn assert_clean(&self) {
        let left: Vec<_> = std::fs::read_dir(self.versions())
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }
}

fn program(folder: &Path, name: &str) {
    let file = folder.join(name);
    std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
    std::fs::write(file, "#!/bin/sh\necho packed\n").expect("a program");
}

#[tokio::test]
async fn unpacks_a_checked_archive_and_keeps_it() {
    let archive = tarball(|folder| program(folder, "bin/agent"));
    let machine = Machine::new(Some(archive.clone()));
    let binary = download(
        "a.tar.gz",
        "./bin/agent",
        Some(hex(&archive).to_uppercase()),
    );
    let installed = machine.install(&binary).await.expect("installed");
    let expected = machine.versions().join("linux-x86_64/bin/agent");
    assert_eq!(installed, std::fs::canonicalize(&expected).expect("there"));
    let output = Command::new(&installed).output().expect("it runs");
    assert_eq!(output.stdout, b"packed\n");
    assert!(
        machine
            .binaries
            .has(&agent(), &binary, "linux-x86_64")
            .expect("looked")
    );
    let entries = std::fs::read_dir(machine.versions())
        .expect("a folder")
        .count();
    assert_eq!(entries, 1, "no lock and no temporary folder");

    // Kept: the server that had it is not asked again.
    *machine.served.0.lock().expect("unlocked") = None;
    machine.install(&binary).await.expect("still there");
}

#[tokio::test]
async fn takes_a_download_that_is_no_archive_as_the_program() {
    let machine = Machine::new(Some(b"#!/bin/sh\n".to_vec()));
    let installed = machine
        .install(&download("agent-linux", "agent", None))
        .await
        .expect("installed");
    assert!(installed.ends_with("linux-x86_64/agent"), "{installed:?}");
}

#[tokio::test]
async fn installs_nothing_that_is_not_what_the_index_says() {
    let archive = tarball(|folder| program(folder, "agent"));
    let machine = Machine::new(Some(archive));
    let wrong = download("a.tar.gz", "agent", Some("0".repeat(64)));
    let refusal = machine.install(&wrong).await.expect_err("another download");
    assert_eq!(
        refusal.message,
        "ACP Registry agent packed download did not match its declared SHA-256."
    );
    machine.assert_clean();

    let missing = download("a.tar.gz", "other", None);
    let refusal = machine.install(&missing).await.expect_err("not in it");
    assert_eq!(
        refusal.message,
        "ACP Registry archive for packed did not contain 'other'."
    );
    machine.assert_clean();

    let escaping = download("a.tar.gz", "../../escape", None);
    let refusal = machine.install(&escaping).await.expect_err("outside");
    assert_eq!(
        refusal.message,
        "ACP Registry agent packed declares an unsafe command path '../../escape'."
    );

    let machine = Machine::new(None);
    let refusal = machine
        .install(&download("a.tar.gz", "agent", None))
        .await
        .expect_err("gone");
    assert_eq!(
        refusal.message,
        "Could not download ACP Registry agent packed 1.0.0+build."
    );
    assert_eq!(refusal.wire()["reason"], "download_failed");
    machine.assert_clean();
}

#[tokio::test]
async fn refuses_a_program_that_is_a_link_to_outside() {
    let archive = tarball(|folder| {
        std::os::unix::fs::symlink("/bin/sh", folder.join("agent")).expect("a link");
    });
    let machine = Machine::new(Some(archive));
    let refusal = machine
        .install(&download("a.tar.gz", "agent", None))
        .await
        .expect_err("outside");
    assert_eq!(
        refusal.message,
        "ACP Registry archive command resolves outside its installation directory."
    );
    machine.assert_clean();
}

#[tokio::test]
async fn writes_nothing_through_a_link_of_the_archive() {
    let folder = tempfile::tempdir().expect("a folder");
    let outside = folder.path().join("outside");
    let (links, files) = (folder.path().join("links"), folder.path().join("files"));
    for made in [&outside, &links, &files.join("escape")] {
        std::fs::create_dir_all(made).expect("a folder");
    }
    // A link to outside first, then a file below its name.
    std::os::unix::fs::symlink(&outside, links.join("escape")).expect("a link");
    std::fs::write(files.join("escape/file"), "written").expect("a file");
    program(&files, "agent");
    let archive = folder.path().join("a.tar.gz");
    let made = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&links)
        .arg("./escape")
        .arg("-C")
        .arg(&files)
        .args(["./escape/file", "./agent"])
        .env("COPYFILE_DISABLE", "1")
        .status()
        .expect("tar");
    assert!(made.success());
    let machine = Machine::new(Some(std::fs::read(archive).expect("an archive")));
    let _ = machine.install(&download("a.tar.gz", "agent", None)).await;
    assert!(!outside.join("file").exists());
}

#[tokio::test]
async fn does_not_follow_an_agent_folder_that_is_a_link() {
    let machine = Machine::new(None);
    let elsewhere = machine.folder.path().join("elsewhere");
    let kept = elsewhere.join("1.0.0/linux-x86_64");
    std::fs::create_dir_all(&kept).expect("a folder");
    std::fs::create_dir_all(machine.folder.path().join("tools")).expect("a folder");
    let link = machine.folder.path().join("tools/packed");
    std::os::unix::fs::symlink(&elsewhere, link).expect("a link");
    let removed = machine.binaries.uninstall("packed", false).await;
    assert!(!removed.expect("answered"));
    assert!(kept.exists());
}

#[tokio::test]
async fn removes_only_the_binaries_of_an_agent_nobody_names() {
    let machine = Machine::new(Some(b"#!/bin/sh\n".to_vec()));
    let binary = download("agent", "agent", None);
    machine.install(&binary).await.expect("installed");
    // A package of the same agent, and a folder that is a link elsewhere.
    let package = machine.versions().join("npm/kept");
    std::fs::create_dir_all(&package).expect("a folder");
    let elsewhere = machine.folder.path().join("elsewhere");
    std::fs::create_dir_all(elsewhere.join("linux-x86_64")).expect("a folder");
    let link = machine.folder.path().join("tools/packed/linked");
    std::os::unix::fs::symlink(&elsewhere, link).expect("a link");

    let uninstall = |referenced| machine.binaries.uninstall("packed", referenced);
    machine.binaries.reserve("packed");
    assert!(!uninstall(false).await.expect("just prepared"));
    machine.clock.advance(Duration::from_secs(31)).await;
    assert!(!uninstall(true).await.expect("an instance names it"));
    assert!(machine.versions().join("linux-x86_64/agent").exists());

    assert!(uninstall(false).await.expect("removed"));
    assert!(!machine.versions().join("linux-x86_64").exists());
    assert!(package.exists(), "a package stays");
    assert!(
        elsewhere.join("linux-x86_64").exists(),
        "links are not followed"
    );
    assert!(!uninstall(false).await.expect("nothing left"));

    for id in ["..", "../elsewhere", "", "A", "a/b"] {
        let refusal = machine.binaries.uninstall(id, false).await.expect_err(id);
        assert_eq!(
            refusal.message,
            "ACP Registry managed binary uninstall received an invalid agent ID."
        );
    }
}

/// An index of one binary agent for this computer.
struct Index;

#[async_trait]
impl Fetch for Index {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        let platform = index::platform().expect("a platform");
        let download = serde_json::json!({"archive": "https://files.test/agent", "cmd": "agent"});
        let index = serde_json::json!({"version": "1.0.0", "agents": [{
            "id": "packed", "name": "Packed", "version": "1.0.0", "description": "",
            "distribution": {"binary": {platform: download}},
        }]});
        Ok(Box::new(Whole(Some(index.to_string().into_bytes()))))
    }
}

/// A download that does not come before `release` says so.
struct Held {
    release: tokio::sync::watch::Receiver<bool>,
    asked: AtomicUsize,
}

#[async_trait]
impl Fetch for Held {
    async fn get(&self, _url: &str) -> Result<Box<dyn Body>, FetchError> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let mut release = self.release.clone();
        let _ = release.wait_for(|released| *released).await;
        Ok(Box::new(Whole(Some(b"#!/bin/sh\n".to_vec()))))
    }
}

#[tokio::test]
async fn a_second_start_waits_for_the_download_however_long_it_takes() {
    let folder = tempfile::tempdir().expect("a folder");
    let base = folder.path().join("base");
    let clock = ManualClock::at(1_000_000);
    let (release, released) = tokio::sync::watch::channel(false);
    let held = Arc::new(Held {
        release: released,
        asked: AtomicUsize::new(0),
    });
    let catalog = Catalog::new(
        "https://registry.test/registry.json",
        &base.join("caches"),
        Arc::new(Index),
        Arc::new(clock.clone()),
    );
    let binaries = Binaries::new(&base, Arc::clone(&held) as _, Arc::new(clock.clone()));
    let packages = Packages::new(&base, Arc::new(clock.clone()));
    let agents = Arc::new(Agents::new(catalog, packages, binaries));
    let entry = serde_json::json!({"config": {"agentId": "packed"}});
    let env: Env = [("PATH".into(), "/usr/bin:/bin".into())]
        .into_iter()
        .collect();
    let instance = Arc::new(Instance::read(&entry, &env, folder.path()).expect("an instance"));
    let start = || {
        let (agents, instance) = (Arc::clone(&agents), Arc::clone(&instance));
        let cwd = folder.path().to_owned();
        tokio::spawn(async move { agents.command(&instance, "packed", &cwd, &[]).await })
    };
    let (first, second) = (start(), start());
    while held.asked.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    // Past the wait for a lock file, and past the age that makes it stale.
    clock.advance(Duration::from_secs(31)).await;
    clock.advance(Duration::from_secs(5 * 60)).await;
    assert!(!first.is_finished() && !second.is_finished());
    release.send_replace(true);
    for started in [first, second] {
        let command = started.await.expect("ran").expect("started");
        assert!(command.program.ends_with("/agent"), "{}", command.program);
    }
    assert_eq!(held.asked.load(Ordering::SeqCst), 1);
}

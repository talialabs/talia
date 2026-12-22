//! From the release server to the program in place, and away again.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_antigravity::managed::{self, Runtimes};
use talia_install::antigravity::{Installer, Limits, Setup};
use talia_install::codex::{self, Codex, release::LocalPin};
use talia_install::release::Source;
use talia_install::state::{InstallState, Phase};
use talia_prims::{SystemRandom, clock::SystemClock, uuid::Uuids};

use crate::releases::{Release, Releases, unlock};

/// A server's base folder; what was installed in it can be removed.
pub struct Base(pub tempfile::TempDir);

impl Drop for Base {
    fn drop(&mut self) {
        unlock(self.0.path());
    }
}

impl Base {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub fn managed(&self) -> PathBuf {
        managed::directory(self.0.path())
    }
}

pub fn installer(base: &Base, releases: &Releases) -> (Arc<Installer>, Arc<Runtimes>) {
    let clock = Arc::new(SystemClock::new());
    let runtimes = Arc::new(Runtimes::default());
    let installer = Installer::new(Setup {
        managed: base.managed(),
        runtimes: Arc::clone(&runtimes),
        source: Source::local(&releases.base).unwrap(),
        limits: Limits {
            download: 1 << 20,
            executable: 1 << 20,
            free: 1 << 20,
        },
        clock: clock.clone(),
        uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
        update_checks: Box::new(|| false),
    });
    (installer, runtimes)
}

/// A private Codex under `home` that looks for its releases where nothing
/// that can be installed is.
pub fn private_codex(home: &Path, releases: &Releases) -> Arc<Codex> {
    let clock = Arc::new(SystemClock::new());
    let pin = LocalPin {
        version: "0.166.0".to_owned(),
        sha256: "0".repeat(64),
        bytes: 1,
    };
    Codex::new(codex::Setup {
        managed: codex::directory(home),
        source: codex::release::Source::local(&releases.base, "linux", "x64", pin).unwrap(),
        env: talia_claude_cli::Env::new(),
        clock: clock.clone(),
        uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
        update_checks: Box::new(|| false),
    })
}

/// Starts an installation and returns every state it goes through.
pub async fn install(installer: &Arc<Installer>) -> Vec<InstallState> {
    let (_, mut changes) = installer.watch();
    let started = installer.start().await.unwrap();
    let mut states = Vec::new();
    loop {
        let state = changes.recv().await.unwrap();
        // What was said before it began is of the one before.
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

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    path.metadata().unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn installs_the_newest_release_and_tells_each_step() {
    let release = Release::new("1.6.1");
    let releases = Releases::serve(release.clone()).await;
    let base = Base::new();
    let (installer, _) = installer(&base, &releases);
    let states = install(&installer).await;
    let mut phases: Vec<Phase> = states.iter().map(|state| state.phase).collect();
    phases.dedup();
    let end = states.last().unwrap();
    assert_eq!(
        phases,
        [
            Phase::Downloading,
            Phase::Extracting,
            Phase::Verifying,
            Phase::Succeeded
        ],
        "{end:?}"
    );
    // As upstream, progress is told every quarter second, so a download that is
    // quicker than that shows none.
    assert_eq!(end.total_bytes, Some(release.archive.len() as u64));
    assert_eq!(end.installed_version.as_deref(), Some("1.6.1"));
    assert_eq!(end.source, Some(Some("managed")));
    assert!(end.can_remove);

    let managed = base.managed();
    let pointer = std::fs::read_to_string(managed.join("active.json")).unwrap();
    assert_eq!(pointer, format!("{{\"releaseId\":\"{}\"}}", release.id()));
    assert_eq!(names(&managed), ["active.json", "versions"]);
    assert_eq!(names(&managed.join("versions")), [release.id()]);
    let folder = managed.join("versions").join(release.id());
    assert_eq!(names(&folder), [".install-complete.json", "antigravity"]);
    // Nothing of a release can be changed once it is in use.
    assert_eq!(mode(&folder), 0o500);
    assert_eq!(mode(&folder.join("antigravity")), 0o555);
    assert_eq!(mode(&folder.join(".install-complete.json")), 0o400);
    let found = managed::active(&managed).unwrap().unwrap();
    assert_eq!(found.version, "1.6.1");
    let program = found.executable.display().to_string();
    assert_eq!(end.executable_path, Some(Some(program)));
}

#[tokio::test]
async fn a_download_that_does_not_match_is_not_installed() {
    let mut release = Release::new("1.6.1");
    release.sha512 = "a".repeat(128);
    let releases = Releases::serve(release).await;
    let base = Base::new();
    let (installer, _) = installer(&base, &releases);
    let states = install(&installer).await;
    let end = states.last().unwrap();
    assert_eq!(end.phase, Phase::Failed);
    assert_eq!(
        end.message.as_deref(),
        Some("The Antigravity download failed its size or checksum check. Nothing was installed.")
    );
    assert_eq!(names(&base.managed()), ["versions"]);
    assert_eq!(
        names(&base.managed().join("versions")),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_program_that_is_not_what_was_asked_for_is_not_installed() {
    // The manifest says another version than the program does.
    let mut release = Release::new("1.6.1");
    release.version = "1.7.0".to_owned();
    let releases = Releases::serve(release).await;
    let base = Base::new();
    let (installer, _) = installer(&base, &releases);
    let states = install(&installer).await;
    let end = states.last().unwrap();
    assert_eq!(end.phase, Phase::Failed, "{end:?}");
    assert_eq!(
        names(&base.managed().join("versions")),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn a_newer_release_takes_the_place_of_the_old_one_unless_that_runs() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let (installer, runtimes) = installer(&base, &releases);
    install(&installer).await;
    let first = managed::active(&base.managed()).unwrap().unwrap();
    let lease = runtimes.lease(&first.executable).unwrap();

    let newer = Release::new("1.7.0");
    releases.publish(newer.clone());
    let states = install(&installer).await;
    assert_eq!(states.last().unwrap().phase, Phase::Succeeded);
    let versions = base.managed().join("versions");
    let mut both = vec![first.id.clone(), newer.id()];
    both.sort();
    assert_eq!(names(&versions), both, "the one in use stays");

    drop(lease);
    let last = Release::new("1.8.0");
    releases.publish(last.clone());
    install(&installer).await;
    assert_eq!(names(&versions), [last.id()]);
}

#[tokio::test]
async fn a_download_can_be_cancelled() {
    let mut release = Release::new("1.6.1");
    release.stalls = true;
    let releases = Releases::serve(release).await;
    let base = Base::new();
    let (installer, _) = installer(&base, &releases);
    let (_, mut changes) = installer.watch();
    let started = installer.start().await.unwrap();
    let operation = started.operation_id.unwrap();
    // The server has answered, and then stops in the middle.
    while changes.recv().await.unwrap().total_bytes.is_none() {}
    assert!(installer.cancel("another").await.is_err());
    let end = installer.cancel(&operation).await.unwrap();
    assert_eq!(end.phase, Phase::Cancelled);
    assert_eq!(
        end.message.as_deref(),
        Some("Installation cancelled. The previous runtime is unchanged.")
    );
    assert_eq!(
        names(&base.managed().join("versions")),
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn the_runtime_is_removed_unless_it_is_in_use() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let (installer, runtimes) = installer(&base, &releases);
    install(&installer).await;
    let release = managed::active(&base.managed()).unwrap().unwrap();
    let lease = runtimes.lease(&release.executable).unwrap();
    let refused = installer.remove(Vec::new()).await.unwrap_err();
    assert_eq!(
        refused.detail,
        "Stop Antigravity sessions and sign-in flows before removing its managed runtime."
    );
    drop(lease);
    let refused = installer
        .remove(vec![release.executable.clone()])
        .await
        .unwrap_err();
    assert_eq!(
        refused.detail,
        "A provider instance has a custom path inside this managed runtime. Clear that path before removing it."
    );
    let end = installer.remove(Vec::new()).await.unwrap();
    assert_eq!(end.phase, Phase::Idle);
    assert!(!end.can_remove);
    assert_eq!(end.installed_version, None);
    assert!(!base.managed().exists());
}

#[tokio::test]
async fn a_server_that_starts_finds_what_is_installed() {
    let releases = Releases::serve(Release::new("1.6.1")).await;
    let base = Base::new();
    let (first, _) = installer(&base, &releases);
    install(&first).await;
    // Left over from a release that was in use when the next one arrived.
    let left_over = base.managed().join("versions").join("c".repeat(64));
    fs::create_dir(&left_over).unwrap();
    let (second, _) = installer(&base, &releases);
    second.load().await;
    let state = second.state();
    assert_eq!(state.phase, Phase::Idle);
    assert_eq!(state.installed_version.as_deref(), Some("1.6.1"));
    assert_eq!(state.source, Some(Some("managed")));
    assert!(state.can_remove);
    assert!(!left_over.exists(), "old releases go as the server starts");
    assert_eq!(names(&base.managed().join("versions")).len(), 1);
}

//! The one-click update (`providerMaintenanceRunner.ts`): one at a time for an
//! installation, never while one of its agents starts or Codex works, and with what it says shown on
//! the instances that run it.

use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::{Value, json};
use talia_prims::Clock;
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::process::Command;
use tokio::sync::mpsc;

use crate::install::{behind, which};
use crate::{
    Action, Install, Maintenance, Program, Source, Update, installed_version, latest, machine_lock,
    runs, semver, targeted, update_to,
};

const RESTART: &str =
    "OpenCode CLI updated. Restart the configured local OpenCode server to use the new version.";
const MOST_OUTPUT: usize = 10_000;
const PROGRESS_EVERY: Duration = Duration::from_secs(1);
const PROGRESS_LENGTH: usize = 200;
const PARTIAL_LENGTH: usize = 4_096;
/// How long running work is given to finish before the update gives up.
const DRAIN: Duration = Duration::from_secs(5);
const BUSY: &str = "Active turns or a running server are using this provider. Finish or stop them, then try updating again.";
const UNSUPPORTED: &str = "This provider does not support one-click updates.";
const RUNNING: &str = "An update is already running for this provider.";
const CHANGED: &str = "Provider installation changed. Refresh and try again.";
const UNVERIFIED: &str =
    "Could not verify the latest provider version. Check the network connection and try again.";
const NOT_CHOSEN: &str = "This version is no longer recommended or this installer cannot install a specific version. Refresh provider settings.";
const INCOMPATIBLE: &str = "The latest provider version is incompatible with this T3 Code release. Review provider settings.";
/// curl then gives up a stalled download while Homebrew still holds its locks.
const BREW_CURL_LIMITS: &str = "connect-timeout = 30\nspeed-limit = 1\nspeed-time = 120\n";

/// The instances, as the update sees and marks them.
#[async_trait]
pub trait Instances: Send + Sync {
    /// The instance's program as it is now.
    fn program(&self, instance: &str) -> Option<Program>;
    /// Every instance that is on.
    fn enabled(&self) -> Vec<String>;
    /// Every instance there is, on or off.
    fn configured(&self) -> Vec<String>;
    /// Until the guard drops, no agent of these instances starts.
    fn hold(&self, instances: &[String]) -> Box<dyn Any + Send + Sync>;
    /// Ends the agents of these instances that no turn runs on.
    async fn close_idle(&self, instances: &[String]);
    /// The list as clients are shown it.
    fn list(&self) -> Vec<Value>;
    /// Checks every instance again and returns the list.
    async fn refresh(&self) -> Vec<Value>;
    /// Puts `state` on the instances as their `updateState`.
    fn show(&self, instances: &[String], state: Option<Value>);
    /// Has the instance's driver do what follows an update of its program.
    async fn after_update(&self, _instance: &str) {}
    /// Checks the instance again and returns its snapshot.
    async fn check(&self, instance: &str) -> Option<Value>;
    /// Whether an agent of any of these instances is working.
    async fn working(&self, instances: &[String]) -> bool;
    /// Whether the model manifest rates `version` of `driver` as broken or
    /// unsupported.
    fn incompatible(&self, _driver: &str, _version: &str) -> bool {
        false
    }
    /// Whether the model manifest recommends just this version of `driver`,
    /// and rates it supported.
    fn recommends(&self, _driver: &str, _version: &str) -> bool {
        false
    }
    /// What was just shown on these instances is about a chosen version, so
    /// being the newest does not make it old news.
    fn keep(&self, _instances: &[String]) {}
}

/// What an update that nobody asked for is for: it goes on only while `gate`
/// is open and `release` is still the newest one, and otherwise leaves the
/// instances as it found them.
struct Unattended {
    release: String,
    gate: Arc<dyn Gate>,
    /// The `updateState` to put back.
    before: Option<Value>,
}

impl Unattended {
    /// An installer that names no release before it installs is trusted with
    /// the one that was waited for.
    async fn may_start(&self, latest: Option<&str>) -> bool {
        let plain = |version: &str| version.strip_prefix('v').unwrap_or(version).to_owned();
        latest.is_none_or(|latest| plain(latest) == plain(&self.release)) && self.gate.open().await
    }
}

/// Whether the server may update a provider now without anybody asking.
#[async_trait]
pub trait Gate: Send + Sync {
    async fn open(&self) -> bool;
}

/// The installers that run, by process group.
#[derive(Default)]
struct Installers {
    /// The server is stopping: none may start.
    stopping: bool,
    running: HashSet<Pid>,
}

/// One installer's processes, killed if their command is given up.
struct Installing<'a> {
    runner: &'a Runner,
    group: latest::Group,
}

impl Drop for Installing<'_> {
    fn drop(&mut self) {
        // Still set, so not waited for: the group kills as it is dropped.
        if let Some(pid) = self.group.0 {
            lock(&self.runner.installers).running.remove(&pid);
        }
    }
}

pub struct Runner {
    maintenance: Arc<Maintenance>,
    instances: Arc<dyn Instances>,
    clock: Arc<dyn Clock>,
    drain: Duration,
    /// The installations whose update has been asked for and not ended.
    asked: Mutex<HashSet<String>>,
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    installers: Mutex<Installers>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The driver and command: one installation.
fn key(driver: &str, update: &Update) -> String {
    let mut key = vec![driver, &update.lock_key, &update.executable];
    key.extend(update.args.iter().map(String::as_str));
    key.join("\0")
}

/// The installation an update would replace: its lock, and what tells it
/// apart. None where the server updates nothing.
fn target(driver: &str, install: &Install) -> Option<(String, String)> {
    match &install.action {
        Action::Run(update) => Some((update.lock_key.clone(), key(driver, update))),
        Action::Download { .. } => {
            let lock = format!("{driver}-managed");
            let key = [driver, &lock].join("\0");
            Some((lock, key))
        }
        Action::Manual { .. } => None,
    }
}

/// The mark of an asked update, taken back however the update ends.
struct Asked {
    runner: Arc<Runner>,
    key: String,
}

impl Drop for Asked {
    fn drop(&mut self) {
        lock(&self.runner.asked).remove(&self.key);
    }
}

struct Run {
    instance: String,
    driver: String,
    lock_key: String,
    shown_on: Vec<String>,
    started: Option<String>,
    unattended: Option<Unattended>,
    /// The one version asked for, instead of the newest.
    chosen: Option<String>,
}

impl Runner {
    pub fn new(
        maintenance: Arc<Maintenance>,
        instances: Arc<dyn Instances>,
        clock: Arc<dyn Clock>,
    ) -> Arc<Self> {
        Self::with_drain(maintenance, instances, clock, DRAIN)
    }

    pub fn with_drain(
        maintenance: Arc<Maintenance>,
        instances: Arc<dyn Instances>,
        clock: Arc<dyn Clock>,
        drain: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            maintenance,
            instances,
            clock,
            drain,
            asked: Mutex::default(),
            locks: Mutex::default(),
            installers: Mutex::default(),
        })
    }

    fn now(&self) -> String {
        let at = talia_contracts::DateTimeUtc::from_epoch_millis(self.clock.now_millis());
        at.unwrap_or_default().to_string()
    }

    fn state(&self, run: &Run, status: &str, message: &str, output: Option<String>) {
        let running = matches!(status, "queued" | "running");
        let finished = (!running).then(|| self.now());
        self.instances.show(
            &run.shown_on,
            Some(json!({
                "status": status,
                "startedAt": run.started,
                "finishedAt": finished,
                "message": message,
                "output": output,
            })),
        );
        if run.chosen.is_some() {
            self.instances.keep(&run.shown_on);
        }
    }

    /// Leaves the instances as they were before an update that nobody asked
    /// for and that is dropped.
    fn put_back(&self, run: &Run) {
        let before = run.unattended.as_ref().and_then(|it| it.before.clone());
        self.instances.show(&run.shown_on, before);
    }

    /// The installation that the instance runs, as one name. Instances that
    /// share a program share it.
    pub(crate) async fn installation(&self, instance: &str) -> Option<String> {
        let (program, install) = self.install(instance).await?;
        target(&program.driver, &install).map(|(_, key)| key)
    }

    pub(crate) fn instances(&self) -> &dyn Instances {
        &*self.instances
    }

    async fn install(&self, instance: &str) -> Option<(Program, Install)> {
        let program = self.instances.program(instance)?;
        let install = self.maintenance.resolve_now(&program).await?;
        Some((program, install))
    }

    /// This instance and those of `others` that run an installation `same`
    /// accepts.
    async fn sharing(
        &self,
        run: &Run,
        others: Vec<String>,
        same: impl Fn(&Program, &Install) -> bool,
    ) -> Vec<String> {
        let mut all = vec![run.instance.clone()];
        for other in others {
            if other == run.instance {
                continue;
            }
            if let Some((program, install)) = self.install(&other).await
                && program.driver == run.driver
                && same(&program, &install)
            {
                all.push(other);
            }
        }
        all
    }

    /// Updates the instance's program and returns the list. The update goes on
    /// when the caller stops waiting: an installer stopped halfway leaves half
    /// a program.
    ///
    /// # Errors
    ///
    /// Why no update was started.
    pub async fn update(
        self: &Arc<Self>,
        instance: &str,
        target_version: Option<&str>,
    ) -> Result<Vec<Value>, &'static str> {
        let chosen = target_version.map(str::to_owned);
        self.start(instance, chosen, None).await?;
        Ok(self.instances.list())
    }

    /// The update that nobody asked for, of `release` and of no other.
    pub(crate) async fn update_unattended(
        self: &Arc<Self>,
        instance: &str,
        release: &str,
        gate: Arc<dyn Gate>,
    ) -> Result<(), &'static str> {
        let list = self.instances.list();
        let shown = list.iter().find(|it| it["instanceId"] == instance);
        let unattended = Unattended {
            release: release.to_owned(),
            gate,
            before: shown.and_then(|it| it.get("updateState")).cloned(),
        };
        self.start(instance, None, Some(unattended)).await
    }

    async fn start(
        self: &Arc<Self>,
        instance: &str,
        chosen: Option<String>,
        unattended: Option<Unattended>,
    ) -> Result<(), &'static str> {
        let (program, install) = self.install(instance).await.ok_or(UNSUPPORTED)?;
        let (lock_key, asked_for) = target(&program.driver, &install).ok_or(UNSUPPORTED)?;
        if !lock(&self.asked).insert(asked_for.clone()) {
            return Err(RUNNING);
        }
        let asked = Asked {
            runner: Arc::clone(self),
            key: asked_for.clone(),
        };
        let mut run = Run {
            instance: instance.to_owned(),
            driver: program.driver.clone(),
            lock_key,
            shown_on: Vec::new(),
            started: None,
            unattended,
            chosen,
        };
        let temporary = crate::temporary(&program.server);
        let runner = Arc::clone(self);
        // Nothing is awaited between the mark and the task: a caller that stops
        // waiting must not leave the mark behind.
        let task = tokio::spawn(async move {
            let _asked = asked;
            let others = runner.instances.enabled();
            run.shown_on = runner
                .sharing(&run, others, |other, its| {
                    target(&other.driver, its).is_some_and(|(_, key)| key == asked_for)
                })
                .await;
            let shared = Arc::clone(lock(&runner.locks).entry(run.lock_key.clone()).or_default());
            let queued = |run: &Run| {
                let message = "Waiting for another provider update to finish.";
                runner.state(run, "queued", message, None);
            };
            let _held = match shared.try_lock() {
                Ok(held) => held,
                Err(_) => {
                    queued(&run);
                    shared.lock().await
                }
            };
            let folder = machine_lock::folder(&temporary, &run.lock_key);
            let machine = machine_lock::acquire(folder, &runner.clock, || queued(&run)).await;
            // Upstream goes on without the lock; an update that nobody asked
            // for does not.
            if machine.is_none() && run.unattended.is_some() {
                return runner.put_back(&run);
            }
            runner.run(&mut run, &temporary).await;
        });
        if let Err(error) = task.await {
            tracing::error!(%error, "a provider update ended badly");
        }
        Ok(())
    }

    /// Running work did not end. An update that nobody asked for is dropped
    /// without a word.
    fn busy(&self, run: &Run) {
        match run.unattended {
            Some(_) => self.put_back(run),
            None => self.state(run, "failed", BUSY, None),
        }
    }

    /// Why `latest` is not installed: the manifest says that it does not work,
    /// or nobody can say which release a provider would get that talia runs
    /// only up to some one.
    fn refused(&self, run: &Run, install: &Install, latest: Option<&str>) -> Option<&'static str> {
        if latest.is_some_and(|latest| self.instances.incompatible(&run.driver, latest)) {
            return Some(INCOMPATIBLE);
        }
        match latest {
            _ if !limited(install) && install.source != Source::Antigravity => None,
            None => Some(UNVERIFIED),
            Some(latest) => {
                let runs = install.package.is_none_or(|package| runs(package, latest));
                (!runs).then_some(INCOMPATIBLE)
            }
        }
    }

    async fn run(&self, run: &mut Run, temporary: &std::path::Path) {
        run.started = Some(self.now());
        self.state(run, "running", "Checking for the latest version", None);
        // The program may have changed while another update ran.
        let fresh = self.install(&run.instance).await;
        let same = |it: &(Program, Install)| {
            target(&run.driver, &it.1).is_some_and(|(lock, _)| lock == run.lock_key)
        };
        let Some((program, install)) = fresh.filter(same) else {
            return self.state(run, "failed", CHANGED, None);
        };
        // Which OpenCode is installed decides what it may be given. One whose
        // version cannot be read is left as it is: it may be a 2, which the
        // package of 1.x would replace.
        if run.driver == "opencode" && program.version.is_none() {
            return self.state(run, "failed", UNVERIFIED, None);
        }
        // A chosen version is one that the manifest recommends now, of a
        // package manager that installs it. Nothing else of the newest release
        // is about it.
        let chosen = match &run.chosen {
            None => None,
            Some(version) => {
                let command = (install.update())
                    .and_then(|update| targeted(update, install.package, version))
                    .filter(|_| {
                        install.package.is_none_or(|package| runs(package, version))
                            && self.instances.recommends(&run.driver, version)
                    });
                match command {
                    Some(command) => Some(command),
                    None => return self.state(run, "failed", NOT_CHOSEN, None),
                }
            }
        };
        let Some(planned) = install.update().cloned() else {
            return self.download(run, &install).await;
        };
        let mut latest = None;
        if chosen.is_none() {
            latest = self.maintenance.latest.of(&install, true).await;
            if let Some(why) = self.refused(run, &install, latest.as_deref()) {
                return self.state(run, "failed", why, None);
            }
            // The wait for another installer can outlast the reason the update
            // was started, and a newer release can have landed.
            if let Some(unattended) = &run.unattended
                && !unattended.may_start(latest.as_deref()).await
            {
                return self.put_back(run);
            }
            let before = self.instances.check(&run.instance).await;
            if let (Some(snapshot), Some(latest)) = (&before, &latest)
                && snapshot["installed"] == true
                && snapshot["status"] != "error"
                && installed_version(snapshot)
                    .is_some_and(|version| install.compare(version, latest).is_ge())
            {
                let message = if server_is_older(run, snapshot) {
                    RESTART
                } else {
                    "Already up to date."
                };
                return self.state(run, "succeeded", message, None);
            }
        }
        self.state(
            run,
            "running",
            "Waiting for running provider work to finish.",
            None,
        );
        let lock_key = planned.lock_key.clone();
        // Those that are off too: they may still have an agent running.
        let others = self.instances.configured();
        let users = self
            .sharing(run, others, |_, its| {
                its.update().is_some_and(|it| it.lock_key == lock_key)
            })
            .await;
        // Before the wait, so that no agent starts from here to the end.
        let _held = self.instances.hold(&users);
        let mut waited = Duration::ZERO;
        while self.instances.working(&users).await {
            if waited >= self.drain {
                return self.busy(run);
            }
            let step = Duration::from_millis(250);
            tokio::time::sleep(step).await;
            waited += step;
        }
        // The wait can be long: whose installation is it now?
        let now = self.install(&run.instance).await;
        let same = |it: &Install| {
            let now = it.update().map(|update| key(&run.driver, update));
            now == Some(key(&run.driver, &planned))
        };
        if !now.is_some_and(|(_, it)| same(&it)) {
            return self.state(run, "failed", CHANGED, None);
        }
        // `agy update` takes whatever its channel names by now.
        if install.source == Source::Antigravity {
            self.state(run, "running", "Checking for the latest version", None);
            if self.maintenance.latest.of(&install, true).await.is_none() {
                return self.state(run, "failed", UNVERIFIED, None);
            }
        }
        // The wait can also outlast the newest release. A refresh meanwhile
        // moves what `brew upgrade` installs, so Homebrew is asked again and
        // kept from being refreshed until it has run.
        let brew = self.maintenance.latest.held_brew(&install).await;
        let held = brew.as_ref().map(|(_, version)| version.clone());
        if let Some(version) = &held
            && let Some(why) = self.refused(run, &install, version.as_deref())
        {
            return self.state(run, "failed", why, None);
        }
        // Or the reason for an update that nobody asked for.
        if let Some(unattended) = &run.unattended {
            let again = match &held {
                Some(version) => version.clone(),
                None => self.maintenance.latest.of(&install, true).await,
            };
            if !unattended.may_start(again.as_deref()).await {
                return self.put_back(run);
            }
            // Where talia runs a provider only up to some release, one that
            // cannot be named is not taken.
            if let Some(why) = self.refused(run, &install, again.as_deref()) {
                return self.state(run, "failed", why, None);
            }
        }
        // An idle agent reads files of the program that is replaced.
        self.instances.close_idle(&users).await;
        // One that a turn took meanwhile was not ended.
        if self.instances.working(&users).await {
            return self.busy(run);
        }
        let mut update =
            chosen.unwrap_or_else(|| update_to(&planned, install.package, latest.as_deref()));
        // OpenCode's installer takes the newest release of any major unless one
        // is named.
        if update.lock_key == "opencode-native"
            && let Some(latest) = &latest
            && let Some(at) = update.args.iter().position(|arg| arg == "upgrade")
        {
            update.args.insert(at + 1, latest.clone());
        }
        let ran = self.command(run, temporary, &update).await;
        // The check that follows asks Homebrew again.
        drop(brew);
        let said = match ran {
            Ok(said) => said,
            Err(why) => return self.state(run, "failed", &why, None),
        };
        let output = said.output();
        if said.code != Some(0) {
            tracing::warn!(command = %describe(&update), code = ?said.code, "a provider update failed");
            return self.state(run, "failed", &said.failure(), output);
        }
        self.verify(run, output).await;
    }

    /// The server's download lands beside the release that open sessions hold,
    /// so nothing stops for it (`managedUpdate`).
    async fn download(&self, run: &Run, planned: &Install) {
        if let Some(unattended) = &run.unattended
            && let Action::Download { newest, .. } = &planned.action
            && !unattended.may_start(newest.as_deref()).await
        {
            return self.put_back(run);
        }
        if let Action::Download {
            newest: Some(newest),
            ..
        } = &planned.action
            && self.instances.incompatible(&run.driver, newest)
        {
            return self.state(run, "failed", INCOMPATIBLE, None);
        }
        let snapshot = self.instances.check(&run.instance).await;
        let works = snapshot.is_some_and(|it| it["installed"] == true && it["status"] != "error");
        let found = self.install(&run.instance).await;
        if let Some((_, install)) = &found
            && let Action::Download {
                installed: Some(installed),
                newest: Some(newest),
                versions,
            } = &install.action
            && !behind(installed, newest, *versions)
            && works
        {
            return self.state(run, "succeeded", "Already up to date.", None);
        }
        self.state(run, "running", "Installing the latest version", None);
        let Some(downloads) = self.maintenance.latest.downloads() else {
            return self.state(run, "failed", UNSUPPORTED, None);
        };
        let told = |step: String| self.state(run, "running", &step, None);
        if let Err(why) = downloads.install(&run.driver, &told).await {
            return self.state(run, "failed", &why, None);
        }
        self.verify(run, None).await;
    }

    /// What the update left behind.
    async fn verify(&self, run: &Run, output: Option<String>) {
        self.state(run, "running", "Verifying the installed version", None);
        self.instances.after_update(&run.instance).await;
        let snapshot = self.instances.check(&run.instance).await;
        let after = self.install(&run.instance).await;
        // A chosen version is meant to be older than the newest one.
        let latest = match &after {
            Some((_, install)) if run.chosen.is_none() => {
                self.maintenance.latest.of(install, true).await
            }
            _ => None,
        };
        let behind_its_download = after.as_ref().is_some_and(|(_, install)| {
            matches!(
                &install.action,
                Action::Download { installed, newest: Some(newest), versions }
                    if installed
                        .as_ref()
                        .is_none_or(|installed| behind(installed, newest, *versions))
            )
        });
        let broken = snapshot.as_ref().is_none_or(|snapshot| {
            snapshot["installed"] != true
                || snapshot["status"] == "error"
                    && (snapshot["auth"]["status"] != "unauthenticated"
                        || snapshot["version"].as_str().is_none())
                || run.chosen.as_deref().is_some_and(|chosen| {
                    let found = installed_version(snapshot)
                        .map(|version| version.strip_prefix('v').unwrap_or(version));
                    found != Some(chosen)
                })
        });
        let outdated = behind_its_download
            || snapshot.as_ref().is_some_and(|snapshot| {
                let order = |version: &str, latest: &str| match &after {
                    Some((_, install)) => install.compare(version, latest),
                    None => semver::compare(version, latest),
                };
                installed_version(snapshot)
                    .zip(latest.as_deref())
                    .is_some_and(|(version, latest)| order(version, latest).is_lt())
            });
        let cannot_start = snapshot
            .as_ref()
            .filter(|snapshot| snapshot["status"] == "error")
            .and_then(|snapshot| snapshot["message"].as_str())
            .map(str::trim)
            .filter(|message| !message.is_empty());
        let (status, message) = if broken {
            let message = match cannot_start {
                Some(why) => {
                    format!("Update command completed, but the provider cannot start: {why}")
                }
                None => {
                    "Update command completed, but T3 Code could not verify the provider version."
                        .to_owned()
                }
            };
            ("unchanged", message)
        } else if outdated {
            (
                "unchanged",
                "Update command completed, but T3 Code still detects an outdated provider version."
                    .to_owned(),
            )
        } else {
            let restart = snapshot.as_ref().is_some_and(|it| server_is_older(run, it));
            let message = if restart {
                RESTART
            } else {
                "Provider updated."
            };
            ("succeeded", message.to_owned())
        };
        self.state(run, status, &message, output);
    }

    /// Kills the installers that run and lets no other start, as upstream's
    /// server does when it stops.
    pub fn stop_installers(&self) {
        let mut installers = lock(&self.installers);
        installers.stopping = true;
        for pid in &installers.running {
            // Gone already when the installer ended by itself.
            let _ = kill_process_group(*pid, Signal::KILL);
        }
    }

    /// Runs the update with nothing on its input, showing its last line.
    async fn command(
        &self,
        run: &Run,
        temporary: &std::path::Path,
        update: &Update,
    ) -> Result<Said, String> {
        self.state(
            run,
            "running",
            &format!("Running {}", describe(update)),
            None,
        );
        // By the whole environment's `PATH`, not this process's.
        let program = which(&update.executable, &update.env)
            .unwrap_or_else(|| update.executable.clone().into());
        let mut env = update.env.clone();
        if update.lock_key == "homebrew" {
            // `brew upgrade` would refresh first and install another release
            // than the one that was checked.
            env.insert("HOMEBREW_NO_AUTO_UPDATE".into(), "1".into());
        }
        let brew_limits = std::ffi::OsString::from("HOMEBREW_CURLRC");
        // Removed when the command has ended.
        let _limits = if update.lock_key == "homebrew" && !env.contains_key(&brew_limits) {
            let limits = brew_curl_limits(temporary)
                .map_err(|_| "Could not configure Homebrew download timeouts.".to_owned())?;
            env.insert(brew_limits, limits.path().into());
            Some(limits)
        } else {
            None
        };
        let mut command = Command::new(program);
        latest::run_in(&mut command, update.folder.as_deref(), &env);
        command
            .args(&update.args)
            .env_clear()
            .envs(&env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let (mut child, mut installing) = {
            // Held while it starts, so that a stop kills it or keeps it from
            // starting.
            let mut installers = lock(&self.installers);
            if installers.stopping {
                return Err("The server is stopping.".to_owned());
            }
            let child = command.spawn().map_err(|error| {
                format!(
                    "Failed to run update command {}: {error}",
                    update.executable
                )
            })?;
            let pid = child.id().and_then(|id| i32::try_from(id).ok());
            let pid = pid.and_then(Pid::from_raw);
            installers.running.extend(pid);
            let installing = Installing {
                runner: self,
                group: latest::Group(pid),
            };
            (child, installing)
        };
        let (send, mut chunks) = mpsc::channel(64);
        if let Some(stdout) = child.stdout.take() {
            tokio::spawn(pipe(stdout, false, send.clone()));
        }
        if let Some(stderr) = child.stderr.take() {
            tokio::spawn(pipe(stderr, true, send.clone()));
        }
        drop(send);
        let mut said = Said::default();
        let mut partial = [String::new(), String::new()];
        let mut line = None;
        let mut tick = tokio::time::interval(PROGRESS_EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                chunk = chunks.recv() => {
                    let Some((error, chunk)) = chunk else { break };
                    let kept = if error { &mut said.stderr } else { &mut said.stdout };
                    let room = MOST_OUTPUT.saturating_sub(kept.len());
                    kept.extend_from_slice(&chunk[..chunk.len().min(room)]);
                    let partial = &mut partial[usize::from(error)];
                    if let Some(found) = last_line(partial, &String::from_utf8_lossy(&chunk)) {
                        line = Some(found);
                    }
                }
                _ = tick.tick() => {
                    if let Some(line) = line.take() {
                        self.state(run, "running", &line, None);
                    }
                }
            }
        }
        let status = child.wait().await.map_err(|error| error.to_string())?;
        if let Some(pid) = installing.group.0.take() {
            lock(&self.installers).running.remove(&pid);
        }
        said.code = status.code();
        Ok(said)
    }
}

fn brew_curl_limits(temporary: &std::path::Path) -> std::io::Result<tempfile::NamedTempFile> {
    let mut limits = tempfile::Builder::new()
        .prefix("t3-homebrew-curl-")
        .tempfile_in(temporary)?;
    std::io::Write::write_all(&mut limits, BREW_CURL_LIMITS.as_bytes())?;
    Ok(limits)
}

/// Whether the OpenCode server that somebody runs on this machine is another
/// release than the program (`needsOpenCodeServerRestart`).
fn server_is_older(run: &Run, snapshot: &Value) -> bool {
    let installed = snapshot["installedVersion"].as_str();
    let server = snapshot["version"].as_str();
    run.driver == "opencode" && installed.zip(server).is_some_and(|(a, b)| a != b)
}

/// Whether talia runs this provider's releases only up to some one.
fn limited(install: &Install) -> bool {
    install
        .package
        .is_some_and(|package| !runs(package, "2.0.0"))
}

async fn pipe(mut from: impl AsyncRead + Unpin, error: bool, to: mpsc::Sender<(bool, Vec<u8>)>) {
    let mut buffer = vec![0; 4096];
    while let Ok(read @ 1..) = from.read(&mut buffer).await {
        if to.send((error, buffer[..read].to_vec())).await.is_err() {
            return;
        }
    }
}

fn describe(update: &Update) -> String {
    let executable = update.executable.rsplit('/').next();
    let mut words = vec![executable.unwrap_or(&update.executable)];
    words.extend(update.args.iter().map(String::as_str));
    words.join(" ")
}

/// Without the terminal's escape sequences.
fn plain(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // Up to the letter that ends it.
            Some('[') => {
                chars.by_ref().find(|c| ('@'..='~').contains(c));
            }
            Some(']') => {
                chars.by_ref().find(|&c| c == '\u{7}');
            }
            _ => {}
        }
    }
    out
}

/// A line of output as it is shown.
fn shown(line: &str) -> Option<String> {
    // A sequence still to come.
    let cut = line.rfind('\u{1b}').is_some_and(|at| {
        let rest = &line[at + 1..];
        rest.is_empty()
            || rest
                .strip_prefix('[')
                .is_some_and(|rest| rest.bytes().all(|byte| byte.is_ascii_digit()))
    });
    if cut {
        return None;
    }
    let text = plain(line).split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return None;
    }
    if text.chars().count() <= PROGRESS_LENGTH {
        return Some(text);
    }
    let mut short: String = text.chars().take(PROGRESS_LENGTH - 1).collect();
    short.push('…');
    Some(short)
}

/// Lines as a terminal would end them, cursor-to-column-one included.
fn lines(text: &str) -> Vec<String> {
    let text = [
        "\u{1b}[G",
        "\u{1b}[1G",
        "\u{1b}[0G",
        "\u{1b}[999D",
        "\r\n",
        "\n",
    ]
    .iter()
    .fold(text.to_owned(), |text, end| text.replace(end, "\r"));
    text.split('\r').map(str::to_owned).collect()
}

/// The last line `text` has to show, keeping what has no end yet in `partial`.
fn last_line(partial: &mut String, text: &str) -> Option<String> {
    let mut parts = lines(&format!("{partial}{text}"));
    let rest = parts.pop().unwrap_or_default();
    let keep = rest.chars().count().saturating_sub(PARTIAL_LENGTH);
    *partial = rest.chars().skip(keep).collect();
    shown(partial).or_else(|| parts.iter().rev().find_map(|line| shown(line)))
}

#[derive(Default)]
struct Said {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    code: Option<i32>,
}

impl Said {
    fn output(&self) -> Option<String> {
        let texts = [&self.stderr, &self.stdout].map(|bytes| String::from_utf8_lossy(bytes));
        let texts: Vec<&str> = texts
            .iter()
            .map(|text| &**text)
            .filter(|text| !text.is_empty())
            .collect();
        let joined = texts.join("\n\n");
        let joined = joined.trim();
        (!joined.is_empty()).then(|| joined.chars().take(MOST_OUTPUT).collect())
    }

    /// The exit code and the line that best says why.
    fn failure(&self) -> String {
        let summary = match self.code {
            Some(code) if code != 0 => format!("Update command exited with code {code}"),
            _ => "Update command failed".to_owned(),
        };
        match self.reason() {
            Some(reason) => format!("{summary}: {reason}"),
            None => format!("{summary}."),
        }
    }

    fn reason(&self) -> Option<String> {
        let streams = [&self.stderr, &self.stdout].map(|bytes| {
            let lines = lines(&String::from_utf8_lossy(bytes));
            lines
                .iter()
                .filter_map(|line| shown(line))
                .collect::<Vec<_>>()
        });
        let npm = |line: &str| {
            let rest = line
                .strip_prefix("npm error")
                .or_else(|| line.strip_prefix("npm ERR!"));
            rest.map(str::to_owned)
        };
        let stderr = &streams[0];
        let code = stderr
            .iter()
            .position(|line| npm(line).is_some_and(|rest| rest.starts_with(" code E")));
        // npm names its error after the code and where it happened.
        let detail = |line: &str| {
            npm(line).is_some_and(|rest| {
                rest.is_empty()
                    || [
                        " code ",
                        " syscall ",
                        " path ",
                        " dest ",
                        " errno ",
                        " file ",
                        " A complete log of this run",
                    ]
                    .iter()
                    .any(|start| rest.starts_with(start))
            })
        };
        let after_code = code.and_then(|at| stderr[at + 1..].iter().find(|line| !detail(line)));
        // An error's name, such as `EACCES: `.
        let named = |line: &str| {
            line.match_indices(": ").any(|(at, _)| {
                let word = line[..at]
                    .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .next()
                    .unwrap_or_default();
                word.len() >= 3
                    && word.starts_with('E')
                    && word != "ERROR"
                    && word.bytes().all(|byte| byte.is_ascii_uppercase())
            })
        };
        let says = |line: &str| {
            let lower = line.to_lowercase();
            (lower.contains("error") || lower.contains("fail"))
                && !line.contains("A complete log of this run can be found")
        };
        let last = |test: &dyn Fn(&str) -> bool| {
            streams
                .iter()
                .find_map(|lines| lines.iter().rev().find(|line| test(line)))
        };
        after_code
            .or_else(|| last(&named))
            .or_else(|| last(&says))
            .or_else(|| streams.iter().find_map(|lines| lines.last()))
            .cloned()
    }
}

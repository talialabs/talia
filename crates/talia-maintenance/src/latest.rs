//! The newest release of an installation, asked of whoever installed it
//! (`resolveLatestProviderVersion`), kept for an hour.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use rustix::process::{Pid, Signal, kill_process_group};
use serde_json::Value;
use talia_acp_registry::fetch::Fetch;
use talia_claude_cli::options::Env;
use talia_prims::Clock;
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;

use crate::install::{ANTIGRAVITY, Install, Source, which};

const FOUND_FOR: i64 = 60 * 60 * 1000;
const MISSING_FOR: i64 = 60 * 1000;
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
/// Upstream does not limit npm's own questions; npm's fetch timeout does.
const REGISTRY_TIMEOUT: Duration = Duration::from_secs(120);
const FETCH_TIMEOUT: Duration = Duration::from_secs(4);
const BREW_UPDATE_TIMEOUT: Duration = Duration::from_secs(60);
const MOST_OUTPUT: u64 = 256 * 1024;

/// The processes of a command, killed unless it was waited for.
pub(crate) struct Group(pub(crate) Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            // Gone already when the command ended by itself.
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

/// Runs a command in the home folder, not wherever the server was started.
pub(crate) fn in_home(command: &mut Command, env: &Env) {
    let home = env.get(std::ffi::OsStr::new("HOME")).map(PathBuf::from);
    if let Some(home) = home.filter(|home| home.is_dir()) {
        command.current_dir(home);
    }
}

/// Runs a command in `folder`, or with none in the home folder.
pub(crate) fn run_in(command: &mut Command, folder: Option<&Path>, env: &Env) {
    match folder {
        Some(folder) => {
            command.current_dir(folder);
        }
        None => in_home(command, env),
    }
}

/// A command's answer. `None` when it failed or said too much.
pub(crate) async fn probe(
    program: PathBuf,
    args: Vec<String>,
    env: Env,
    exit_codes: &[i32],
    limit: Duration,
) -> Option<String> {
    probe_at(None, program, args, env, exit_codes, limit).await
}

async fn probe_at(
    folder: Option<PathBuf>,
    program: PathBuf,
    args: Vec<String>,
    env: Env,
    exit_codes: &[i32],
    limit: Duration,
) -> Option<String> {
    let mut command = Command::new(&program);
    run_in(&mut command, folder.as_deref(), &env);
    command
        .args(&args)
        .env_clear()
        .envs(&env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let mut child = command.spawn().ok()?;
    // A script's children hold its output and outlive it.
    let mut group = Group(
        child
            .id()
            .and_then(|id| Pid::from_raw(i32::try_from(id).ok()?)),
    );
    let answer = async {
        let mut said = Vec::new();
        let stdout = child.stdout.take()?;
        stdout
            .take(MOST_OUTPUT + 1)
            .read_to_end(&mut said)
            .await
            .ok()?;
        if said.len() as u64 > MOST_OUTPUT {
            return None;
        }
        let status = child.wait().await.ok()?;
        group.0 = None;
        exit_codes
            .contains(&status.code()?)
            .then(|| String::from_utf8_lossy(&said).into_owned())
    };
    tokio::time::timeout(limit, answer).await.ok().flatten()
}

/// [`probe`] as the detection asks: success only.
pub(crate) fn simple(
    program: PathBuf,
    args: Vec<String>,
    env: Env,
) -> BoxFuture<'static, Option<String>> {
    async move { probe(program, args, env, &[0], PROBE_TIMEOUT).await }.boxed()
}

/// [`simple`] run in `folder`, as mise and Vite+ are asked.
pub(crate) fn in_folder(
    folder: PathBuf,
) -> impl Fn(PathBuf, Vec<String>, Env) -> BoxFuture<'static, Option<String>> + Send + Sync {
    move |program, args, env| {
        let folder = Some(folder.clone());
        async move { probe_at(folder, program, args, env, &[0], PROBE_TIMEOUT).await }.boxed()
    }
}

fn words(args: &[&str]) -> Vec<String> {
    args.iter().map(|&arg| arg.to_owned()).collect()
}

fn version(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn json(text: &str) -> Option<Value> {
    serde_json::from_str(text).ok()
}

/// What `npm`/`pnpm outdated` names as the newest of `package`; `Err` when it
/// could not tell.
fn outdated(text: Option<String>, package: &str) -> Result<Option<String>, ()> {
    let entries = text.as_deref().and_then(json).ok_or(())?;
    let entries = entries.as_object().ok_or(())?;
    // npm prints an unreachable registry as `{"error": …}`.
    if entries.contains_key("error") {
        return Err(());
    }
    let entry = entries.get(package);
    let entry = entry.and_then(|entry| match entry {
        Value::Array(entries) => entries.first(),
        entry => Some(entry),
    });
    Ok(entry.and_then(|entry| version(&entry["latest"])))
}

async fn npm_global(npm: &Path, prefix: &str, package: &str, env: &Env) -> Option<String> {
    let args = words(&["outdated", "-g", "--prefix", prefix, "--json", package]);
    let said = probe(npm.to_owned(), args, env.clone(), &[0, 1], REGISTRY_TIMEOUT).await;
    if let Some(latest) = outdated(said, package).ok()? {
        return Some(latest);
    }
    // Nothing outdated: what is installed is the newest npm would take.
    let args = words(&[
        "ls", "-g", "--prefix", prefix, "--depth", "0", "--json", package,
    ]);
    let listed = probe(npm.to_owned(), args, env.clone(), &[0, 1], PROBE_TIMEOUT).await?;
    version(&json(&listed)?["dependencies"][package]["version"])
}

async fn pnpm_global(pnpm: &Path, package: &str, env: &Env) -> Option<String> {
    let args = words(&[
        "outdated",
        "-g",
        "--reporter=silent",
        "--format",
        "json",
        package,
    ]);
    let said = probe(pnpm.to_owned(), args, env.clone(), &[0, 1], PROBE_TIMEOUT).await;
    if let Some(latest) = outdated(said, package).ok()? {
        return Some(latest);
    }
    let args = words(&[
        "ls",
        "-g",
        "--reporter=silent",
        "--depth",
        "0",
        "--json",
        package,
    ]);
    let listed = probe(pnpm.to_owned(), args, env.clone(), &[0], PROBE_TIMEOUT).await?;
    version(&json(&listed)?[0]["dependencies"][package]["version"])
}

async fn bun_global(bun: &Path, package: &str, env: &Env) -> Option<String> {
    let mut env = env.clone();
    // With colour it draws boxes and splits versions.
    env.insert("FORCE_COLOR".into(), "0".into());
    let args = words(&["outdated", "-g", package]);
    let said = probe(bun.to_owned(), args, env, &[0], PROBE_TIMEOUT).await?;
    said.lines().find_map(|line| {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        let latest = (cells.len() == 6 && cells[1] == package).then(|| cells[4])?;
        let latest = latest.strip_suffix(" *").unwrap_or(latest);
        (!latest.is_empty()).then(|| latest.to_owned())
    })
}

async fn brew_info(brew: &Path, name: &str, cask: bool, env: &Env) -> Option<String> {
    let args = words(&["info", "--json=v2", name]);
    let info = json(&probe(brew.to_owned(), args, env.clone(), &[0], PROBE_TIMEOUT).await?)?;
    let raw = if cask {
        info["casks"][0]["version"]
            .as_str()?
            .split(',')
            .next()?
            .to_owned()
    } else {
        info["formulae"][0]["versions"]["stable"]
            .as_str()?
            .to_owned()
    };
    version(&Value::String(raw)).filter(|version| version != "latest")
}

/// `1.2.3` and nothing else.
fn three_numbers(text: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    text.split('.').count() == 3 && text.split('.').all(number)
}

/// The server's own download of an agent, and its vendor's channel. `driver`
/// says whose.
#[async_trait]
pub trait Downloads: Send + Sync {
    /// The release that is installed and the one an install would bring.
    async fn releases(&self, driver: &str) -> (Option<String>, Option<String>);
    /// The newest release the channel names.
    async fn channel_release(&self, driver: &str) -> Option<String>;
    /// Installs the newest release, telling each step.
    async fn install(
        &self,
        driver: &str,
        told: &(dyn Fn(String) + Send + Sync),
    ) -> Result<(), String>;
}

#[derive(Default)]
struct Kept {
    entries: HashMap<String, (i64, Option<String>)>,
    /// The last answer there was, past an outage.
    known: HashMap<String, String>,
}

pub struct Latest {
    fetch: Arc<dyn Fetch>,
    clock: Arc<dyn Clock>,
    kept: Mutex<Kept>,
    downloads: OnceLock<Arc<dyn Downloads>>,
    /// One `brew update` at a time.
    brew: tokio::sync::Mutex<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn installer_key(install: &Install) -> String {
    match &install.source {
        Source::Releases { url }
        | Source::CodexChannel { url }
        | Source::Fx { url }
        | Source::Muse { url } => url.clone(),
        Source::Antigravity => "antigravity-cli-manifest".to_owned(),
        // Their answers depend on the configuration the environment names.
        Source::Mise { mise, tool, folder } => format!(
            "mise\0{}\0{tool}\0{}\0{:?}",
            mise.display(),
            folder.display(),
            install.env
        ),
        Source::VitePlus { folder } => format!(
            "vite-plus-global\0{}\0{}\0{:?}",
            install.package.unwrap_or_default(),
            folder.display(),
            install.env
        ),
        _ => {
            let update = install.update();
            let mut key = vec![];
            key.extend(update.map(|update| update.lock_key.as_str()));
            key.extend(update.map(|update| update.executable.as_str()));
            key.extend(update.into_iter().flat_map(|u| &u.args).map(String::as_str));
            key.join("\0")
        }
    }
}

impl Latest {
    pub(crate) fn downloads_from(&self, downloads: Arc<dyn Downloads>) {
        let _ = self.downloads.set(downloads);
    }

    /// The server's own downloads, once set.
    pub(crate) fn downloads(&self) -> Option<Arc<dyn Downloads>> {
        self.downloads.get().cloned()
    }

    pub fn new(fetch: Arc<dyn Fetch>, clock: Arc<dyn Clock>) -> Self {
        Self {
            fetch,
            clock,
            kept: Mutex::default(),
            downloads: OnceLock::new(),
            brew: tokio::sync::Mutex::default(),
        }
    }

    async fn text(&self, url: &str) -> Option<String> {
        let read = async {
            let mut body = self.fetch.get(url).await.ok()?;
            let mut said = Vec::new();
            while let Some(chunk) = body.chunk().await.ok()? {
                said.extend(chunk);
                if said.len() as u64 > MOST_OUTPUT {
                    return None;
                }
            }
            String::from_utf8(said).ok()
        };
        tokio::time::timeout(FETCH_TIMEOUT, read)
            .await
            .ok()
            .flatten()
    }

    /// What the npm registry says, asked through `npm` where there is one: it
    /// owns the registry, its credentials and proxies.
    async fn registry(&self, package: &str, env: &Env) -> Option<String> {
        if let Some(npm) = which("npm", env) {
            let latest = format!("{package}@latest");
            let args = words(&["view", "--global", "--json", &latest, "version"]);
            let said = probe(npm, args, env.clone(), &[0], REGISTRY_TIMEOUT).await?;
            let said = json(said.trim())?;
            return version(&said).or_else(|| version(&said[0]));
        }
        let name = package.replace('@', "%40").replace('/', "%2F");
        let url = format!("https://registry.npmjs.org/{name}/latest");
        version(&json(&self.text(&url).await?)?["version"])
    }

    async fn installer(&self, install: &Install) -> Option<String> {
        let (env, package) = (&install.env, install.package.unwrap_or_default());
        match &install.source {
            Source::Registry | Source::Unasked => None,
            Source::Mise { mise, tool, folder } => {
                let args = words(&["latest", tool]);
                let said = in_folder(folder.clone())(mise.clone(), args, env.clone()).await?;
                let said = said.trim();
                let plain = !said.is_empty() && !said.contains(char::is_whitespace);
                plain.then(|| said.to_owned())
            }
            Source::VitePlus { folder } => {
                let there = in_folder(folder.clone());
                crate::managers::vite_plus_latest(package, env, &there).await
            }
            Source::Antigravity => match self.downloads.get() {
                Some(downloads) => downloads.channel_release(ANTIGRAVITY).await,
                None => None,
            },
            Source::Fx { url } => {
                let said = self.text(url).await?;
                let said = said.trim();
                let said = said.strip_prefix('v').unwrap_or(said);
                three_numbers(said).then(|| said.to_owned())
            }
            Source::NpmGlobal { npm, prefix } => npm_global(npm, prefix, package, env).await,
            Source::Pnpm { pnpm } => pnpm_global(pnpm, package, env).await,
            Source::Bun { bun } => bun_global(bun, package, env).await,
            Source::Brew { brew, name, cask } => {
                self.brew_update(brew, env).await;
                brew_info(brew, name, *cask, env).await
            }
            Source::CodexChannel { url } => {
                let release = json(&self.text(url).await?)?;
                let number = release["tag_name"].as_str()?.strip_prefix("rust-v")?;
                three_numbers(number).then(|| number.to_owned())
            }
            Source::Muse { url } => {
                let channel = json(&self.text(url).await?)?;
                let release = channel["version"].as_str()?;
                crate::muse::is_release(release).then(|| release.to_owned())
            }
            Source::Releases { url } => {
                let said = self.text(url).await?;
                let said = said.trim();
                three_numbers(said).then(|| said.to_owned())
            }
        }
    }

    /// `brew info` reads what only `brew update` brings up to date, as `brew
    /// upgrade` does first (`refreshLatestVersionSource`): at most once a
    /// minute, and not where the user turned that off.
    async fn brew_update(&self, brew: &Path, env: &Env) {
        let key = format!("homebrew-update\0{}", brew.display());
        let _one = self.brew.lock().await;
        if self.cached(&key).is_some() {
            return;
        }
        // `brew` says it itself, since its `brew.env` can set it too.
        let ask =
            |args: &[&str], limit| probe(brew.to_owned(), words(args), env.clone(), &[0], limit);
        let config = ask(&["config"], PROBE_TIMEOUT).await;
        if config.is_some_and(|it| !it.contains("HOMEBREW_NO_AUTO_UPDATE: set")) {
            ask(&["update", "--auto-update"], BREW_UPDATE_TIMEOUT).await;
        }
        self.keep(&key, None);
    }

    fn cached(&self, key: &str) -> Option<Option<String>> {
        let (expires, version) = lock(&self.kept).entries.get(key)?.clone();
        (expires > self.clock.now_millis()).then_some(version)
    }

    fn keep(&self, key: &str, version: Option<String>) {
        let kept_for = if version.is_some() {
            FOUND_FOR
        } else {
            MISSING_FOR
        };
        let expires = self.clock.now_millis() + kept_for;
        let mut kept = lock(&self.kept);
        if let Some(version) = &version {
            kept.known.insert(key.to_owned(), version.clone());
        }
        kept.entries.insert(key.to_owned(), (expires, version));
    }

    /// For a Homebrew installation, what `brew upgrade` would install, and no
    /// `brew update` of talia's own until the guard is dropped. Nothing that
    /// asks [`Self::of`] may run while it is held.
    pub(crate) async fn held_brew(
        &self,
        install: &Install,
    ) -> Option<(tokio::sync::MutexGuard<'_, ()>, Option<String>)> {
        let Source::Brew { brew, name, cask } = &install.source else {
            return None;
        };
        let held = self.brew.lock().await;
        Some((held, brew_info(brew, name, *cask, &install.env).await))
    }

    /// The newest release. With `fresh`, what was kept is not taken, not even
    /// past an outage.
    pub(crate) async fn of(&self, install: &Install, fresh: bool) -> Option<String> {
        let falls_back = matches!(
            install.source,
            Source::Registry | Source::Pnpm { .. } | Source::Bun { .. } | Source::VitePlus { .. }
        );
        let installer = installer_key(install);
        if !matches!(install.source, Source::Registry) {
            let found = match self.cached(&installer).filter(|_| !fresh) {
                Some(found) => found,
                None => {
                    let found = self.installer(install).await;
                    self.keep(&installer, found.clone());
                    found
                }
            };
            if found.is_some() {
                return found;
            }
            if !falls_back {
                let known = lock(&self.kept).known.get(&installer).cloned();
                return known.filter(|_| !fresh);
            }
        }
        let package = install.package?;
        let found = match self.cached(package).filter(|_| !fresh) {
            Some(found) => found,
            None => {
                let found = self.registry(package, &install.env).await;
                self.keep(package, found.clone());
                found
            }
        };
        found.or_else(|| {
            let kept = lock(&self.kept);
            let known = kept
                .known
                .get(&installer)
                .or_else(|| kept.known.get(package));
            known.cloned().filter(|_| !fresh)
        })
    }
}

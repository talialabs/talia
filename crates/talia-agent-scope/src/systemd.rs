//! Asks the user's systemd. What stops, kills or resets something is in
//! [`crate::end`].

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use talia_prims::{Clock, timeout};
use tokio::process::Command;

use crate::names;

pub type Env = BTreeMap<OsString, OsString>;

/// What one question may take.
const LIMIT: Duration = Duration::from_secs(5);

fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|it| it.is_file() && it.permissions().mode() & 0o111 != 0)
}

/// `resolveCommandPath`: the program on the `PATH` of `env`, and nowhere else.
/// A path is itself.
pub(crate) fn find(program: &str, env: &Env) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return is_program(&path).then_some(path);
    }
    let path = env.get(OsStr::new("PATH")).filter(|it| !it.is_empty())?;
    std::env::split_paths(path)
        .map(|folder| folder.join(program))
        .map(|found| match found.parent() {
            Some(folder) if !folder.as_os_str().is_empty() => found,
            _ => Path::new(".").join(found),
        })
        .find(|found| is_program(found))
}

/// systemd-run does not look in the folder of its caller. `..` stays as it is
/// written: the folder before it may be a link.
pub(crate) fn anchored(path: &Path) -> Option<String> {
    let whole = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    whole.to_str().map(str::to_owned)
}

/// The two programs, looked up once.
pub(crate) struct Programs {
    pub systemd_run: String,
    pub systemctl: String,
    env: Env,
    clock: Arc<dyn Clock>,
}

pub(crate) struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Programs {
    pub fn find(env: &Env, clock: Arc<dyn Clock>) -> Option<Self> {
        let find = |name| anchored(&find(name, env)?);
        Some(Self {
            systemd_run: find("systemd-run")?,
            systemctl: find("systemctl")?,
            env: env.clone(),
            clock,
        })
    }

    /// None if the program did not start or did not end in time.
    pub async fn call(&self, program: &str, args: &[&str], limit: Duration) -> Option<Output> {
        let run = Command::new(program)
            .args(args)
            .env_clear()
            .envs(&self.env)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Ctrl+C is for the server, which may still need the answer.
            .process_group(0)
            .kill_on_drop(true)
            .output();
        let output = timeout(&*self.clock, limit, run).await?.ok()?;
        Some(Output {
            ok: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }

    /// `systemctl show`, as far as it was answered at all.
    pub async fn show(&self, unit: &str, properties: &str) -> Option<HashMap<String, String>> {
        let properties = format!("--property={properties}");
        let args = ["--user", "show", unit, &properties];
        let shown = self.call(&self.systemctl, &args, LIMIT).await?;
        shown.ok.then(|| key_values(&shown.stdout))
    }

    /// Whether systemd makes a scope with these options just now.
    pub async fn makes_scopes(&self, slice: &str, unit: &str, options: &[String]) -> bool {
        let slice = format!("--slice={slice}");
        let description = format!("--description={}", names::description(unit));
        let unit = format!("--unit={unit}");
        let mut args = vec!["--user", "--scope", "--quiet", "--collect"];
        args.extend([&*slice, &unit, &description]);
        args.extend(options.iter().map(String::as_str));
        args.extend(["--", "true"]);
        let made = self.call(&self.systemd_run, &args, LIMIT).await;
        made.is_some_and(|made| made.ok)
    }

    /// Whether the limits of the slice were set.
    pub async fn set_properties(&self, slice: &str, properties: &[&str]) -> bool {
        let mut args = vec!["--user", "set-property", "--runtime", slice];
        args.extend(properties);
        let set = self.call(&self.systemctl, &args, LIMIT).await;
        if set.as_ref().is_some_and(|set| set.ok) {
            return true;
        }
        let stderr = set.map(|set| set.stderr).unwrap_or_default();
        tracing::warn!(
            slice,
            ?properties,
            stderr,
            "Could not limit what agents use"
        );
        false
    }
}

fn key_values(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.trim().to_owned()))
        .collect()
}

/// The kernel's files about the processes of a unit.
#[derive(Clone)]
pub(crate) struct ControlGroups(pub PathBuf);

impl ControlGroups {
    /// The folder of a group that systemd names. None for the root of them all
    /// and for a path that leaves it.
    pub fn folder(&self, group: &str) -> Option<PathBuf> {
        let inside = Path::new(group.strip_prefix('/')?);
        let plain = |part| matches!(part, Component::Normal(_));
        let fine = !inside.as_os_str().is_empty() && inside.components().all(plain);
        fine.then(|| self.0.join(inside))
    }

    /// `key 12` in one of the files of a group (`parseCgroupCounter`).
    pub async fn counter(&self, group: &str, file: &str, key: &str) -> Option<u64> {
        let text = tokio::fs::read_to_string(self.folder(group)?.join(file));
        let text = text.await.ok()?;
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(' ')?.parse().ok())
    }
}

#[derive(Debug, Default)]
pub(crate) struct ScopeState {
    pub load_state: String,
    pub active_state: String,
    pub result: String,
    pub oom_policy: String,
    pub oom_kills: Option<u64>,
    pub populated: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    OomKilled,
    Gone,
    Running,
    /// The pipes of an agent can close before systemd has written down why it
    /// ended.
    Stopping,
}

impl ScopeState {
    /// `classifyScope`
    pub fn status(&self) -> Status {
        if self.result == "oom-kill" {
            Status::OomKilled
        } else if self.load_state != "loaded"
            || matches!(&*self.active_state, "inactive" | "failed")
        {
            Status::Gone
        } else if self.active_state == "deactivating"
            || self.oom_kills.unwrap_or(0) > 0
            || self.populated == Some(false)
        {
            Status::Stopping
        } else {
            Status::Running
        }
    }

    /// None when systemd did not answer.
    pub async fn read(programs: &Programs, groups: &ControlGroups, unit: &str) -> Option<Self> {
        let properties = "LoadState,ActiveState,Result,OOMPolicy,ControlGroup";
        let mut values = programs.show(unit, properties).await?;
        let mut value = |name: &str| values.remove(name).unwrap_or_default();
        let group = value("ControlGroup");
        let populated = groups.counter(&group, "cgroup.events", "populated").await;
        Some(Self {
            load_state: value("LoadState"),
            active_state: value("ActiveState"),
            result: value("Result"),
            oom_policy: value("OOMPolicy"),
            oom_kills: groups.counter(&group, "memory.events", "oom_kill").await,
            populated: populated.map(|it| it == 1),
        })
    }
}

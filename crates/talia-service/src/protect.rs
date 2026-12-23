//! `talia service protect`: the server keeps its memory when agents fill the
//! machine's. Upstream: `cloud/serviceProtection.ts`.
//!
//! The kernel keeps memory for a group only if every group above it keeps some
//! too, and only root can say that of the user's slice and manager. So this is
//! the one place that uses `sudo`: for a script that is shown before, and that
//! adds files of talia's own name, which `--undo` removes.

use std::path::{Path, PathBuf};

use crate::manager::{Manager, SHORT, run};
use crate::systemd::Systemd;
use crate::unit::{ENVIRONMENT_FILE, UNIT};
use crate::{Answer, Around, Install, Refused, Service, server};

const DROP_IN: &str = "90-talia-protect.conf";
const REMOTE_ACCESS: [&str; 3] = ["tailscaled.service", "ssh.service", "sshd.service"];
/// For `app.slice` (the server's 1536M) and `init.scope` (the manager's 256M).
const CHAIN_LOW: &str = "MemoryLow=2G";
/// Nearly the lowest, but the kernel can still end it when nothing else is left.
const OOM_SCORE: &str = "OOMScoreAdjust=-900";
/// What makes the server start its agents in groups of their own. In its own
/// group they would be kept as it is, and take its score.
/// What turns the groups of the agents off with any value but `1`
/// (`talia-agent-scope`'s `SWITCH`).
const SCOPES: &str = "TALIA_AGENT_SCOPES";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Protect {
    pub undo: bool,
    /// Yes to every question.
    pub yes: bool,
}

/// A file that adds settings to a unit of somebody else.
#[derive(Clone, Debug)]
struct DropIn {
    path: PathBuf,
    contents: String,
    /// Of the whole machine: stays while another user is protected.
    shared: bool,
}

struct Plan {
    /// Where the machine's own units are.
    units: PathBuf,
    proc: PathBuf,
    /// Written through `sudo`.
    system: Vec<DropIn>,
    /// Written before the manager's own score goes down, because it gives its
    /// services that score plus 100 where nothing is said.
    defaults: DropIn,
    user: Vec<DropIn>,
    /// Units of the machine whose process gets its score at once.
    scored: Vec<String>,
}

fn drop_in(folder: &Path, unit: &str, section: &str, settings: &[&str]) -> DropIn {
    DropIn {
        path: folder.join(format!("{unit}.d")).join(DROP_IN),
        contents: format!("[{section}]\n{}\n", settings.join("\n")),
        shared: false,
    }
}

/// sshd gives itself -1000, and every session the score that it was started
/// with. With upstream's -900 the kernel would spare what somebody builds over
/// SSH, and until then sshd itself would be worse off than before.
fn is_ssh(unit: &str) -> bool {
    unit.starts_with("ssh")
}

fn plan(root: &Path, uid: u32, user_units: &Path, remote: &[String]) -> Plan {
    let units = root.join("etc/systemd/system");
    let system = |unit: &str, section, settings: &[&str]| drop_in(&units, unit, section, settings);
    let shared = |unit: &str, section, settings: &[&str]| DropIn {
        shared: true,
        ..drop_in(&units, unit, section, settings)
    };
    let user =
        |unit: &str, section, settings: &[&str]| drop_in(user_units, unit, section, settings);
    let manager = format!("user@{uid}.service");
    let mut all = vec![
        shared("user.slice", "Slice", &[CHAIN_LOW]),
        system(&format!("user-{uid}.slice"), "Slice", &[CHAIN_LOW]),
        system(&manager, "Service", &[CHAIN_LOW, OOM_SCORE]),
    ];
    if !remote.is_empty() {
        all.push(shared("system.slice", "Slice", &["MemoryLow=512M"]));
    }
    for unit in remote {
        let settings: &[&str] = match is_ssh(unit) {
            true => &["MemoryLow=256M"],
            false => &["MemoryLow=256M", OOM_SCORE],
        };
        all.push(shared(unit, "Service", settings));
    }
    let config = user_units.parent().unwrap_or(user_units);
    Plan {
        system: all,
        defaults: DropIn {
            path: config.join("user.conf.d").join(DROP_IN),
            contents: "[Manager]\nDefaultOOMScoreAdjust=200\n".to_owned(),
            shared: false,
        },
        user: vec![
            user("app.slice", "Slice", &["MemoryLow=1536M"]),
            user("init.scope", "Scope", &["MemoryLow=256M"]),
            // Upstream's unit has all but the score by itself. talia's has not,
            // because its agents can be in the same group.
            user(
                UNIT,
                "Service",
                &[
                    OOM_SCORE,
                    "MemoryLow=1536M",
                    "CPUWeight=1000",
                    "IOWeight=1000",
                ],
            ),
        ],
        scored: std::iter::once(manager)
            .chain(remote.iter().filter(|unit| !is_ssh(unit)).cloned())
            .collect(),
        units,
        proc: root.join("proc"),
    }
}

pub(crate) fn quoted(path: impl AsRef<Path>) -> String {
    let path = path.as_ref().display().to_string();
    format!("'{}'", path.replace('\'', "'\\''"))
}

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(path)
}

/// What root does: upstream's `renderPrivilegedScript`.
fn script(plan: &Plan, undo: bool) -> String {
    // A root whose files only root can read would hide them from `--undo`.
    let mut lines = vec!["set -e".to_owned(), "umask 022".to_owned()];
    let remove = |one: &DropIn, indent: &str| {
        [
            format!("{indent}rm -f {}", quoted(&one.path)),
            format!(
                "{indent}rmdir {} 2>/dev/null || true",
                quoted(folder(&one.path))
            ),
        ]
    };
    if undo {
        let (shared, own): (Vec<_>, Vec<_>) = plan.system.iter().partition(|one| one.shared);
        lines.extend(own.into_iter().flat_map(|one| remove(one, "")));
        if !shared.is_empty() {
            let others = format!("{}/user@*.service.d/{DROP_IN}", quoted(&plan.units));
            lines.push(format!("set -- {others}"));
            lines.push("if [ ! -e \"$1\" ]; then".to_owned());
            lines.extend(shared.into_iter().flat_map(|one| remove(one, "  ")));
            lines.push("fi".to_owned());
        }
    } else {
        for one in &plan.system {
            lines.push(format!("mkdir -p {}", quoted(folder(&one.path))));
            lines.push(format!("cat >{} <<'TALIA_PROTECT'", quoted(&one.path)));
            lines.push(one.contents.trim_end().to_owned());
            lines.push("TALIA_PROTECT".to_owned());
        }
    }
    let units: Vec<String> = plan.scored.iter().map(quoted).collect();
    lines.push("systemctl daemon-reload".to_owned());
    // The setting is taken when a process starts: this is for those that run.
    lines.push(format!("for unit in {}; do", units.join(" ")));
    lines.push("  pid=$(systemctl show --property=MainPID --value \"$unit\")".to_owned());
    lines.push("  if [ \"${pid:-0}\" -gt 0 ]; then".to_owned());
    lines.push(format!(
        "    systemctl show --property=OOMScoreAdjust --value \"$unit\" \
         >\"{}/$pid/oom_score_adj\" || true",
        plan.proc.display()
    ));
    lines.extend(["  fi", "done", ""].map(str::to_owned));
    lines.join("\n")
}

fn could_not(what: &str, path: &Path, error: &std::io::Error) -> Refused {
    Refused(format!("Could not {what} {}: {error}", path.display()))
}

fn write(all: &[DropIn]) -> Result<(), Refused> {
    all.iter().try_for_each(|one| {
        std::fs::create_dir_all(folder(&one.path))
            .and_then(|()| std::fs::write(&one.path, &one.contents))
            .map_err(|error| could_not("write", &one.path, &error))
    })
}

fn remove(all: &[DropIn]) -> Result<(), Refused> {
    all.iter()
        .try_for_each(|one| match std::fs::remove_file(&one.path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                Err(could_not("remove", &one.path, &error))
            }
            _ => {
                // Stays when something else is in it.
                let _ = std::fs::remove_dir(folder(&one.path));
                Ok(())
            }
        })
}

/// Runs `script` as root. `sudo` asks for the password in this terminal.
async fn as_root(around: &Around, script: &str) -> Result<(), Refused> {
    let mut command = tokio::process::Command::new("sudo");
    command.args(["/bin/sh", "-c", script]);
    if let Some(path) = &around.path {
        command.env("PATH", path);
    }
    match command.status().await {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(Refused(format!(
            "The settings of the machine could not be changed: sudo ended with {}.",
            status.code().unwrap_or(-1)
        ))),
        Err(error) => Err(Refused(format!("Could not run sudo: {error}"))),
    }
}

fn read(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.trim().to_owned()
}

/// Whether the kernel can keep memory for a group at all. Raspberry Pi OS
/// switches that off.
fn has_memory_controller(root: &Path) -> bool {
    std::fs::read_to_string(root.join("sys/fs/cgroup/cgroup.controllers")).map_or(true, |all| {
        all.split_whitespace().any(|one| one == "memory")
    })
}

const NO_CONTROLLER: &str = "the kernel's memory cgroup controller is disabled. Add \
                             `cgroup_enable=memory` to the kernel command line and reboot.";

/// The first group from the top that keeps no memory for what is in it.
fn unprotected<'a>(root: &Path, group: &'a str) -> Option<&'a str> {
    let mut path = root.join("sys/fs/cgroup");
    group
        .split('/')
        .filter(|part| !part.is_empty())
        .find(|part| {
            path.push(part);
            ["memory.low", "memory.min"]
                .iter()
                .all(|file| ["", "0"].contains(&read(&path.join(file)).as_str()))
        })
}

/// Whether the server with this process was to start its agents in groups of
/// their own, which it is unless its environment says otherwise.
fn wants_scopes(root: &Path, pid: u32) -> bool {
    std::fs::read(root.join(format!("proc/{pid}/environ"))).is_ok_and(|all| {
        all.split(|byte| *byte == 0)
            .find_map(|one| one.strip_prefix(SCOPES.as_bytes())?.strip_prefix(b"="))
            .is_none_or(|value| value == b"1")
    })
}

/// What of talia's programs is in groups of its own.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scoped {
    Nothing,
    /// The agents, but not the terminals and the browser of the preview: an
    /// older server, which runs until it is started again.
    Agents,
    All,
}

/// Whether it does so: systemd can have refused it. `talia-agent-scope` leaves
/// a file with the process id and its start when it works.
fn scoped(root: &Path, options: &Install, pid: u32) -> Scoped {
    let on = read(&options.base_dir.join("userdata/agent-scopes/on"));
    let stat = read(&root.join(format!("proc/{pid}/stat")));
    // The name before the bracket can hold anything.
    let start = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
    let start = start.split_whitespace().nth(19).unwrap_or_default();
    let words: Vec<&str> = on.split_whitespace().collect();
    let is_its = words.len() > 1 && words[0] == pid.to_string() && words[1] == start;
    match &words[..] {
        _ if !wants_scopes(root, pid) || !is_its => Scoped::Nothing,
        [_, _] => Scoped::All,
        _ => Scoped::Agents,
    }
}

impl Service<'_> {
    /// Those that are installed of what reaches the machine from elsewhere, each
    /// by the name that is not an alias. None: the machine's systemd does not answer.
    async fn remote_access(&self) -> Option<Vec<String>> {
        let mut ask = vec!["show", "--property=Id,LoadState"];
        ask.extend(REMOTE_ACCESS);
        let ran = run(self.around, "systemctl", &ask, SHORT).await.ok()??;
        let mut all: Vec<String> = Vec::new();
        for block in ran.ok.then_some(ran.said)?.split("\n\n") {
            let has = |line: &str| block.lines().any(|one| one == line);
            let id = block.lines().find_map(|line| line.strip_prefix("Id="));
            if let Some(id) = id
                && has("LoadState=loaded")
                && REMOTE_ACCESS.contains(&id)
                && !all.iter().any(|one| one == id)
            {
                all.push(id.to_owned());
            }
        }
        Some(all)
    }

    fn lines(all: &[DropIn]) -> String {
        let line = |one: &DropIn| {
            let settings: Vec<&str> = one.contents.lines().skip(1).collect();
            format!("\n  {}: {}", one.path.display(), settings.join(" "))
        };
        all.iter().map(line).collect()
    }

    /// Whether to go on. Without a terminal only `--yes` says so.
    fn agreed(&self, protect: Protect, question: &str) -> Result<bool, Refused> {
        if protect.yes {
            return Ok(true);
        }
        match (self.around.ask)(question, false) {
            Answer::Said(yes) => Ok(yes),
            Answer::Left => Ok(false),
            Answer::Nobody => Err(Refused(
                "This asks before it changes the machine, and there is no terminal to ask in. \
                 With --yes it does not ask. Nothing was changed."
                    .to_owned(),
            )),
        }
    }

    pub(crate) async fn protect(&self, protect: Protect) -> Result<String, Refused> {
        let unsupported = || Refused("Service protection needs Linux with systemd.".to_owned());
        let Manager::Systemd(systemd) = &self.manager else {
            return Err(unsupported());
        };
        if self.around.uid == 0 {
            return Err(Refused(
                "Run this as the user that runs talia. It asks for sudo when it needs root."
                    .to_owned(),
            ));
        }
        if protect.undo {
            self.refuse_other_home()?;
            return self.unprotect(protect, systemd).await;
        }
        let root = &self.around.root;
        let options = self.installed()?.ok_or_else(|| self.not_installed())?;
        let state = self.manager.state().await?;
        let Some(pid) = state.pid else {
            return Err(Refused(format!(
                "talia does not run as a service just now. `{}` starts it.",
                self.command("service restart")
            )));
        };
        let scoped = scoped(root, &options, pid);
        if scoped == Scoped::Agents {
            return Err(Refused(format!(
                "The talia that runs starts its agents in groups of their own, but not its \
                 terminals and the browser of the preview, so what protects the server would \
                 protect them as well. It is an older version: `{}` starts the installed one. \
                 Then this again.",
                self.command("service restart")
            )));
        }
        if wants_scopes(root, pid) && scoped == Scoped::Nothing {
            return Err(Refused(format!(
                "talia could not start its agents in groups of their own, so what protects the \
                 server would protect them as well. {} says why, at \"Agent scopes are off\" \
                 (where it does not, the server that runs is an older version). Then `{}`, and \
                 this again.",
                server::log_file(&options.base_dir).display(),
                self.command("service restart")
            )));
        }
        if !wants_scopes(root, pid) {
            return Err(Refused(format!(
                "The agents of this talia are in one group with the server, so what protects the \
                 server would protect them as well: {SCOPES} turns their own groups off. Put this \
                 line at the end of {}, run `{}`, and then this again:\n\n    {SCOPES}=1\n",
                options.base_dir.join(ENVIRONMENT_FILE).display(),
                self.command("service restart")
            )));
        }
        let remote = self.remote_access().await.ok_or_else(unsupported)?;
        let undo = self.command("service protect --undo");
        (self.around.progress)(&format!(
            "Keeps talia running when agents fill this machine's memory:\n  - keeps memory for \
             the server, so that the kernel takes it from agents first\n  - lets the kernel end \
             agents before the server when there is none left\nIt adds files with settings for \
             systemd and changes nothing else. `{undo}` removes them."
        ));
        let names: Vec<&str> = remote
            .iter()
            .map(|unit| unit.trim_end_matches(".service"))
            .collect();
        let question = format!(
            "Also protect {}, so that you can still reach this machine then?",
            names.join(" and ")
        );
        let remote = match remote.is_empty() || self.agreed(protect, &question)? {
            true => remote,
            false => Vec::new(),
        };
        let unit = self.manager.unit();
        let plan = plan(root, self.around.uid, folder(&unit), &remote);
        let mut own = vec![plan.defaults.clone()];
        own.extend(plan.user.iter().cloned());
        (self.around.progress)(&format!(
            "Files it writes, as root with sudo:{}\nAs you:{}",
            Self::lines(&plan.system),
            Self::lines(&own)
        ));
        let has_memory = has_memory_controller(root);
        if !has_memory {
            (self.around.progress)(&format!(
                "Only the order in which programs are ended can change: {NO_CONTROLLER}"
            ));
        }
        if !self.agreed(protect, "Write them?")? {
            return Ok("Nothing was changed.\n".to_owned());
        }
        let had_defaults = plan.defaults.path.exists();
        write(std::slice::from_ref(&plan.defaults))?;
        if let Err(refused) = as_root(self.around, &script(&plan, false)).await {
            // A manager with a low score needs them: part of it can be done.
            let manager = format!("user@{}.service.d", self.around.uid);
            if !had_defaults && !plan.units.join(manager).join(DROP_IN).exists() {
                let _ = remove(std::slice::from_ref(&plan.defaults));
            }
            return Err(refused);
        }
        write(&plan.user)?;
        systemd.reload().await?;
        let restart = self.command("service restart");
        Ok(match has_memory {
            true => format!(
                "talia is protected. Its memory is kept from now on; that agents are ended before \
                 it holds after `{restart}`. To undo it: `{undo}`\n"
            ),
            false => format!(
                "Agents are ended before talia after `{restart}`. Its memory is kept once the \
                 kernel can do that. To undo it: `{undo}`\n"
            ),
        })
    }

    async fn unprotect(&self, protect: Protect, systemd: &Systemd<'_>) -> Result<String, Refused> {
        let unit = self.manager.unit();
        let all = REMOTE_ACCESS.map(str::to_owned);
        let mut plan = plan(&self.around.root, self.around.uid, folder(&unit), &all);
        // What had no score of ours is not touched.
        // The manager always is: an undo that ended half way can have removed its
        // file, and once the defaults are gone what it starts has its score.
        let manager = format!("user@{}.service", self.around.uid);
        let there = |unit: &String| {
            let folder = plan.units.join(format!("{unit}.d"));
            *unit == manager || folder.join(DROP_IN).exists()
        };
        plan.scored.retain(there);
        plan.system.retain(|one| one.path.exists());
        plan.user.retain(|one| one.path.exists());
        let has_defaults = plan.defaults.path.exists();
        let nothing = plan.user.is_empty() && !has_defaults;
        if nothing && plan.system.iter().all(|one| one.shared) {
            // Another user's, or nobody's.
            let of_a_user = |entry: std::fs::DirEntry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                name.starts_with("user@")
                    && name.ends_with(".service.d")
                    && entry.path().join(DROP_IN).exists()
            };
            let mut entries = std::fs::read_dir(&plan.units).into_iter().flatten();
            if plan.system.is_empty() || entries.any(|entry| entry.is_ok_and(of_a_user)) {
                return Ok("talia is not protected. Nothing was changed.\n".to_owned());
            }
        }
        let mut lines = String::from("Removes:");
        let own = plan
            .user
            .iter()
            .chain(has_defaults.then_some(&plan.defaults));
        for one in plan.system.iter().chain(own) {
            let kept = match one.shared {
                true => " (stays while another user is protected)",
                false => "",
            };
            lines.push_str(&format!("\n  {}{kept}", one.path.display()));
        }
        (self.around.progress)(&lines);
        if !self.agreed(protect, "Remove them?")? {
            return Ok("Nothing was changed.\n".to_owned());
        }
        remove(&plan.user)?;
        systemd.reload().await?;
        if !plan.system.is_empty() || has_defaults {
            as_root(self.around, &script(&plan, true)).await?;
        }
        // Last: a manager with a low score needs it.
        remove(std::slice::from_ref(&plan.defaults))?;
        systemd.reload().await?;
        Ok(format!(
            "talia is not protected any more. It is ended as any other program is after `{}`.\n",
            self.command("service restart")
        ))
    }

    /// Whether anything is there that `protect` set up for this user. What is
    /// root's can be left when `sudo` failed half way.
    pub(crate) fn is_protected(&self) -> bool {
        let plan = plan(
            &self.around.root,
            self.around.uid,
            folder(&self.manager.unit()),
            &[],
        );
        let all = plan.system.iter().filter(|one| !one.shared);
        let mut all = all.chain(&plan.user).chain([&plan.defaults]);
        !self.around.launchd && all.any(|one| one.path.exists())
    }

    /// For `status`: what the kernel does with the server that runs, whoever set it.
    pub(crate) async fn protection(&self, options: &Install, running: &server::Running) -> String {
        let Manager::Systemd(systemd) = &self.manager else {
            return String::new();
        };
        let root = &self.around.root;
        if scoped(root, options, running.pid) != Scoped::All {
            if !self.is_protected() {
                return String::new();
            }
            return format!(
                "`service protect` keeps memory for the agents as well as for the server, and the \
                 kernel can end the server as soon as them, because they are not all in groups of \
                 their own: {SCOPES} in {} turns that off, systemd did not let it, or this \
                 version does not do it for all. Repair that, or `{}`; then \
                 `{}`.\n",
                options.base_dir.join(ENVIRONMENT_FILE).display(),
                self.command("service protect --undo"),
                self.command("service restart")
            );
        }
        let Some(group) = systemd.control_group().await else {
            return String::new();
        };
        let mut said = String::from("Memory protection: ");
        if !has_memory_controller(root) {
            said.push_str(&format!("unavailable, {NO_CONTROLLER}\n"));
        } else if let Some(part) = unprotected(root, &group) {
            said.push_str(&format!(
                "off, {part} grants none. `{}` sets it up.\n",
                self.command("service protect")
            ));
        } else if self.is_protected() {
            said.push_str("on (talia service protect)\n");
        } else {
            said.push_str("on\n");
        }
        let score = read(&root.join(format!("proc/{}/oom_score_adj", running.pid)));
        if !score.is_empty() {
            said.push_str(&format!("OOM score: {score}\n"));
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Upstream's own answers, with talia's names.
    #[test]
    fn the_files_and_the_script_are_upstreams() {
        #[derive(serde::Deserialize)]
        struct Case {
            uid: u32,
            units: PathBuf,
            remote: Vec<String>,
            system: Vec<(PathBuf, String, bool)>,
            defaults: (PathBuf, String, bool),
            user: Vec<(PathBuf, String, bool)>,
            apply: String,
            undo: String,
        }
        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../tests/upstream/protect.json")).unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            let plan = plan(Path::new("/"), case.uid, &case.units, &case.remote);
            let plain = |one: &DropIn| (one.path.clone(), one.contents.clone(), one.shared);
            let system: Vec<_> = plan.system.iter().map(plain).collect();
            // Two differences that are meant: see `is_ssh` and `script`.
            let without_ssh =
                |text: &str| text.replace("MemoryLow=256M\nOOMScoreAdjust=-900", "MemoryLow=256M");
            let ssh = |one: &(PathBuf, String, bool)| one.0.to_string_lossy().contains("/ssh");
            let expected: Vec<_> = case
                .system
                .into_iter()
                .map(|one| match ssh(&one) {
                    true => (one.0, without_ssh(&one.1), one.2),
                    false => one,
                })
                .collect();
            assert_eq!(system, expected);
            assert_eq!(plain(&plan.defaults), case.defaults);
            let mut user: Vec<_> = plan.user.iter().map(plain).collect();
            // In upstream's unit itself.
            let own = &mut user.last_mut().unwrap().1;
            *own = own.replace("MemoryLow=1536M\nCPUWeight=1000\nIOWeight=1000\n", "");
            assert_eq!(user, case.user);
            let expected = |text: &str| {
                let text = text.replacen("set -e\n", "set -e\numask 022\n", 1);
                let text = text.replace(" 'ssh.service'; do", "; do");
                match text.rsplit_once("ssh.service.d/90-talia-protect.conf' <<") {
                    Some((before, after)) => format!(
                        "{before}ssh.service.d/90-talia-protect.conf' <<{}",
                        after.replacen("\nOOMScoreAdjust=-900", "", 1)
                    ),
                    None => text,
                }
            };
            assert_eq!(script(&plan, false), expected(&case.apply));
            assert_eq!(script(&plan, true), expected(&case.undo));
        }
    }
}

//! What is asked of systemd: always the user's own manager, never the
//! machine's, and nothing with `sudo`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use talia_prims::timeout;
use tokio::process::Command;

use crate::unit::UNIT;
use crate::{Around, Refused};

/// For what only asks or tells.
const SHORT: Duration = Duration::from_secs(20);
/// Longer than the unit gives the server to stop, so that systemd's answer
/// comes first.
const STOP: Duration = Duration::from_secs(120);

/// A user manager that loads its units again tells systemd-oomd that nobody
/// watches the user's memory any more, and with that switches off the
/// protection of everything the user runs, T3 Code too (systemd/systemd#43174).
/// Upstream's remedy (`cloud/userManagerOom.ts`), word for word: it puts back
/// what the machine's own setting says and does nothing where there is none.
const RESTORE_OOMD_WATCH: &str = r#"unit=$(systemctl --user show --property=ControlGroup --value -- -.slice) || exit 0
unit=${unit##*/}
case $unit in user@*.service) ;; *) exit 0 ;; esac
show() { systemctl show --property="$1" --value "$unit"; }
[ "$(show ManagedOOMMemoryPressure)" = kill ] || exit 0
limit=$(show ManagedOOMMemoryPressureLimit)
case $limit in '' | *[!0-9]*) exit 0 ;; esac
p=$(( (limit * 10000 + 2147483648) / 4294967296 ))
set -- ManagedOOMMemoryPressure=kill "ManagedOOMMemoryPressureLimit=$((p / 100)).$(printf %02d $((p % 100)))%"
duration=$(show ManagedOOMMemoryPressureDurationUSec)
case $duration in "" | infinity | "[not set]") ;; *) set -- "$@" "ManagedOOMMemoryPressureDurationSec=$duration" ;; esac
exec systemctl --user set-property --runtime -- -.slice "$@"
"#;

pub struct Ran {
    pub ok: bool,
    pub said: String,
    pub complained: String,
}

/// None when there is no such program.
pub async fn run(
    around: &Around,
    program: &str,
    arguments: &[&str],
    limit: Duration,
) -> Result<Option<Ran>, Refused> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    if let Some(path) = &around.path {
        command.env("PATH", path);
    }
    // A shell that did not come from a login has it unset, and `systemctl
    // --user` finds the manager by it. The folder comes with the manager.
    let usual = || Some(PathBuf::from(format!("/run/user/{}", around.uid)));
    let folder = around.runtime_dir.clone();
    if let Some(folder) = folder.or_else(|| usual().filter(|folder| folder.is_dir())) {
        command.env("XDG_RUNTIME_DIR", folder);
    }
    let what = || format!("{program} {}", arguments.join(" "));
    let Some(output) = timeout(&*around.clock, limit, command.output()).await else {
        return Err(Refused(format!(
            "`{}` did not answer in {} seconds.",
            what(),
            limit.as_secs()
        )));
    };
    match output {
        Ok(output) => Ok(Some(Ran {
            ok: output.status.success(),
            said: String::from_utf8_lossy(&output.stdout).into_owned(),
            complained: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Refused(format!("Could not run `{}`: {error}", what()))),
    }
}

/// `KEY=value` lines.
fn properties(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// The user's service manager, which answered.
pub struct Manager<'a> {
    around: &'a Around,
    unit: PathBuf,
}

/// What the manager says of the unit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// `active`, `activating`, `deactivating`, `failed`, `inactive`.
    pub active: String,
    /// More exactly: `auto-restart` between an end and the next try.
    pub sub: String,
    /// The process of the server, while there is one.
    pub pid: Option<u32>,
    /// Why it ended: `exit-code`, `signal`, `oom-kill`, `start-limit-hit`, …
    pub result: String,
    pub exit_status: String,
    /// When the process was started, in the machine's own time.
    pub since: String,
    /// The same in milliseconds since 1970, if it was ever started.
    pub since_millis: Option<i64>,
    /// How often it was started again by itself.
    pub restarts: u32,
    /// Whether it starts with the machine.
    pub enabled: bool,
}

impl State {
    /// Whether the manager has work with it: it runs, or starts, or stops.
    pub fn is_up(&self) -> bool {
        !matches!(self.active.as_str(), "" | "inactive" | "failed")
    }
}

/// The folder the manager reads the user's own units from: the shell's
/// `XDG_CONFIG_HOME` can be another one than the manager was started with.
fn units_of(unit_path: &str, runtime: Option<&Path>) -> Option<PathBuf> {
    let folders = paths(unit_path)?;
    let has = |folder: &str| folders.iter().any(|one| one == folder);
    let control = folders
        .iter()
        .filter_map(|folder| folder.strip_suffix(".control"))
        // What is below the runtime folder is gone with the next boot.
        .filter(|folder| !folder.starts_with("/run/"))
        .filter(|folder| runtime.is_none_or(|runtime| !Path::new(folder).starts_with(runtime)))
        .find(|folder| folder.ends_with("/systemd/user") && has(folder))?;
    Some(PathBuf::from(control))
}

/// A list as `systemctl show` prints it: one with a space or a sign that a
/// shell reads is in `"`, with `\` before some of the signs.
fn paths(list: &str) -> Option<Vec<String>> {
    let mut all = Vec::new();
    let mut characters = list.chars().peekable();
    loop {
        while characters.next_if(|next| next.is_whitespace()).is_some() {}
        let Some(first) = characters.next() else {
            return Some(all);
        };
        let mut path = String::new();
        if first == '"' {
            loop {
                match characters.next()? {
                    '"' => break,
                    '\\' => path.push(characters.next()?),
                    other => path.push(other),
                }
            }
        } else {
            path.push(first);
            while let Some(next) = characters.next_if(|next| !next.is_whitespace()) {
                path.push(next);
            }
        }
        all.push(path);
    }
}

/// Where the units of the user are when the manager does not say.
pub fn usual_unit(around: &Around) -> PathBuf {
    let config = around.config_home.clone();
    let config = config.unwrap_or_else(|| around.home.join(".config"));
    config.join("systemd/user").join(UNIT)
}

/// The user's manager cannot be asked.
pub struct Unreachable {
    pub why: Refused,
    /// False on a machine without systemd.
    pub has_systemd: bool,
}

impl<'a> Manager<'a> {
    pub async fn reach(around: &'a Around) -> Result<Self, Unreachable> {
        let because = |why, has_systemd| Unreachable { why, has_systemd };
        let ask = ["--user", "show", "--property=UnitPath"];
        let ran = run(around, "systemctl", &ask, SHORT).await;
        let Some(ran) = ran.map_err(|why| because(why, true))? else {
            return Err(because(Refused(
                "This machine has no systemd, and `talia service` needs it. Start talia by hand \
                 instead, in tmux."
                    .to_owned(),
            ), false));
        };
        if !ran.ok {
            return Err(because(
                Refused(format!(
                    "systemd does not manage services for this user here ({}). `talia service` needs \
                 that. Sign in to the machine as yourself, not with sudo or su, and try again; if \
                 `systemctl --user status` fails there too, start talia by hand, in tmux.",
                    ran.complained
                )),
                true,
            ));
        }
        let asked = properties(&ran.said).remove("UnitPath");
        let runtime = around.runtime_dir.as_deref();
        let units = asked.and_then(|asked| units_of(&asked, runtime));
        let unit = units.map_or_else(|| usual_unit(around), |units| units.join(UNIT));
        Ok(Self { around, unit })
    }

    pub fn unit(&self) -> PathBuf {
        self.unit.clone()
    }

    /// Whether the user's services run while the user is not signed in.
    pub async fn lingers(&self) -> Result<bool, Refused> {
        let user = self.around.uid.to_string();
        let ask = ["show-user", &user, "--property=Linger"];
        let ran = run(self.around, "loginctl", &ask, SHORT).await?;
        Ok(ran.is_some_and(|ran| {
            ran.ok
                && properties(&ran.said)
                    .get("Linger")
                    .is_some_and(|is| is == "yes")
        }))
    }

    /// Makes them, which most machines let a user do for itself. Gives why not.
    pub async fn linger(around: &Around) -> Result<(), Refused> {
        let user = around.uid.to_string();
        let ask = ["enable-linger", "--no-ask-password", &user];
        match run(around, "loginctl", &ask, SHORT).await? {
            Some(ran) if ran.ok => Ok(()),
            Some(ran) => Err(Refused(ran.complained)),
            None => Err(Refused("there is no loginctl".to_owned())),
        }
    }

    pub async fn state(&self) -> Result<State, Refused> {
        const ASK: &str = "--property=ActiveState,SubState,MainPID,Result,ExecMainStatus,\
                           ExecMainStartTimestamp,ExecMainStartTimestampMonotonic,NRestarts,UnitFileState";
        let ran = self.tell(&["show", UNIT, ASK], SHORT).await?;
        let mut all = properties(&ran);
        let mut take = |name: &str| all.remove(name).unwrap_or_default();
        // The text is in the machine's time zone; this counts from the boot.
        let started = take("ExecMainStartTimestampMonotonic").parse::<u64>().ok();
        let started = started.filter(|micros| *micros != 0);
        let since_millis = started.and_then(|micros| {
            let ago = (self.around.since_boot)().saturating_sub(Duration::from_micros(micros));
            Some(self.around.clock.now_millis() - i64::try_from(ago.as_millis()).ok()?)
        });
        Ok(State {
            active: take("ActiveState"),
            sub: take("SubState"),
            pid: take("MainPID").parse().ok().filter(|pid| *pid != 0),
            result: take("Result"),
            exit_status: take("ExecMainStatus"),
            since: take("ExecMainStartTimestamp"),
            since_millis,
            restarts: take("NRestarts").parse().unwrap_or(0),
            enabled: take("UnitFileState") == "enabled",
        })
    }

    /// `systemctl --user …`, and an error when that fails.
    async fn tell(&self, arguments: &[&str], limit: Duration) -> Result<String, Refused> {
        let mut all = vec!["--user"];
        all.extend(arguments);
        let ran = run(self.around, "systemctl", &all, limit).await?;
        match ran {
            Some(ran) if ran.ok => Ok(ran.said),
            Some(ran) => Err(Refused(format!(
                "`systemctl {}` failed: {}",
                all.join(" "),
                ran.complained
            ))),
            None => Err(Refused("systemctl is gone.".to_owned())),
        }
    }

    /// Makes the manager read the unit files again.
    pub async fn reload(&self) -> Result<(), Refused> {
        self.tell(&["daemon-reload"], SHORT).await?;
        // Best effort, as upstream's.
        let _ = run(self.around, "/bin/sh", &["-c", RESTORE_OOMD_WATCH], SHORT).await;
        Ok(())
    }

    pub async fn enable(&self) -> Result<(), Refused> {
        self.tell(&["enable", UNIT], SHORT).await.map(drop)
    }

    /// Starts it, after a stop if it runs. The manager does both, so it also
    /// gets there when it ends whoever asks.
    pub async fn restart(&self) -> Result<(), Refused> {
        // After too many ends it refuses every start until this. It fails for
        // a unit that never ran.
        let _ = self.tell(&["reset-failed", UNIT], SHORT).await;
        self.tell(&["restart", UNIT], STOP).await.map(drop)
    }

    pub async fn stop(&self) -> Result<(), Refused> {
        self.tell(&["stop", UNIT], STOP).await.map(drop)
    }

    /// Stops it and takes it out of what starts with the machine.
    pub async fn disable(&self) -> Result<(), Refused> {
        self.tell(&["disable", "--now", UNIT], STOP).await.map(drop)
    }

    /// Forgets how it ended, which is all that is left of a unit without a file.
    pub async fn forget(&self) {
        let _ = self.tell(&["reset-failed", UNIT], SHORT).await;
    }

    /// What the server itself has written to its output last, from `since` on:
    /// one that ends before it has a log file says why there.
    pub async fn last_words(&self, since: Option<i64>) -> Vec<String> {
        // By this field, because `--unit` adds what systemd says of the unit.
        let own = format!("_SYSTEMD_USER_UNIT={UNIT}");
        let mut ask = vec![
            "--user",
            &own,
            "--lines=200",
            "--no-pager",
            "--quiet",
            "--output=cat",
        ];
        let since = since.map(|millis| format!("--since=@{}", millis.div_euclid(1000)));
        ask.extend(since.as_deref());
        let ran = run(self.around, "journalctl", &ask, SHORT).await;
        let said = ran.ok().flatten().filter(|ran| ran.ok).map(|ran| ran.said);
        last_sentences(&said.unwrap_or_default())
    }
}

/// The last lines, without the list of options that follows a wrong one.
fn last_sentences(said: &str) -> Vec<String> {
    let mut lines: Vec<&str> = said
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    if let Some(usage) = lines.iter().rposition(|line| line.starts_with("Usage: ")) {
        lines.truncate(usage);
        // Each try says the same.
        return lines
            .last()
            .map(|line| (*line).to_owned())
            .into_iter()
            .collect();
    }
    let last = lines.len().saturating_sub(3);
    lines
        .split_off(last)
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// Whether the process with this `/proc/<pid>/cgroup` is part of the service,
/// so that stopping it ends the process too.
pub fn is_inside(cgroup: &str) -> bool {
    let unit = Path::new(UNIT).as_os_str();
    cgroup.lines().any(|line| {
        Path::new(line)
            .components()
            .any(|part| part.as_os_str() == unit)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_go_where_the_manager_looks() {
        let said = "/x/cfg/systemd/user.control /run/user/1/systemd/user.control \
                    /run/user/1/systemd/transient /x/cfg/systemd/user /etc/systemd/user";
        assert_eq!(units_of(said, None), Some("/x/cfg/systemd/user".into()));
        assert_eq!(units_of("/etc/systemd/user", None), None);
        // As systemd writes a home with a space and a `$`.
        let said = r#""/home/a b\$c/.config/systemd/user.control" /run/user/1/systemd/user.control
            /run/user/1/systemd/user "/home/a b\$c/.config/systemd/user" /etc/systemd/user"#;
        let units = Some("/home/a b$c/.config/systemd/user".into());
        assert_eq!(units_of(said, None), units);
        // Gone with the next boot, wherever it is.
        let said = "/run/user/1/systemd/user.control /run/user/1/systemd/user \
                    /tmp/run/systemd/user.control /tmp/run/systemd/user";
        assert_eq!(units_of(said, Some(Path::new("/tmp/run"))), None);
        assert_eq!(units_of("\"/not closed", None), None);
    }

    #[test]
    fn a_wrong_option_is_not_buried_under_the_list() {
        let said = "no port\n\nUsage: talia\n  --port\nno port\n\nUsage: talia\n  --port\n";
        assert_eq!(last_sentences(said), ["no port"]);
        assert_eq!(last_sentences("a\nb\nc\nd\n"), ["b", "c", "d"]);
        assert!(last_sentences("").is_empty());
    }

    #[test]
    fn only_a_process_of_the_service_is_inside() {
        let own = "0::/user.slice/user-1.slice/user@1.service/app.slice/talia.service\n";
        assert!(is_inside(own));
        assert!(is_inside(&format!("{}/agent", own.trim())));
        assert!(!is_inside(
            "0::/user.slice/user@1.service/app.slice/not-talia.service\n"
        ));
    }
}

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

struct Ran {
    ok: bool,
    said: String,
    complained: String,
}

/// None when there is no such program.
async fn run(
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
    // --user` finds the manager by it.
    if let Some(folder) = &around.runtime_dir {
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
    units: PathBuf,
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
fn units_of(unit_path: &str) -> Option<PathBuf> {
    let folders: Vec<&str> = unit_path.split_whitespace().collect();
    let control = folders
        .iter()
        .filter_map(|folder| folder.strip_suffix(".control"))
        .find(|folder| folder.ends_with("/systemd/user") && folders.contains(folder))?;
    Some(PathBuf::from(control))
}

impl<'a> Manager<'a> {
    pub async fn reach(around: &'a Around) -> Result<Self, Refused> {
        let ask = ["--user", "show", "--property=UnitPath"];
        let Some(ran) = run(around, "systemctl", &ask, SHORT).await? else {
            return Err(Refused(
                "This machine has no systemd, and `talia service` needs it. Start talia by hand \
                 instead, in tmux."
                    .to_owned(),
            ));
        };
        if !ran.ok {
            return Err(Refused(format!(
                "systemd does not manage services for this user here ({}). `talia service` needs \
                 that. Sign in to the machine as yourself, not with sudo or su, and try again; if \
                 `systemctl --user status` fails there too, start talia by hand, in tmux.",
                ran.complained
            )));
        }
        let default = || {
            let config = around.config_home.clone();
            let config = config.unwrap_or_else(|| around.home.join(".config"));
            config.join("systemd/user")
        };
        let asked = properties(&ran.said).remove("UnitPath");
        let units = asked.as_deref().and_then(units_of).unwrap_or_else(default);
        Ok(Self { around, units })
    }

    pub fn unit(&self) -> PathBuf {
        self.units.join(UNIT)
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

    pub async fn state(&self) -> Result<State, Refused> {
        const ASK: &str = "--property=ActiveState,SubState,MainPID,Result,ExecMainStatus,\
                           ExecMainStartTimestamp,NRestarts,UnitFileState";
        let ran = self.tell(&["show", UNIT, ASK], SHORT).await?;
        let mut all = properties(&ran);
        let mut take = |name: &str| all.remove(name).unwrap_or_default();
        Ok(State {
            active: take("ActiveState"),
            sub: take("SubState"),
            pid: take("MainPID").parse().ok().filter(|pid| *pid != 0),
            result: take("Result"),
            exit_status: take("ExecMainStatus"),
            since: take("ExecMainStartTimestamp"),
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

    /// What systemd itself and a server without a log file have said last.
    pub async fn last_words(&self) -> Vec<String> {
        let ask = [
            "--user",
            "--unit",
            UNIT,
            "--lines=4",
            "--no-pager",
            "--output=cat",
        ];
        let ran = run(self.around, "journalctl", &ask, SHORT).await;
        let said = ran.ok().flatten().filter(|ran| ran.ok).map(|ran| ran.said);
        let said = said.unwrap_or_default();
        said.lines()
            .filter(|line| !line.trim().is_empty() && !line.starts_with("-- "))
            .map(str::to_owned)
            .collect()
    }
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
        assert_eq!(units_of(said), Some("/x/cfg/systemd/user".into()));
        assert_eq!(units_of("/etc/systemd/user"), None);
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

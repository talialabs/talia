//! What is asked of systemd: always the user's own manager, never the
//! machine's, and nothing with `sudo` (but see `protect.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::journal::TRIES;
use crate::manager::{SHORT, STOP, State, Unreachable, last_sentences, run, usual_unit};
use crate::unit::{UNIT, UPDATER};
use crate::{Around, Refused};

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

/// `KEY=value` lines.
fn properties(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

/// The user's service manager, which answered.
pub struct Systemd<'a> {
    around: &'a Around,
    unit: PathBuf,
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

impl<'a> Systemd<'a> {
    pub async fn reach(around: &'a Around) -> Result<Self, Unreachable> {
        let because = |why, has_manager| Unreachable { why, has_manager };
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

    /// Where the service is in `/sys/fs/cgroup`, while it runs.
    pub async fn control_group(&self) -> Option<String> {
        let ask = ["show", UNIT, "--property=ControlGroup"];
        let said = self.tell(&ask, SHORT).await.ok()?;
        properties(&said)
            .remove("ControlGroup")
            .filter(|group| !group.is_empty())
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

    /// Runs `program` outside the service, once, as a unit that is nowhere in a
    /// file. When it is killed it is started again, and when that does not help
    /// either, the service is started, whatever it has left.
    pub async fn hand_over(&self, program: &str, words: &[&str]) -> Result<(), Refused> {
        if program.contains('$') {
            return Err(Refused(format!(
                "systemd-run would read the `$` in {program} as a variable. Run `{}` in a \
                 terminal.",
                self.around.command("update")
            )));
        }
        let unit = format!("--unit={UPDATER}");
        let home = format!("--setenv=HOME={}", self.around.home.display());
        let path = self
            .around
            .path
            .clone()
            .or_else(|| std::env::var_os("PATH"));
        let path = path.unwrap_or_default();
        let path = format!("--setenv=PATH={}", path.to_string_lossy());
        let start = format!("--property=OnFailure={UNIT}");
        let tries = format!("--property=StartLimitBurst={TRIES}");
        let mut all = vec![
            "--user",
            &unit,
            "--description=An update of talia",
            "--collect",
            "--quiet",
            "--no-ask-password",
            "--service-type=exec",
            "--property=Restart=on-failure",
            "--property=RestartSec=2",
            "--property=StartLimitIntervalSec=3600",
            &tries,
            &start,
            &home,
            &path,
            "--",
            program,
        ];
        all.extend(words);
        match run(self.around, "systemd-run", &all, SHORT).await? {
            Some(ran) if ran.ok => Ok(()),
            Some(ran) => Err(Refused(format!(
                "systemd did not start the update: {}",
                ran.complained
            ))),
            None => Err(Refused(format!(
                "This machine has no systemd-run, which an update by a press needs. Run `{}` in a \
                 terminal.",
                self.around.command("update")
            ))),
        }
    }

    /// Whether that program runs, or is about to be started again.
    pub async fn has_handed_over(&self) -> Result<bool, Refused> {
        let ask = ["show", UPDATER, "--property=ActiveState"];
        let said = self.tell(&ask, SHORT).await?;
        let active = properties(&said).remove("ActiveState");
        Ok(!matches!(
            active.as_deref(),
            None | Some("inactive" | "failed")
        ))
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
            // One that ended before the journal looked at it has no unit there,
            // only the name of its program. This is seen on a busy machine.
            "+",
            "SYSLOG_IDENTIFIER=talia",
            "_TRANSPORT=stdout",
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

/// Whether the process with this `/proc/<pid>/cgroup` is part of the service,
/// so that stopping it ends the process too.
pub fn is_inside(cgroup: &str) -> bool {
    cgroup.lines().any(|line| {
        line.split('/')
            // Agents and terminals in groups of their own end with the server too.
            .any(|part| part == UNIT || part.starts_with("app-talia-agents"))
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
    fn only_a_process_of_the_service_is_inside() {
        let own = "0::/user.slice/user-1.slice/user@1.service/app.slice/talia.service\n";
        assert!(is_inside(own));
        assert!(is_inside(&format!("{}/agent", own.trim())));
        assert!(is_inside(
            "0::/user.slice/user@1.service/app.slice/app-talia.slice/app-talia-agents.slice/x.scope\n"
        ));
        assert!(!is_inside(
            "0::/user.slice/user@1.service/app.slice/not-talia.service\n"
        ));
    }
}

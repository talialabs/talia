//! The user's service manager: systemd, or launchd on a Mac.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use talia_prims::timeout;
use tokio::process::Command;

use crate::by_hand::Detached;
use crate::launchd::Launchd;
use crate::systemd::Systemd;
use crate::unit::{self, LABEL, UNIT};
use crate::{Around, Install, LOOK, Refused, shown};

/// For what only asks or tells.
pub const SHORT: Duration = Duration::from_secs(20);
/// Longer than the service gives the server to stop, so that the manager's
/// answer comes first.
pub const STOP: Duration = Duration::from_secs(120);

pub struct Ran {
    pub ok: bool,
    pub status: ExitStatus,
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
    run_with(around, program, arguments, limit, Stdio::null()).await
}

/// The same, with this as the standard input.
pub async fn run_with(
    around: &Around,
    program: &str,
    arguments: &[&str],
    limit: Duration,
    input: Stdio,
) -> Result<Option<Ran>, Refused> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .env("LC_ALL", "C")
        // SECURITY: what `talia update` may have taken from here is for GitHub.
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .stdin(input)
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
            status: output.status,
            said: String::from_utf8_lossy(&output.stdout).into_owned(),
            complained: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Refused(format!("Could not run `{}`: {error}", what()))),
    }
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

/// Where the file of the service is when the manager does not say.
pub fn usual_unit(around: &Around) -> PathBuf {
    if around.launchd {
        let agents = around.home.join("Library/LaunchAgents");
        return agents.join(format!("{LABEL}.plist"));
    }
    let config = around.config_home.clone();
    let config = config.unwrap_or_else(|| around.home.join(".config"));
    config.join("systemd/user").join(UNIT)
}

/// How often a manager is asked that lingering has just started.
const WAKES: u32 = 10;

/// The user's manager cannot be asked.
pub struct Unreachable {
    pub why: Refused,
    /// False on a machine without one.
    pub has_manager: bool,
}

/// The user's manager, which answered.
pub enum Manager<'a> {
    Systemd(Systemd<'a>),
    Launchd(Launchd<'a>),
    /// None: a server that somebody started by hand, which an update replaces.
    ByHand(Detached<'a>),
}

macro_rules! ask {
    ($manager:expr, $it:ident => $what:expr) => {
        match $manager {
            Manager::Systemd($it) => $what,
            Manager::Launchd($it) => $what,
            Manager::ByHand($it) => $what,
        }
    };
}

impl<'a> Manager<'a> {
    pub async fn reach(around: &'a Around) -> Result<Self, Unreachable> {
        if let Some(process) = &around.by_hand {
            return Ok(Self::ByHand(Detached::new(around, Arc::clone(process))));
        }
        Ok(if around.launchd {
            Self::Launchd(Launchd::reach(around).await?)
        } else {
            Self::Systemd(Systemd::reach(around).await?)
        })
    }

    /// The same, where `installs` asks for services that run by themselves: a
    /// user who is not signed in, as one that only `su` or cron runs as, has no
    /// manager until its services run without that.
    pub async fn reach_or_wake(around: &'a Around, installs: bool) -> Result<Self, Unreachable> {
        let mut reached = Self::reach(around).await;
        let sleeps = reached.as_ref().is_err_and(|why| why.has_manager);
        if installs && !around.launchd && sleeps && Systemd::linger(around).await.is_ok() {
            for _ in 0..WAKES {
                around.clock.sleep(LOOK).await;
                reached = Self::reach(around).await;
                if reached.is_ok() {
                    break;
                }
            }
        }
        reached
    }

    pub fn unit(&self) -> PathBuf {
        ask!(self, it => it.unit())
    }

    /// The text of [`Self::unit`].
    pub fn render(&self, program: &Path, options: &Install) -> Result<String, Refused> {
        match self {
            Self::Systemd(_) => unit::render(program, options),
            Self::Launchd(launchd) => unit::render_plist(program, options, launchd.home()),
            Self::ByHand(_) => Err(Refused("Nothing starts this talia by itself.".to_owned())),
        }
    }

    /// Whether the user's services run while the user is not signed in. Those
    /// of a Mac do not, and nothing changes that without `sudo`: no reason to
    /// refuse.
    pub async fn lingers(&self) -> Result<bool, Refused> {
        match self {
            Self::Systemd(systemd) => systemd.lingers().await,
            Self::Launchd(_) | Self::ByHand(_) => Ok(true),
        }
    }

    /// When it starts by itself.
    pub fn starts(&self) -> &'static str {
        match self {
            Self::Systemd(_) => "with the machine",
            Self::Launchd(_) => "when you sign in to this Mac",
            Self::ByHand(_) => "when you start it",
        }
    }

    pub async fn state(&self) -> Result<State, Refused> {
        ask!(self, it => it.state().await)
    }

    /// Whether the server is among the parents of this process. systemd has a
    /// better answer, its control group.
    pub async fn has_below(&self, process: u32) -> bool {
        match self {
            Self::Systemd(_) | Self::ByHand(_) => false,
            Self::Launchd(launchd) => launchd.has_below(process).await,
        }
    }

    /// Makes the manager read the file again. launchd does that at each start.
    pub async fn reload(&self) -> Result<(), Refused> {
        match self {
            Self::Systemd(systemd) => systemd.reload().await,
            Self::Launchd(_) | Self::ByHand(_) => Ok(()),
        }
    }

    /// launchd does that at each start, too.
    pub async fn enable(&self) -> Result<(), Refused> {
        match self {
            Self::Systemd(systemd) => systemd.enable().await,
            Self::Launchd(_) | Self::ByHand(_) => Ok(()),
        }
    }

    /// The program of a service that the manager has from a file elsewhere.
    /// systemd says itself where the file is.
    pub async fn of_another_home(&self) -> Option<PathBuf> {
        match self {
            Self::Systemd(_) | Self::ByHand(_) => None,
            Self::Launchd(launchd) => launchd.of_another_home().await,
        }
    }

    /// Whether the service is there although its file is gone.
    pub async fn is_without_file(&self) -> bool {
        match self {
            Self::Systemd(_) | Self::ByHand(_) => false,
            Self::Launchd(launchd) => launchd.is_without_file().await,
        }
    }

    /// Starts it with what the file says, after a stop if it runs. Goes on when
    /// it ends whoever asks.
    pub async fn restart(&self) -> Result<(), Refused> {
        ask!(self, it => it.restart().await)
    }

    /// Runs `program` once outside the service, where a stop of the service
    /// does not end it. `folder` is where a file for that can be.
    pub async fn hand_over(
        &self,
        program: &Path,
        words: &[&str],
        folder: &Path,
    ) -> Result<(), Refused> {
        let program = program
            .to_str()
            .ok_or_else(|| Refused(format!("{} has a name that is no text.", program.display())))?;
        match self {
            Self::Systemd(systemd) => systemd.hand_over(program, words).await,
            Self::Launchd(launchd) => launchd.hand_over(program, words, folder).await,
            Self::ByHand(detached) => detached.hand_over(program, words),
        }
    }

    /// Whether that program runs, or is about to be started again.
    pub async fn has_handed_over(&self) -> Result<bool, Refused> {
        match self {
            Self::Systemd(systemd) => systemd.has_handed_over().await,
            Self::Launchd(launchd) => launchd.has_handed_over().await,
            Self::ByHand(detached) => detached.has_handed_over(),
        }
    }

    pub async fn stop(&self) -> Result<(), Refused> {
        ask!(self, it => it.stop().await)
    }

    /// Stops it and takes it out of what starts by itself, for good once the
    /// file is gone.
    pub async fn disable(&self) -> Result<(), Refused> {
        match self {
            Self::Systemd(systemd) => systemd.disable().await,
            Self::Launchd(launchd) => launchd.stop().await,
            Self::ByHand(detached) => detached.stop().await,
        }
    }

    /// Forgets how it ended, which is all that is left without a file.
    pub async fn forget(&self) {
        if let Self::Systemd(systemd) = self {
            systemd.forget().await;
        }
    }

    /// What the server itself has written to its output last, from `since` on:
    /// one that ends before it has a log file says why there.
    pub async fn last_words(&self, options: &Install, since: Option<i64>) -> Vec<String> {
        match self {
            Self::Systemd(systemd) => systemd.last_words(since).await,
            // Emptied before each start.
            Self::Launchd(launchd) => launchd.last_words(options),
            Self::ByHand(detached) => detached.last_words(),
        }
    }

    /// Where somebody can look when nothing says why.
    pub fn look(&self, around: &Around, options: &Install) -> String {
        match self {
            Self::Systemd(_) => format!("Look with `journalctl --user --unit {UNIT}`."),
            Self::Launchd(_) => {
                let log = unit::output_file(&options.base_dir);
                format!("Look into {}.", shown(&around.home, &log))
            }
            Self::ByHand(detached) => {
                format!("Look into {}.", shown(&around.home, &detached.log()))
            }
        }
    }

    /// What becomes of lines that somebody added to the file.
    pub fn own_lines(&self) -> String {
        match self {
            Self::Systemd(_) => format!(
                "Lines of your own belong into `systemctl --user edit {UNIT}`: those are kept."
            ),
            Self::Launchd(_) => {
                "launchd has no other place for lines of your own: add them again.".to_owned()
            }
            Self::ByHand(_) => String::new(),
        }
    }
}

/// The last lines, without the list of options that follows a wrong one.
pub fn last_sentences(said: &str) -> Vec<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_option_is_not_buried_under_the_list() {
        let said = "no port\n\nUsage: talia\n  --port\nno port\n\nUsage: talia\n  --port\n";
        assert_eq!(last_sentences(said), ["no port"]);
        assert_eq!(last_sentences("a\nb\nc\nd\n"), ["b", "c", "d"]);
        assert!(last_sentences("").is_empty());
    }
}

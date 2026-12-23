//! Everything that stops, kills or resets a unit of systemd. It all goes
//! through [`Ender::end`] and [`Ender::kill_group`], and both first look at the
//! name: talia only ever ends what talia has named.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use talia_prims::Clock;

use crate::names;
use crate::owner::Owners;
use crate::systemd::{ControlGroups, Output, Programs, ScopeState};

const LIMIT: Duration = Duration::from_secs(5);
/// Scopes have 10 seconds to stop before they are killed.
const LEFTOVERS_LIMIT: Duration = Duration::from_secs(12);
const RESET_INTERVAL: Duration = Duration::from_secs(1);
const RESET_ATTEMPTS: usize = 120;

pub(crate) struct Ender {
    pub programs: Programs,
    pub groups: ControlGroups,
    pub clock: Arc<dyn Clock>,
}

impl Ender {
    /// The one place that asks systemctl to end something. The name is checked
    /// here again, whoever checked it before.
    async fn end(&self, verb: &[&str], unit: &str, limit: Duration) -> Option<Output> {
        if !names::may_end(unit) {
            tracing::error!(unit, ?verb, "Refused to end a unit that is not talia's");
            return None;
        }
        let mut args = vec!["--user"];
        args.extend(verb);
        args.push(unit);
        self.programs
            .call(&self.programs.systemctl, &args, limit)
            .await
    }

    /// SIGKILL to all processes of a scope at once, by the kernel (5.14 and
    /// later), which works also while it holds them back for their memory.
    /// `group` is what systemd says is the scope's, and has to end in its name.
    async fn kill_group(&self, unit: &str, group: &str) -> bool {
        let folder = self.groups.folder(group);
        let folder = folder.filter(|folder| folder.file_name().is_some_and(|it| it == unit));
        let Some(folder) = folder.filter(|_| names::agent_of(unit).is_some()) else {
            tracing::warn!(unit, group, "Not the control group of the scope");
            return false;
        };
        // Not created: without the file the kernel cannot do this.
        let mut options = tokio::fs::OpenOptions::new();
        let Ok(mut file) = options.write(true).open(folder.join("cgroup.kill")).await else {
            return false;
        };
        use tokio::io::AsyncWriteExt;
        file.write_all(b"1").await.is_ok() && file.flush().await.is_ok()
    }

    /// `kill`: ends all of a running scope. Whether it did.
    pub async fn kill(&self, unit: &str) -> bool {
        if names::agent_of(unit).is_none() {
            return false;
        }
        let shown = self.programs.show(unit, "ActiveState,ControlGroup").await;
        let Some(shown) = shown else {
            return false;
        };
        if shown.get("ActiveState").is_none_or(|it| it != "active") {
            return false;
        }
        let group = shown.get("ControlGroup").map_or("", String::as_str);
        if !group.is_empty() && self.kill_group(unit, group).await {
            return true;
        }
        let killed = self.end(&["kill", "--signal=SIGKILL"], unit, LIMIT).await;
        killed.is_some_and(|killed| killed.ok)
    }

    /// `stop`: what is left in the scope of an agent that has ended, also what
    /// moved to a session of its own.
    pub async fn stop(&self, unit: &str, has_oom_policy: bool) {
        if names::agent_of(unit).is_none() {
            return;
        }
        let Some(state) = ScopeState::read(&self.programs, &self.groups, unit).await else {
            return;
        };
        if state.load_state != "loaded"
            || state.active_state != "active"
            || state.result == "oom-kill"
            || state.populated == Some(false)
        {
            return;
        }
        // The kernel counts a kill before the process hears of it. Stopping now
        // could hide from systemd why the scope ended; a count that cannot be
        // read may be such a kill. Older systemds do not stop it by themselves,
        // and a shared scope goes on after a kill, which stays counted.
        if has_oom_policy && state.oom_policy != "continue" && state.oom_kills != Some(0) {
            return;
        }
        let stopped = self.end(&["stop", "--no-block"], unit, LIMIT).await;
        if !stopped.is_some_and(|stopped| stopped.ok) {
            tracing::warn!(unit, "Could not stop what an agent left");
        }
    }

    /// `clearFailed`: systemd keeps a scope that failed until it is told that
    /// somebody has read why.
    pub async fn reset(&self, unit: &str) {
        for _ in 0..RESET_ATTEMPTS {
            let Some(state) = ScopeState::read(&self.programs, &self.groups, unit).await else {
                return;
            };
            match &*state.active_state {
                "failed" => {
                    self.end(&["reset-failed"], unit, LIMIT).await;
                    return;
                }
                "deactivating" => self.clock.sleep(RESET_INTERVAL).await,
                _ => return,
            }
        }
    }

    /// `stopLeftoverAgents`: agents outlive a server that was killed, and this
    /// one goes on with their sessions, so two of one session would work in the
    /// same folder. Only the slice of this state directory is stopped, and only
    /// when no other server can be using it. `owned` is that slice, `own` names
    /// this server's record.
    ///
    /// Upstream also stops it when there is no record at all. The name of the
    /// slice says no more than the path of the state directory: with no record,
    /// its agents can be those of a living server whose folder was moved away,
    /// or of one that sees other files at that path.
    pub async fn leftovers(&self, owners: &Owners, own: &str, owned: &str) {
        let gone = match owners.earlier(own) {
            Ok(gone) => gone,
            Err(why) => {
                tracing::warn!(
                    slice = owned,
                    why,
                    "Another server may be using these agents"
                );
                return;
            }
        };
        if owners.is_inside(owned) {
            tracing::warn!(
                slice = owned,
                "This server runs among the agents of an earlier one"
            );
            return;
        }
        let shown = self.programs.show(owned, "ActiveState,ControlGroup").await;
        // Without an answer the next start looks again.
        let Some(shown) = shown else {
            return;
        };
        let group = shown.get("ControlGroup").map_or("", String::as_str);
        let is_active = shown.get("ActiveState").is_some_and(|it| it == "active");
        if !is_active
            || self
                .groups
                .counter(group, "cgroup.events", "populated")
                .await
                == Some(0)
        {
            gone.forget();
            return;
        }
        if gone.is_empty() {
            let left = self.groups.folder(group).map(agents_in);
            tracing::warn!(
                slice = owned,
                left,
                "Agents run here and no record says that their server is gone, so they are left. \
                 To end them: systemctl --user stop {owned}"
            );
            return;
        }
        tracing::warn!(slice = owned, "Stopping agents left by a previous server");
        let stopped = self.end(&["stop"], owned, LEFTOVERS_LIMIT).await;
        if stopped.as_ref().is_some_and(|stopped| stopped.ok) {
            gone.forget();
        } else {
            let stderr = stopped.map(|it| it.stderr).unwrap_or_default();
            tracing::warn!(slice = owned, stderr, "Could not stop them");
        }
    }
}

/// How many scopes of agents the folder of a slice has.
fn agents_in(folder: PathBuf) -> usize {
    let folders = std::fs::read_dir(folder).into_iter().flatten().flatten();
    folders
        .filter(|it| it.file_name().to_str().and_then(names::agent_of).is_some())
        .count()
}

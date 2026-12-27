//! What the foot of the sidebar says while an update goes on, and the list that a press there opens
//! (`describeUpdateCapsule`, `resolveUpdateRunMachineStatus` and `SidebarUpdateCapsule.tsx`). The
//! words are upstream's. Its own are only those for what this app's restart waits for, which
//! upstream does not have.

use std::borrow::Cow;

use talia_native_client::time::Millis;
use talia_native_client::updater::states::{Action, Status as Download};
use talia_native_client::updates::Stage;

use super::super::App;
use super::super::updater::versions::Stands;
use super::{Own, OwnStep, Part, Run, Step};

/// What is said of updates that wait (upstream does not have it).
pub const WAITS: &str = "The updates start when no agent is working.";
const MINUTE: Millis = 60_000;
/// From then on a machine is named with its time (`UPDATE_SLOW_AFTER_MS`).
const SLOW: Millis = 3 * MINUTE;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Slow,
    Failed,
}

/// What can be done about it with one press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Later,
    Retry,
    Dismiss,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capsule {
    pub tone: Tone,
    pub label: String,
    /// What stands there when `label` has no room.
    pub short: Option<String>,
    /// How long the machine that `label` names is at it.
    pub elapsed: Option<String>,
    /// All of it, for a screen reader.
    pub sentence: String,
    pub act: Option<Act>,
    /// `short` are the seconds until the restart, which the circle of a narrow sidebar shows.
    pub counts: bool,
}

impl Capsule {
    fn new(label: impl Into<String>) -> Self {
        let label = label.into();
        Self {
            tone: Tone::Plain,
            sentence: label.clone(),
            label,
            short: None,
            elapsed: None,
            act: None,
            counts: false,
        }
    }

    fn act(mut self, act: Act) -> Self {
        self.act = Some(act);
        self
    }
}

/// A line of the list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line {
    pub who: String,
    pub says: String,
    pub failed: bool,
    /// Why, or what it waits for.
    pub why: Option<String>,
    /// "Restart to update" stands there and not `says`.
    pub restarts: bool,
}

/// `UpdateRunMachineStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Programs,
    Waits,
    Downloads,
    Restarts,
    Done,
    Failed,
}

impl Status {
    fn words(self) -> &'static str {
        match self {
            Self::Programs => "updating providers",
            Self::Waits => "waiting",
            Self::Downloads => "downloading",
            Self::Restarts => "restarting",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }

    fn is_at_it(self) -> bool {
        matches!(self, Self::Programs | Self::Downloads | Self::Restarts)
    }
}

/// `formatUpdateElapsed`.
fn elapsed(time: Millis) -> String {
    match time / MINUTE {
        minutes if minutes < 1 => "<1m".to_owned(),
        minutes if minutes < 60 => format!("{minutes}m"),
        minutes => format!("{}h {}m", minutes / 60, minutes % 60),
    }
}

impl Step {
    fn status(&self) -> Status {
        if self.programs == Part::Runs {
            Status::Programs
        } else if self.itself == Part::Runs {
            // Over SSH the machine has it before anything is fetched, and serves on until then.
            let by_ssh = self.handed.as_ref().is_none_or(|handed| handed.ssh);
            let fetches = matches!(self.stage, Some(Stage::Downloading | Stage::Installing));
            let handed = self.handed.is_some() || self.stage == Some(Stage::Resuming);
            if handed && !(by_ssh && fetches) {
                Status::Restarts
            } else {
                Status::Downloads
            }
        } else if self.is_open() {
            Status::Waits
        } else if self.failure().is_some() {
            Status::Failed
        } else {
            Status::Done
        }
    }

    fn line(&self, now: Millis) -> Line {
        let status = self.status();
        let says = if status.is_at_it() {
            format!("{} {}", status.words(), elapsed(now - self.started))
        } else {
            status.words().to_owned()
        };
        let waits = || Some(format!("Waits for {}", self.after.as_deref()?));
        let why = match status {
            Status::Failed => self.failure().map(str::to_owned),
            Status::Waits => waits(),
            Status::Downloads | Status::Restarts => self.note.clone(),
            Status::Programs | Status::Done => None,
        };
        Line {
            who: self.label.clone(),
            says,
            failed: status == Status::Failed,
            why,
            restarts: false,
        }
    }
}

/// What the restart waits for, in as many words as fit into the capsule of a wide sidebar, and into
/// that of one as it is at first.
fn waits(stands: &Stands) -> (String, String) {
    let (long, short) = match stands {
        Stands::In(seconds) => return (format!("Restart in {seconds}s"), format!("{seconds}s")),
        Stands::Agents(many) => return waits_for(*many),
        Stands::Unheard => ("Waits for the server", "Waiting"),
        Stands::Others => ("Waits for the others", "Waiting"),
        Stands::Away => ("When you are back", "Waiting"),
        Stands::Dictates => ("Waits for your voice", "Waiting"),
        Stands::Unsent(_) | Stands::Field => ("Waits for your text", "Waiting"),
        Stands::Open => ("Something is open", "Waiting"),
    };
    (long.to_owned(), short.to_owned())
}

fn waits_for(agents: usize) -> (String, String) {
    let agents = match agents {
        1 => "1 agent".to_owned(),
        many => format!("{many} agents"),
    };
    (format!("Waits for {agents}"), agents)
}

impl App {
    /// The restart of this app goes on, or is waited for, whoever chose it.
    fn restarts(&self) -> bool {
        let state = &self.updater;
        state.versions.waits() || state.preparing() || state.is_replaced()
    }

    /// How this app stands beside the machines of a run. It may restart without having been in it, and
    /// where a version lies ready that the run does not bring, it is offered (`onRestart`).
    pub(super) fn own_stands(&self) -> Option<Own> {
        if self.restarts() {
            return Some(Own::Restarts);
        }
        let run = self.everything.run()?;
        let own = run.own();
        let update = self.updater.update();
        let is_ready = update.is_some_and(|update| update.action() == Action::Install);
        if is_ready && matches!(own, None | Some(Own::Done)) && !run.needs_the_app() {
            return Some(Own::Asks);
        }
        own.cloned()
    }

    /// The run that the capsule shows. A restart that belongs to none, chosen on the About page, is
    /// shown as the end of one.
    fn run_shown(&self) -> Option<Cow<'_, Run>> {
        if let Some(run) = self.everything.run() {
            return Some(Cow::Borrowed(run));
        }
        if !self.restarts() {
            return None;
        }
        let version = self.updater.update().and_then(|update| update.version());
        Some(Cow::Owned(Run {
            app: Some(OwnStep {
                to: version.unwrap_or_default().to_owned(),
                stands: Own::Restarts,
            }),
            ..Run::default()
        }))
    }

    /// Something of a failed run can be tried again.
    fn can_retry(&self, run: &Run) -> bool {
        let plan = self.everything();
        let own = run.app.as_ref().is_some_and(|app| app.failure().is_some());
        let mut failed = run.steps.iter().filter(|step| step.failure().is_some());
        (own && plan.app().is_some())
            || failed.any(|step| {
                { plan.updating() }.any(|row| row.server.as_deref() == Some(step.server.as_str()))
            })
    }

    /// What the foot of the sidebar shows in the place of the arrow, while an update goes on or
    /// something of it failed.
    #[must_use]
    pub fn capsule(&self) -> Option<Capsule> {
        // Whatever else goes on: it is not to come as a surprise.
        let counts = self.updater.versions.stands().is_some_and(Stands::counts);
        let begins = self.restarts() && !self.updater.versions.waits();
        if counts || begins {
            return Some(self.restart_shown());
        }
        if self.everything.waits() {
            // Upstream does not wait before a run.
            let (label, short) = match self.everything().interrupted().0 {
                0 => ("Starting…".to_owned(), None),
                many => {
                    let (label, short) = waits_for(many);
                    (label, Some(short))
                }
            };
            return Some(Capsule {
                short,
                sentence: WAITS.to_owned(),
                ..Capsule::new(label)
            });
        }
        let run = self.run_shown()?;
        if run.own() == Some(&Own::Restarts) {
            return Some(self.restart_shown());
        }
        let now = self.time();
        let at_it = run.steps.iter().filter(|step| step.status().is_at_it());
        if let Some(slowest) = at_it.min_by_key(|step| step.started)
            && now - slowest.started >= SLOW
        {
            let elapsed = elapsed(now - slowest.started);
            let status = slowest.status().words();
            return Some(Capsule {
                tone: Tone::Slow,
                sentence: format!("{} {status} {elapsed}", slowest.label),
                elapsed: Some(elapsed),
                ..Capsule::new(slowest.label.as_str())
            });
        }
        if run.steps.iter().any(Step::is_open) {
            return Some(Capsule::new(run.words()));
        }
        if run.own() == Some(&Own::Waits) && self.updater.is_downloading() {
            return Some(Capsule::new(match self.percent() {
                Some(percent) => format!("Downloading {percent}%"),
                None => "Downloading".to_owned(),
            }));
        }
        let steps = run.steps.iter().filter(|step| step.failure().is_some());
        let own = run.app.as_ref().filter(|app| app.failure().is_some());
        let failed: Vec<&str> = { steps.map(|step| step.label.as_str()) }
            .chain(own.map(|_| "This app"))
            .collect();
        if !failed.is_empty() {
            let label = match failed[..] {
                [one] => format!("{one} failed"),
                _ => format!("{} failed", failed.len()),
            };
            let act = if self.can_retry(&run) {
                Act::Retry
            } else {
                Act::Dismiss
            };
            return Some(Capsule {
                tone: Tone::Failed,
                ..Capsule::new(label).act(act)
            });
        }
        if self.restarts() {
            return Some(self.restart_shown());
        }
        Some(if run.own() == Some(&Own::Asks) {
            Capsule {
                sentence: "This app is ready. Restart to update it.".to_owned(),
                ..Capsule::new("Ready").act(Act::Dismiss)
            }
        } else {
            Capsule::new(run.words())
        })
    }

    /// This app's restart, which counts down, waits or has begun.
    fn restart_shown(&self) -> Capsule {
        let Some(stands) = self.updater.versions.stands() else {
            let asks = self.updater.asking() && !self.updater.preparing();
            return Capsule::new(if asks { "Ready" } else { "Restarting…" });
        };
        let (label, short) = waits(stands);
        let counts = stands.counts();
        let sentence = if counts {
            label.clone()
        } else {
            stands.words()
        };
        Capsule {
            short: Some(short),
            sentence,
            act: counts.then_some(Act::Later),
            counts,
            ..Capsule::new(label)
        }
    }

    fn percent(&self) -> Option<i64> {
        let update = self.updater.update()?;
        let percent = update
            .percent
            .filter(|_| update.status == Download::Downloading)?;
        #[expect(clippy::cast_possible_truncation, reason = "0 to 100")]
        let whole = percent.clamp(0.0, 100.0).floor() as i64;
        Some(whole)
    }

    /// The lines of its list: this app, and each machine.
    #[must_use]
    pub fn capsule_lines(&self) -> Vec<Line> {
        let Some(run) = self.run_shown() else {
            return Vec::new();
        };
        let now = self.time();
        let own = self.own_stands().map(|own| self.own_line(&own));
        let steps = run.steps.iter().map(|step| step.line(now));
        own.into_iter().chain(steps).collect()
    }

    /// `localStatusLabel`.
    fn own_line(&self, own: &Own) -> Line {
        let line = |says: &str| Line {
            who: "This app".to_owned(),
            says: says.to_owned(),
            ..Line::default()
        };
        match own {
            Own::Waits if self.updater.is_downloading() => match self.percent() {
                Some(percent) => line(&format!("downloading {percent}%")),
                None => line("downloading"),
            },
            Own::Waits => line("restarts after the servers"),
            Own::Restarts => match self.updater.versions.stands() {
                Some(Stands::In(seconds)) => line(&format!("restarts in {seconds}s")),
                Some(stands) => Line {
                    why: Some(stands.words()),
                    ..line("waiting")
                },
                None if self.updater.asking() && !self.updater.preparing() => line("waiting"),
                None => line("restarting"),
            },
            Own::Asks => Line {
                restarts: true,
                ..line("")
            },
            Own::Done => line("done"),
            Own::Failed(why) => Line {
                failed: true,
                why: Some(why.clone()),
                ..line("failed")
            },
        }
    }

    /// Whether the person sees the foot of the sidebar. In its place there is a message.
    pub(crate) fn shows_the_foot(&self) -> bool {
        self.main().is_some_and(|main| {
            let covered = { self.window.width }
                .is_some_and(|wide| crate::settings_page::covers_threads(main, wide));
            !main.sidebar_hidden && !main.welcome_shown() && !covered
        })
    }
}

impl Run {
    /// When the time of a machine that is at it is another minute.
    pub(super) fn next_minute(&self, now: Millis) -> Option<Millis> {
        let at_it = self.steps.iter().filter(|step| step.status().is_at_it());
        let next = at_it.map(|step| now + MINUTE - (now - step.started).rem_euclid(MINUTE));
        next.min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_said_as_upstream_says_it() {
        // `formatUpdateElapsed` in `updateEverything.logic.ts`.
        for (minutes, said) in [
            (0, "<1m"),
            (1, "1m"),
            (59, "59m"),
            (60, "1h 0m"),
            (135, "2h 15m"),
        ] {
            assert_eq!(elapsed(minutes * MINUTE + 59_000), said);
        }
    }

    #[test]
    fn the_foot_is_drawn_again_when_a_minute_is_over() {
        let mut step = Step::of("one", "One");
        step.itself = Part::Runs;
        step.started = 1_000;
        let mut run = Run {
            steps: vec![step],
            ..Run::default()
        };
        assert_eq!(run.next_minute(1_000), Some(61_000));
        assert_eq!(run.next_minute(61_000), Some(121_000));
        assert_eq!(run.next_minute(60_999), Some(61_000));
        run.steps[0].itself = Part::Done;
        assert_eq!(run.next_minute(61_000), None);
    }
}

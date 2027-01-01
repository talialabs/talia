//! How far the folder of a new thread is: the snapshots of `subscribeWorktreeSetup`, with the web
//! app's words for each step (`WorktreeSetupCard.tsx`).

use serde_json::Value;

use crate::own_words;
use crate::time::{Millis, millis};

/// The whole setup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Pending,
    Running,
    Done,
    Skipped,
    Warning,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stage {
    pub id: String,
    pub status: Status,
    pub started: Option<Millis>,
    pub ended: Option<Millis>,
    pub percent: Option<u64>,
    pub detail: Option<String>,
    /// The newest lines of the setup script.
    pub tail: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    pub thread: String,
    pub phase: Phase,
    pub started: Option<Millis>,
    pub ended: Option<Millis>,
    pub branch: Option<String>,
    pub base: Option<String>,
    /// The setup script's name and command.
    pub script: Option<(String, String)>,
    pub stages: Vec<Stage>,
    pub error: Option<String>,
}

/// One line of the card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub id: String,
    pub words: String,
    pub status: Status,
    pub started: Option<Millis>,
    pub ended: Option<Millis>,
    pub percent: Option<u64>,
    /// What opening the line shows.
    pub body: Option<String>,
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn time(value: &Value) -> Option<Millis> {
    millis(value.as_str()?)
}

impl Setup {
    /// One value of the stream; None when the server has no setup of this thread.
    #[must_use]
    pub fn read(value: &Value) -> Option<Self> {
        let phase = match value["phase"].as_str()? {
            "running" => Phase::Running,
            "done" => Phase::Done,
            "cancelled" => Phase::Cancelled,
            _ => Phase::Failed,
        };
        let stages = value["stages"].as_array().map_or(&[][..], Vec::as_slice);
        let stages = stages.iter().map(|stage| Stage {
            id: text(&stage["id"]).unwrap_or_default(),
            status: match stage["status"].as_str() {
                Some("running") => Status::Running,
                Some("done") => Status::Done,
                Some("skipped") => Status::Skipped,
                Some("warning") => Status::Warning,
                Some("failed") => Status::Failed,
                _ => Status::Pending,
            },
            started: time(&stage["startedAt"]),
            ended: time(&stage["endedAt"]),
            percent: stage["percent"].as_u64(),
            detail: text(&stage["detail"]).map(|text| own_words::said(&text).into_owned()),
            tail: { stage["tail"].as_array().into_iter().flatten() }
                .filter_map(text)
                .collect(),
        });
        let script = &value["setupScript"];
        Some(Self {
            thread: text(&value["threadId"])?,
            phase,
            started: time(&value["startedAt"]),
            ended: time(&value["endedAt"]),
            branch: text(&value["branch"]),
            base: text(&value["baseRef"]),
            script: text(&script["name"]).zip(text(&script["command"])),
            stages: stages.collect(),
            error: text(&value["error"]).map(|text| own_words::said(&text).into_owned()),
        })
    }

    /// The agent has been started; a message sent now waits its turn
    /// (`worktreeSetupAgentStarted`).
    #[must_use]
    pub fn agent_started(&self) -> bool {
        let mut stages = self.stages.iter();
        stages.any(|stage| stage.id == "agent" && stage.status == Status::Done)
    }

    /// Whether it can be cancelled: not before the project is checked, nor once the agent runs.
    #[must_use]
    pub fn cancellable(&self) -> bool {
        let checking = { self.stages.iter() }
            .any(|stage| stage.id == "check-project" && stage.status == Status::Running);
        self.phase == Phase::Running && !self.agent_started() && !checking
    }

    #[must_use]
    pub fn failed_stage(&self) -> bool {
        let mut stages = self.stages.iter();
        stages.any(|stage| stage.status == Status::Failed)
    }

    /// Whether the card is still of interest: once a run has started, a setup that ended well is
    /// gone (`resolveVisibleWorktreeSetup`).
    #[must_use]
    pub fn shown(&self, run_started: bool) -> bool {
        self.phase != Phase::Done || !run_started || self.failed_stage()
    }

    /// Stopped by the user, so that its words say so.
    fn stopped(&self, stage: &Stage) -> bool {
        self.phase == Phase::Cancelled
            && stage.status == Status::Skipped
            && stage.started.is_some()
            && stage.ended == self.ended
    }

    fn words(&self, stage: &Stage) -> String {
        let tense = if self.stopped(stage) {
            3
        } else {
            match stage.status {
                Status::Running => 0,
                Status::Failed => 2,
                _ => 1,
            }
        };
        let pick = |running: &str, done: &str, failed: &str, stopped: &str| {
            [running, done, failed, stopped][tense].to_owned()
        };
        match stage.id.as_str() {
            "check-project" => pick(
                "Checking project and base branch",
                "Checked project and base branch",
                "Couldn't check project and base branch",
                "Stopped checking project and base branch",
            ),
            "fetch" => {
                let base = self.base.as_deref().unwrap_or("base branch");
                pick("Fetching", "Fetched", "Couldn't fetch", "Stopped fetching") + " " + base
            }
            "checkout" => {
                let what = self.branch.as_deref().unwrap_or("files");
                let verb = pick(
                    "Checking out",
                    "Checked out",
                    "Couldn't check out",
                    "Stopped checking out",
                );
                verb + " " + what
            }
            "submodules" => pick(
                "Initializing submodules",
                "Initialized submodules",
                "Couldn't initialize submodules",
                "Stopped initializing submodules",
            ),
            "setup-script" => {
                let verb = pick("Running", "Ran", "Failed", "Stopped running");
                match &self.script {
                    Some((name, _)) => verb + " " + name,
                    None => verb + " setup script",
                }
            }
            _ if tense == 3 => "Stopped starting agent".to_owned(),
            _ => "Starting agent".to_owned(),
        }
    }

    fn body(&self, stage: &Stage) -> Option<String> {
        let blocks = if stage.id == "setup-script" {
            let command = self.script.as_ref().map(|(_, command)| command.clone());
            [command, Some(stage.tail.join("\n")), stage.detail.clone()]
        } else {
            let error = self.error.clone();
            let error = error.filter(|_| stage.status == Status::Failed);
            [stage.detail.clone(), error, None]
        };
        let blocks: Vec<String> = { blocks.into_iter().flatten() }
            .map(|block| block.trim().to_owned())
            .filter(|block| !block.is_empty())
            .collect();
        (!blocks.is_empty()).then(|| blocks.join("\n\n"))
    }

    /// The lines of the card, in order. A setup that went well folds to one line, which opens to
    /// the others.
    #[must_use]
    pub fn lines(&self, open: bool) -> Vec<Line> {
        let shown = self.stages.iter().filter(|stage| {
            stage.id != "agent"
                && stage.status != Status::Pending
                && (stage.status != Status::Skipped || self.stopped(stage))
        });
        let mut lines: Vec<Line> = shown
            .map(|stage| Line {
                id: stage.id.clone(),
                words: self.words(stage),
                status: stage.status,
                started: stage.started,
                ended: stage.ended.or(self.ended),
                percent: stage.percent,
                body: self.body(stage),
            })
            .collect();
        let whole = |id: &str, words: String, status, body| Line {
            id: id.to_owned(),
            words,
            status,
            started: self.started,
            ended: self.ended,
            percent: None,
            body,
        };
        let failed = self.failed_stage();
        if self.phase == Phase::Done && !failed {
            let words = match &self.branch {
                Some(branch) => format!("Set up worktree {branch}"),
                None => "Set up worktree".to_owned(),
            };
            if !open {
                lines.clear();
            }
            lines.insert(0, whole("summary", words, Status::Done, None));
        } else if self.phase == Phase::Failed && !failed {
            let words = "Worktree setup failed".to_owned();
            lines.push(whole("failure", words, Status::Failed, self.error.clone()));
        }
        let agent = self.stages.iter().find(|stage| stage.id == "agent");
        if self.phase == Phase::Running
            && let Some(agent) = agent.filter(|agent| agent.status == Status::Running)
        {
            lines.push(Line {
                id: "agent".to_owned(),
                words: "Starting agent".to_owned(),
                status: Status::Running,
                started: agent.started,
                ended: None,
                percent: None,
                body: None,
            });
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn stage(id: &str, status: &str) -> Value {
        json!({"id": id, "status": status, "startedAt": "2026-12-22T10:00:00.000Z",
            "endedAt": null, "percent": null, "detail": null, "tail": []})
    }

    fn setup(phase: &str, stages: Value) -> Setup {
        let value = json!({"threadId": "t", "phase": phase,
            "startedAt": "2026-12-22T10:00:00.000Z", "endedAt": null, "branch": "talia/lamp",
            "baseRef": "main", "worktreePath": null,
            "setupScript": {"name": "Install", "command": "pnpm i", "terminalId": "x"},
            "stages": stages, "error": "git said no", "sequence": 1});
        Setup::read(&value).expect("a setup")
    }

    fn words(setup: &Setup, open: bool) -> Vec<String> {
        setup
            .lines(open)
            .into_iter()
            .map(|line| line.words)
            .collect()
    }

    #[test]
    fn stages_appear_as_they_start() {
        let running = setup(
            "running",
            json!([
                stage("fetch", "done"),
                stage("checkout", "running"),
                stage("submodules", "skipped"),
                stage("setup-script", "pending"),
                stage("agent", "pending"),
            ]),
        );
        assert_eq!(
            words(&running, false),
            ["Fetched main", "Checking out talia/lamp"]
        );
        assert!(running.cancellable() && running.shown(false));
        let checking = setup("running", json!([stage("check-project", "running")]));
        assert!(!checking.cancellable());
        let started = setup("running", json!([stage("agent", "done")]));
        assert!(!started.cancellable());
        let starting = setup("running", json!([stage("agent", "running")]));
        assert_eq!(words(&starting, false), ["Starting agent"]);
        assert_eq!(Setup::read(&Value::Null), None);
    }

    #[test]
    fn a_setup_that_went_well_folds_and_goes_once_a_run_started() {
        let done = setup(
            "done",
            json!([stage("checkout", "done"), stage("setup-script", "done")]),
        );
        assert_eq!(words(&done, false), ["Set up worktree talia/lamp"]);
        assert_eq!(
            words(&done, true),
            [
                "Set up worktree talia/lamp",
                "Checked out talia/lamp",
                "Ran Install"
            ]
        );
        assert!(done.shown(false));
        assert!(!done.shown(true));
    }

    #[test]
    fn a_failure_keeps_the_reason() {
        let stage_failed = setup("failed", json!([stage("checkout", "failed")]));
        assert_eq!(
            words(&stage_failed, false),
            ["Couldn't check out talia/lamp"]
        );
        assert_eq!(
            stage_failed.lines(false)[0].body.as_deref(),
            Some("git said no")
        );
        let phase_failed = setup("failed", json!([stage("checkout", "done")]));
        assert_eq!(
            words(&phase_failed, false),
            ["Checked out talia/lamp", "Worktree setup failed"]
        );
        assert!(phase_failed.shown(true));
    }
}

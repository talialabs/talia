//! A workflow an agent runs itself (Claude's `Workflow` tool): a subagent of the thread with a
//! plan of phases and the agents in them (`deriveWorkflowGroups`).

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::thread::agent;
use crate::time::{self, Millis};
use crate::wire::{ModelSelection, OptionValue};

pub const STOP: &str = "orchestration.stopWorkflow";

/// Stops a whole workflow of a thread.
#[must_use]
pub fn stop(thread: &str, workflow: &str) -> Value {
    json!({ "threadId": thread, "subagentId": workflow })
}

/// The words begin as a workflow's script does: `export const meta`, after comments only. For
/// a server that does not say which message is one (`isWorkflowScriptMessage`).
#[must_use]
pub fn is_script(words: &str) -> bool {
    let mut rest = words.trim_start();
    loop {
        rest = if let Some(comment) = rest.strip_prefix("//") {
            comment
                .split_once(['\n', '\r', '\u{2028}', '\u{2029}'])
                .map_or("", |(_, rest)| rest)
        } else if let Some(comment) = rest.strip_prefix("/*") {
            match comment.split_once("*/") {
                Some((_, rest)) => rest,
                None => return false,
            }
        } else {
            break;
        }
        .trim_start();
    }
    let mut words = ["export", "const", "meta"].into_iter();
    words.all(|word| {
        let Some(after) = rest.strip_prefix(word) else {
            return false;
        };
        rest = after.trim_start();
        // `meta` ends there; the others have a space after them.
        match word {
            "meta" => !after.starts_with(|next: char| next.is_ascii_alphanumeric() || next == '_'),
            _ => after.starts_with(char::is_whitespace),
        }
    })
}

/// How an agent of a workflow, or the workflow, stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Running,
    Waiting,
    Idle,
    Completed,
    Failed,
    Cancelled,
}

impl State {
    fn read(status: &str) -> Self {
        match status {
            "queued" | "pending" => Self::Pending,
            "waiting" => Self::Waiting,
            "idle" => Self::Idle,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" | "interrupted" => Self::Cancelled,
            _ => Self::Running,
        }
    }

    #[must_use]
    pub fn is_over(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    /// As a row of the thread's subagents says it.
    #[must_use]
    pub fn shown(self) -> agent::State {
        match self {
            Self::Pending => agent::State::Queued,
            Self::Running => agent::State::Running,
            Self::Waiting => agent::State::Waiting,
            Self::Idle => agent::State::Idle,
            Self::Completed => agent::State::Completed,
            Self::Failed => agent::State::Failed,
            Self::Cancelled => agent::State::Stopped,
        }
    }

    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Pending => "not started",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Idle => "idle",
            Self::Completed => "done",
            Self::Failed => "failed",
            Self::Cancelled => "stopped",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub index: u64,
    pub label: String,
    pub state: State,
    pub child_thread: Option<String>,
    /// What it came to, or what it is at.
    pub detail: Option<String>,
    /// What it was asked, and what it came to.
    pub prompt: Option<String>,
    pub result: Option<String>,
    /// What it works with, where the program says.
    pub model: Option<String>,
    pub effort: Option<String>,
    pub speed: Option<String>,
    pub started: Option<Millis>,
    pub ended: Option<Millis>,
    /// A resumed run reused its recorded answer; it did not run again.
    pub cached: bool,
    phase: Option<u64>,
}

impl Member {
    /// How long it has run, or ran (`deriveSubagentElapsedMs`). An idle one says no time.
    #[must_use]
    pub fn elapsed(&self, now: Millis) -> Option<Millis> {
        let started = self.started?;
        let end = if self.state.shown().is_live() {
            now
        } else {
            self.ended?
        };
        Some((end - started).max(0))
    }

    /// The choice its hover card words the effort of (`workflowMemberModelSelection`).
    #[must_use]
    pub fn selection(&self, instance: &str) -> Option<ModelSelection> {
        let option = |id: &str, value: Value| OptionValue {
            id: id.to_owned(),
            value,
        };
        let effort = self.effort.as_deref();
        let effort = effort.map(|effort| option("effort", effort.into()));
        let speed = self.speed.as_deref();
        let speed = speed.map(|speed| option("fastMode", (speed == "fast").into()));
        Some(ModelSelection {
            instance_id: instance.to_owned(),
            model: self.model.clone()?,
            options: effort.into_iter().chain(speed).collect(),
        })
    }

    /// The line under its row (`subagentCardDetail`).
    #[must_use]
    pub fn card(&self) -> Option<String> {
        let result = self.result.as_deref().filter(|_| self.state.is_over());
        agent::card_detail(result.or(self.prompt.as_deref())?)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phase {
    pub index: u64,
    pub title: String,
    pub members: Vec<Member>,
}

impl Phase {
    /// How many of its agents are over.
    #[must_use]
    pub fn settled(&self) -> usize {
        (self.members.iter())
            .filter(|member| member.state.is_over())
            .count()
    }

    #[must_use]
    pub fn running(&self) -> bool {
        self.members.iter().any(|member| !member.state.is_over())
    }

    /// From its first agent's start to now, or to its last one's end (`phaseElapsed`).
    #[must_use]
    pub fn elapsed(&self, now: Millis) -> Option<Millis> {
        let started = self.members.iter().filter_map(|one| one.started).min()?;
        let end = if self.running() {
            now
        } else {
            self.members.iter().filter_map(|one| one.ended).max()?
        };
        Some((end - started).max(0))
    }

    /// `running`, `failed`, `stopped` or `done`.
    #[must_use]
    pub fn word(&self) -> &'static str {
        if self.running() {
            "running"
        } else if (self.members.iter()).any(|member| member.state == State::Failed) {
            "failed"
        } else if (self.members.iter()).any(|member| member.state == State::Cancelled) {
            "stopped"
        } else {
            "done"
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workflow {
    /// The subagent that coordinates it.
    pub id: String,
    pub name: Option<String>,
    pub title: Option<String>,
    pub state: State,
    pub driver: String,
    /// The program that runs it started it; only such a one can be stopped.
    pub native: bool,
    pub child_thread: Option<String>,
    /// The phases that have agents.
    pub phases: Vec<Phase>,
    pub unphased: Vec<Member>,
}

impl Workflow {
    /// A subagent of a thread's projection, if it is a workflow.
    #[must_use]
    pub fn read(subagent: &Value) -> Option<Self> {
        let plan = subagent.get("workflow").filter(|plan| plan.is_object())?;
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let state = State::read(subagent["status"].as_str()?);
        let ended = subagent["completedAt"].as_str().and_then(time::millis);
        let mut members: Vec<Member> = (plan["agents"].as_array().into_iter().flatten())
            .filter_map(|agent| member(agent, state, ended))
            .collect();
        members.sort_by_key(|member| member.index);
        // The declared plan lags the agents: a phase is admitted once something in it starts.
        let mut titles = BTreeMap::new();
        for agent in plan["agents"].as_array().into_iter().flatten() {
            if let Some(index) = agent["phaseIndex"].as_u64() {
                // One that names no title keeps the one an earlier agent gave.
                let title = text(&agent["phaseTitle"]).or_else(|| titles.remove(&index));
                let title = title.unwrap_or_else(|| format!("Phase {}", index + 1));
                titles.insert(index, title);
            }
        }
        for phase in plan["phases"].as_array().into_iter().flatten() {
            if let (Some(index), Some(title)) = (phase["index"].as_u64(), text(&phase["title"])) {
                titles.insert(index, title);
            }
        }
        let phases = titles
            .into_iter()
            .map(|(index, title)| Phase {
                index,
                title,
                members: (members.iter())
                    .filter(|member| member.phase == Some(index))
                    .cloned()
                    .collect(),
            })
            .filter(|phase| !phase.members.is_empty())
            .collect();
        members.retain(|member| member.phase.is_none());
        Some(Self {
            id: text(&subagent["id"])?,
            name: text(&plan["name"]),
            title: text(&subagent["title"]),
            state,
            driver: text(&subagent["driver"]).unwrap_or_default(),
            native: subagent["origin"] == "provider_native",
            child_thread: text(&subagent["childThreadId"]),
            phases,
            unphased: members,
        })
    }

    /// What it is called: its name, else what it does.
    #[must_use]
    pub fn label(&self) -> &str {
        self.name
            .as_deref()
            .or(self.title.as_deref())
            .unwrap_or("Workflow")
    }

    /// The whole run can be stopped now.
    #[must_use]
    pub fn stoppable(&self) -> bool {
        self.state == State::Running && self.native && self.driver == "claudeAgent"
    }

    pub fn members(&self) -> impl Iterator<Item = &Member> {
        (self.phases.iter())
            .flat_map(|phase| &phase.members)
            .chain(&self.unphased)
    }

    /// `2 agents · 1 working · 1 done`, as the opening of its thread says it.
    #[must_use]
    pub fn tally(&self) -> Option<String> {
        let count = self.members().count();
        if count == 0 {
            return None;
        }
        let of = |wanted: &dyn Fn(State) -> bool| {
            self.members().filter(|member| wanted(member.state)).count()
        };
        let parts = [
            (of(&|state| !state.is_over()), "working"),
            (of(&|state| state == State::Completed), "done"),
            (of(&|state| state == State::Failed), "failed"),
            (of(&|state| state == State::Cancelled), "stopped"),
        ];
        let parts: Vec<String> = (parts.into_iter())
            .filter(|(count, _)| *count > 0)
            .map(|(count, word)| format!("{count} {word}"))
            .collect();
        let agents = if count == 1 { "agent" } else { "agents" };
        Some(format!("{count} {agents} · {}", parts.join(" · ")))
    }
}

fn member(agent: &Value, run: State, run_ended: Option<Millis>) -> Option<Member> {
    let text = |value: &Value| value.as_str().map(str::to_owned);
    let own = agent["state"].as_str()?;
    // A run that is over took its unfinished agents with it.
    let state = if matches!(own, "queued" | "running") && run.is_over() {
        run
    } else if agent["stopped"] == true {
        State::Cancelled
    } else {
        State::read(own)
    };
    let started = agent["startedAt"].as_i64();
    let ended = state
        .is_over()
        .then(|| {
            let ran = started.zip(agent["durationMs"].as_i64());
            (agent["completedAt"].as_i64())
                .or_else(|| ran.map(|(start, length)| start + length))
                .or(run_ended)
        })
        .flatten();
    let detail = if state.is_over() {
        text(&agent["result"])
    } else {
        text(&agent["prompt"])
    };
    Some(Member {
        index: agent["index"].as_u64()?,
        label: text(&agent["label"])?,
        state,
        child_thread: text(&agent["childThreadId"]),
        detail: detail.map(|detail| {
            let words: Vec<&str> = detail.split_whitespace().collect();
            words.join(" ").replace('`', "")
        }),
        started,
        ended,
        cached: agent["cached"] == true,
        prompt: text(&agent["prompt"]),
        result: text(&agent["result"]),
        model: text(&agent["model"]),
        effort: text(&agent["effort"]),
        speed: text(&agent["speed"]),
        phase: agent["phaseIndex"].as_u64(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_stand_in_their_phases_and_end_with_the_run() {
        let mut subagent = json!({"id": "n1", "status": "running", "driver": "claudeAgent",
        "origin": "provider_native", "title": "Review", "childThreadId": "t2",
        "workflow": {"name": "parity-review", "phases": [{"index": 0, "title": "Read"}],
            "agents": [
                {"index": 1, "label": "judge", "state": "queued", "phaseIndex": 1},
                {"index": 0, "label": "read", "state": "completed", "phaseIndex": 0,
                 "startedAt": 1000, "durationMs": 500, "result": "two\n `words`"},
            ]}});
        let workflow = Workflow::read(&subagent).unwrap();
        assert!(workflow.stoppable());
        let titles: Vec<&str> = (workflow.phases.iter())
            .map(|phase| phase.title.as_str())
            .collect();
        assert_eq!(titles, ["Read", "Phase 2"]);
        assert_eq!(workflow.phases[0].members[0].ended, Some(1500));
        assert_eq!(
            workflow.phases[0].members[0].detail.as_deref(),
            Some("two words")
        );
        assert_eq!(workflow.phases[1].word(), "running");
        assert_eq!(
            workflow.tally().as_deref(),
            Some("2 agents · 1 working · 1 done")
        );

        subagent["status"] = "interrupted".into();
        let workflow = Workflow::read(&subagent).unwrap();
        assert!(!workflow.stoppable());
        assert_eq!(workflow.phases[1].members[0].state, State::Cancelled);
        assert_eq!(workflow.phases[1].word(), "stopped");

        subagent["workflow"] = Value::Null;
        assert!(Workflow::read(&subagent).is_none());
    }

    #[test]
    fn a_script_is_told_by_how_it_begins() {
        for words in [
            "export const meta = {}",
            "  // a\n/* b\n */\n export  const\nmeta={name: 'x'}",
        ] {
            assert!(is_script(words), "{words}");
        }
        for words in [
            "Please export const meta",
            "export const metadata = {}",
            "exportconst meta",
            "/* export const meta",
        ] {
            assert!(!is_script(words), "{words}");
        }
    }
}

//! The subagents in the card's "Lineage": those at work with their Stop, and the earlier ones. The
//! rows are those the list of threads holds and the thread's own records of them; nothing is read
//! for them.

use std::cmp::Reverse;
use std::collections::HashSet;

use talia_native_client::thread::agent::{Remote, State as Doing};
use talia_native_client::thread::agent_model;
use talia_native_client::thread::panel::{self, Elsewhere, Line, Target};
use talia_native_client::time::Millis;
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Call, commands, commits};

use super::{FIRST, PAGE};
use crate::app::Main;
use crate::app::notices::Notice;
use crate::app::right::Surface;

/// One subagent, as the card shows it.
pub struct Agent {
    /// What the panel calls it too.
    pub key: String,
    /// Its own thread here.
    pub thread: Option<String>,
    /// Where its thread is, when that is a linked environment.
    pub remote: Option<Remote>,
    pub title: String,
    pub driver: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// How it is doing, in words.
    pub status: &'static str,
    pub running: bool,
    pub failed: bool,
    /// When it began, and ended where it has; none for one whose time is not said.
    pub times: Option<(Millis, Option<Millis>)>,
    pub stop: Option<Target>,
    /// It is not over.
    active: bool,
    created: Option<Millis>,
}

/// Those at work, or the earlier ones: all of them, and how many of them are shown.
#[derive(Default)]
pub struct Group {
    pub rows: Vec<Agent>,
    pub shown: usize,
}

#[derive(Default)]
pub struct Agents {
    pub active: Group,
    pub previous: Group,
    /// "Previous agents" is open.
    pub previous_open: bool,
    /// How many of the earlier ones failed.
    pub failed: usize,
    /// How many are still making their threads.
    pub preparing: usize,
    /// The thread of the one that is being stopped.
    pub stopping: Option<String>,
    /// A workflow or a subagent is being stopped: no other is meanwhile.
    pub busy: bool,
}

impl Agents {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.active.rows.is_empty() && self.previous.rows.is_empty() && self.preparing == 0
    }

    /// Those the heading says are running.
    #[must_use]
    pub fn running(&self) -> usize {
        self.preparing + self.active.rows.len()
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.running() + self.previous.rows.len()
    }
}

/// A status of the list that is over (`isFinishedAgentStatus`).
fn finished(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "error" | "cancelled" | "interrupted" | "idle" | "rolled_back"
    )
}

impl Main {
    /// Every subagent of the open thread, the newest first.
    fn lineage_rows(&self, elsewhere: &dyn Fn(&Remote) -> Option<Elsewhere>) -> Vec<Agent> {
        let Some(thread) = self.thread() else {
            return Vec::new();
        };
        let lines = self.subagent_lines_with(elsewhere);
        let own =
            |line: &&Line| line.depth == 0 && (line.thread.is_some() || line.remote.is_some());
        let mut rows: Vec<Agent> = (lines.iter().filter(own))
            .map(|line| self.of_line(line))
            .collect();
        // The web app lists every thread under this one, also those the panel keeps under a
        // workflow's row, or leaves out with a run that was taken back.
        let listed: HashSet<&str> = (lines.iter())
            .filter(|line| line.depth == 0)
            .filter_map(|line| line.thread.as_deref())
            .collect();
        let others = self.view.shell.threads.iter().filter(|row| {
            row.kin.agent
                && !row.kin.side_chat
                && row.kin.parent.as_deref() == Some(&thread.id)
                && !listed.contains(row.id.as_str())
        });
        rows.extend(others.map(|row| {
            let status = match row.kin.status.as_str() {
                "rolled_back" => "interrupted",
                status => status,
            };
            let selection = Some(&row.selection);
            let (model, effort) = self.agent_model(Some(&row.provider), "", selection);
            let status_word = talia_native_client::forks::lineage::status_label(status);
            Agent {
                key: format!("thread:{}", row.id),
                thread: Some(row.id.clone()),
                remote: None,
                title: talia_native_client::thread::agent::title(&row.title),
                driver: row.provider.clone(),
                model,
                effort,
                status: status_word,
                running: status_word == "Running",
                failed: status_word == "Failed",
                times: None,
                stop: None,
                active: !finished(status),
                created: row.kin.created,
            }
        }));
        // Those elsewhere after those here, and each the newest first, those without a time last.
        rows.sort_by(|left, right| {
            let at = |one: &Agent| (one.remote.is_some(), Reverse(one.created));
            at(left)
                .cmp(&at(right))
                .then_with(|| left.key.cmp(&right.key))
        });
        rows
    }

    fn of_line(&self, line: &Line) -> Agent {
        let row = line
            .thread
            .as_deref()
            .and_then(|id| self.view.shell.thread(id));
        let record = line.record.as_deref().and_then(|id| {
            let mut all = self.thread()?.subagents.iter();
            all.find(|record| record.id == id)
        });
        // The thread's own selection first, else the record's.
        let selection = { row.map(|row| &row.selection) }
            .or_else(|| record.and_then(|record| record.model_selection.as_ref()));
        let slug = match selection {
            Some(_) => "",
            None => record
                .and_then(|record| record.model.as_deref())
                .unwrap_or(""),
        };
        let provider = row.map(|row| row.provider.as_str());
        let (model, effort) = self.agent_model(provider, slug, selection);
        // A parked agent reads as waiting, not as the time it finished in.
        let parked = record.is_some_and(|record| record.parked == Some(true));
        let shown = line.shown();
        let times = record
            .filter(|_| !parked)
            .and(line.started)
            .filter(|_| line.active || line.completed.is_some())
            .map(|started| (started, line.completed.filter(|_| !line.active)));
        // Only one that the server told of, and that has begun.
        let stop = line.stop.clone().filter(|target| {
            matches!(target, Target::Workflow { .. })
                || record.is_some() && line.started.is_some() && line.active
        });
        Agent {
            key: line.key.clone(),
            thread: line.thread.clone(),
            remote: line.remote.clone(),
            title: line.title.clone(),
            driver: row.map(|row| row.provider.clone()).unwrap_or_default(),
            model,
            effort,
            status: panel::status_label(shown),
            running: shown == Doing::Running || line.remote.is_some() && line.active,
            failed: shown == Doing::Failed,
            times,
            stop,
            active: line.active,
            created: row.and_then(|row| row.kin.created),
        }
    }

    /// The model's short name, and the effort where one was set.
    fn agent_model(
        &self,
        provider: Option<&str>,
        slug: &str,
        selection: Option<&ModelSelection>,
    ) -> (Option<String>, Option<String>) {
        let instance = selection.map(|selection| selection.instance_id.as_str());
        let listed = instance
            .or(provider)
            .and_then(|instance| self.view.catalog.provider(instance));
        let model = agent_model::row_model(listed, slug, selection);
        let effort = selection.and_then(|selection| self.set_effort(selection));
        (model, effort)
    }

    /// The card's subagents.
    pub(super) fn lineage_agents(
        &self,
        elsewhere: &dyn Fn(&Remote) -> Option<Elsewhere>,
    ) -> Agents {
        let Some(thread) = self.thread() else {
            return Agents::default();
        };
        let state = &self.forks.lineage;
        let of = |shown: &Option<(String, usize)>, rows: &[Agent]| {
            let more = { shown.as_ref() }.filter(|(of, _)| *of == thread.id);
            more.map_or(FIRST, |(_, shown)| *shown).min(rows.len())
        };
        let (active, previous): (Vec<Agent>, Vec<Agent>) =
            (self.lineage_rows(elsewhere).into_iter()).partition(|one| one.active);
        let preparing = (thread.subagents.iter())
            .filter(|record| {
                record.child_thread_id.is_none()
                    && record.remote_child.is_none()
                    && record.status == "running"
            })
            .count();
        Agents {
            failed: previous.iter().filter(|one| one.failed).count(),
            previous_open: state.previous_open.as_deref() == Some(&thread.id),
            active: Group {
                shown: of(&state.more_active, &active),
                rows: active,
            },
            previous: Group {
                shown: of(&state.more_previous, &previous),
                rows: previous,
            },
            preparing,
            stopping: state.stopping.clone(),
            busy: state.stopping.is_some() || self.stopping_workflow().is_some(),
        }
    }

    pub fn toggle_previous_agents(&mut self) {
        let thread = self.thread_id().map(str::to_owned);
        let state = &mut self.forks.lineage;
        state.previous_open = if state.previous_open == thread {
            None
        } else {
            thread
        };
    }

    /// "Show more", or "Show less" when all are there, of those at work or the earlier ones.
    pub fn more_agents(&mut self, previous: bool) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let agents = self.lineage_agents(&|_| None);
        let group = if previous {
            agents.previous
        } else {
            agents.active
        };
        let next = (group.shown < group.rows.len()).then(|| (thread, group.shown + PAGE));
        let state = &mut self.forks.lineage;
        if previous {
            state.more_previous = next;
        } else {
            state.more_active = next;
        }
    }

    /// The Stop of a subagent's row. No other is taken until the server has answered.
    pub fn stop_agent(&mut self, thread: &str, target: &Target) {
        if self.forks.lineage.stopping.is_some() {
            return;
        }
        let Target::Run { id, stop } = target else {
            self.stop_line(target);
            return;
        };
        let command = self.new_id("command");
        let told = commands::stop_subagent(&command, &stop.parent, &stop.run, id);
        let own = stop.own;
        self.forks.lineage.stopping = Some(thread.to_owned());
        self.call(Call::command(told), move |main, answer| {
            main.forks.lineage.stopping = None;
            // Where the server runs it, stopping its thread says what happened.
            if let Err(refusal) = answer
                && !own
            {
                let why = commits::refusal_words(&refusal);
                main.notify(Notice::error("Could not stop subagent").text(why));
            }
        });
        if own {
            self.stop_side(thread);
        }
    }

    /// When the card next reads differently by itself: a running agent's time counts.
    pub(crate) fn lineage_changes_at(&self, now: Millis) -> Option<Millis> {
        if self.details_hidden || !self.card_shows("lineage") {
            return None;
        }
        let counts = self.lineage_rows(&|_| None);
        let counts = counts.iter().any(|one| one.active && one.times.is_some());
        counts.then(|| now - now % 1_000 + 1_000)
    }

    /// The button to the panel "Subagents", and whether that is open.
    pub(super) fn lineage_panel(&self) -> Option<bool> {
        let open = self.surface() == Some(&Surface::Subagents);
        (open || self.has_subagents()).then_some(open)
    }

    pub fn toggle_lineage_panel(&mut self) {
        if self.surface() == Some(&Surface::Subagents) {
            self.close_surface(&Surface::Subagents.id());
        } else {
            self.open_surface(Surface::Subagents);
        }
    }
}

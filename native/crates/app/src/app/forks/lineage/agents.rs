//! The subagents in the card's "Lineage": those at work with their Stop, and the earlier ones. The
//! rows are those of the panel "Subagents", and, as in the web app, those it leaves out: the
//! threads of the list, the archived ones, and what the thread's records know of a child that is
//! in neither.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use talia_native_client::forks::lineage::Kin;
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::agent::{self, Record, Remote, State as Doing};
use talia_native_client::thread::agent_model::{self, Place};
use talia_native_client::thread::panel::{self, Elsewhere, Line, Target};
use talia_native_client::time::{Millis, millis};
use talia_native_client::wire::ModelSelection;
use talia_native_client::{Call, commands, commits};

use super::{Archived, FIRST, Named, PAGE};
use crate::agent_sign::{self, Account, Kept};
use crate::app::Main;
use crate::app::fold::place;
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
    /// Which account that is, where the logo alone does not say; none of one that is elsewhere.
    pub account: Option<Kept>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// How it is doing, in words.
    pub status: &'static str,
    pub running: bool,
    pub failed: bool,
    /// When it began, and ended where it has; none for one whose time is not said.
    pub times: Option<(Millis, Option<Millis>)>,
    pub stop: Option<Target>,
    /// It has a hover card: the thread has a record of it, and it is not elsewhere.
    pub has_card: bool,
    /// That card, only from [`Main::lineage_row`]: what an agent said is long, and the list is made
    /// anew with every view.
    pub card: Option<Card>,
    /// It is not over.
    active: bool,
    created: Option<Millis>,
}

/// What the hover card of a row says beside its title and time (`SubagentTooltipContent`).
pub struct Card {
    pub model: String,
    /// The sign and the word of what it was asked to run with.
    pub speed: Option<agent_model::Speed>,
    pub effort: Option<String>,
    pub state: Doing,
    pub word: &'static str,
    /// Where it works, if that is not where this thread does.
    pub places: Vec<String>,
    pub preview: Option<String>,
}

/// Those at work, or the earlier ones: all of them, and how many of them are shown.
#[derive(Default)]
pub struct Group {
    pub rows: Vec<Agent>,
    pub shown: usize,
}

#[derive(Default)]
pub struct Agents {
    /// The thread they are under.
    pub of: std::sync::Arc<str>,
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

/// One at rest that waits to be spoken to again.
fn shown_of(record: &Record) -> Doing {
    match panel::status(&record.status) {
        Doing::Idle if record.parked == Some(true) => Doing::Waiting,
        state => state,
    }
}

impl Main {
    /// Every subagent of the open thread, the newest first; the one with the key `carded` with its
    /// hover card.
    fn lineage_rows(
        &self,
        elsewhere: &dyn Fn(&Remote) -> Option<Elsewhere>,
        carded: Option<&str>,
    ) -> Vec<Agent> {
        let Some(thread) = self.thread() else {
            return Vec::new();
        };
        let lines = self.subagent_lines_with(elsewhere);
        let own =
            |line: &&Line| line.depth == 0 && (line.thread.is_some() || line.remote.is_some());
        let mut rows: Vec<Agent> = (lines.iter().filter(own))
            .map(|line| self.of_line(line, carded))
            .collect();
        // The web app lists every thread under this one, also those the panel keeps under a
        // workflow's row, or leaves out with a run that was taken back.
        let listed: HashSet<&str> = (lines.iter())
            .filter(|line| line.depth == 0)
            .filter_map(|line| line.thread.as_deref())
            .collect();
        let under =
            |kin: &Kin| kin.agent && !kin.side_chat && kin.parent.as_deref() == Some(&thread.id);
        let others = self
            .view
            .shell
            .threads
            .iter()
            .filter(|row| under(&row.kin) && !listed.contains(row.id.as_str()));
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
                driver: agent_sign::driver(self, &row.provider).to_owned(),
                account: self.kept_account(&row.provider),
                model,
                effort,
                status: status_word,
                running: status_word == "Running",
                failed: status_word == "Failed",
                times: None,
                stop: None,
                has_card: false,
                card: None,
                active: !finished(status),
                created: row.kin.created,
            }
        }));
        let unlisted = |id: &str| !listed.contains(id) && self.view.shell.thread(id).is_none();
        let archived: HashMap<&str, &Archived> = (self.forks.lineage.archived.iter())
            .map(|one| (one.id.as_str(), one))
            .collect();
        let records: Vec<&Record> = thread.subagents.iter().map(AsRef::as_ref).collect();
        let latest = panel::latest(&records);
        rows.extend(
            (latest.iter())
                .filter(|(child, _)| unlisted(child))
                .map(|(child, record)| {
                    self.of_record(child, record, archived.get(child).copied(), carded)
                }),
        );
        let unrecorded = archived.values().filter(|one| {
            under(&one.kin) && unlisted(&one.id) && !latest.contains_key(one.id.as_str())
        });
        rows.extend(unrecorded.map(|one| {
            let status = match one.kin.status.as_str() {
                "rolled_back" => "interrupted",
                status => status,
            };
            let instance = one.selection.instance_id.as_str();
            let (model, effort) = self.agent_model(Some(instance), "", Some(&one.selection));
            let status_word = talia_native_client::forks::lineage::status_label(status);
            Agent {
                key: format!("thread:{}", one.id),
                thread: Some(one.id.clone()),
                remote: None,
                title: agent::title(&one.title),
                driver: agent_sign::driver(self, instance).to_owned(),
                account: self.kept_account(instance),
                model,
                effort,
                status: status_word,
                running: status_word == "Running",
                failed: status_word == "Failed",
                times: None,
                stop: None,
                has_card: false,
                card: None,
                active: !finished(status),
                created: one.kin.created,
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

    fn kept_account(&self, instance: &str) -> Option<Kept> {
        agent_sign::plain(&self.catalog().list, instance).map(Account::keep)
    }

    fn of_line(&self, line: &Line, carded: Option<&str>) -> Agent {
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
        let child = line.thread.as_deref();
        let known = record.filter(|_| line.remote.is_none());
        let of_card = known.filter(|_| carded == Some(line.key.as_str()));
        let card = of_card.map(|record| {
            let archived =
                { self.forks.lineage.archived.iter() }.find(|one| Some(one.id.as_str()) == child);
            self.card_of(record, shown, row.map(AsRef::as_ref), archived)
        });
        Agent {
            has_card: known.is_some(),
            card,
            key: line.key.clone(),
            thread: line.thread.clone(),
            remote: line.remote.clone(),
            title: line.title.clone(),
            driver: provider.map_or_else(String::new, |instance| {
                agent_sign::driver(self, instance).to_owned()
            }),
            account: provider.and_then(|instance| self.kept_account(instance)),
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

    /// A child that is neither on the panel nor in the list: archived, or at rest and left out.
    fn of_record(
        &self,
        child: &str,
        record: &Record,
        archived: Option<&Archived>,
        carded: Option<&str>,
    ) -> Agent {
        let key = format!("thread:{child}");
        let card = (carded == Some(key.as_str()))
            .then(|| self.card_of(record, shown_of(record), None, archived));
        let state = panel::status(&record.status);
        let shown = shown_of(record);
        let selection = { archived.map(|one| &one.selection) }.or(record.model_selection.as_ref());
        let slug = match selection {
            Some(_) => "",
            None => record.model.as_deref().unwrap_or(""),
        };
        let instance = selection
            .map(|selection| selection.instance_id.as_str())
            .or(record.provider_instance_id.as_deref());
        let (model, effort) = self.agent_model(instance, slug, selection);
        let named = match self.forks.lineage.named.get(child) {
            Some(Named::Title(title)) => Some(title.as_str()),
            _ => None,
        };
        let title = { archived.map(|one| one.title.as_str()) }
            .or(record.title.as_deref())
            .or(named);
        let at = |time: &Option<String>| time.as_deref().and_then(millis);
        let times = { at(&record.started_at) }
            .filter(|_| record.parked != Some(true))
            .zip(at(&record.completed_at))
            .map(|(from, to)| (from, Some(to)));
        Agent {
            key,
            thread: Some(child.to_owned()),
            remote: None,
            title: title.map_or_else(|| child.to_owned(), agent::title),
            driver: record.driver.clone(),
            account: instance.and_then(|instance| self.kept_account(instance)),
            model,
            effort,
            status: panel::status_label(shown),
            running: shown == Doing::Running,
            failed: shown == Doing::Failed,
            times,
            stop: None,
            has_card: true,
            card,
            active: state.is_live(),
            created: archived.and_then(|one| one.kin.created),
        }
    }

    fn card_of(
        &self,
        record: &Record,
        state: Doing,
        row: Option<&ThreadRow>,
        archived: Option<&Archived>,
    ) -> Card {
        // What the app's own subagent is set to is its thread's; a provider's says only what its
        // record does (`LineageSubagentTooltip`).
        let own = (record.origin == "app_owned")
            .then(|| {
                row.map(|row| &row.selection)
                    .or_else(|| archived.map(|one| &one.selection))
            })
            .flatten();
        let selection = own.or(record.model_selection.as_ref());
        let instance = (own.map(|own| own.instance_id.as_str()))
            .or(record.provider_instance_id.as_deref())
            .or_else(|| selection.map(|selection| selection.instance_id.as_str()))
            .unwrap_or_default();
        let said = agent_model::hover(
            self.view.catalog.provider(instance),
            instance,
            record.model.as_deref().unwrap_or_default(),
            selection,
        );
        let places = self.thread_row().map_or_else(Vec::new, |own| {
            if let Some(row) = row {
                return agent_model::elsewhere(place(own), place(row));
            }
            let Some(one) = archived else {
                return Vec::new();
            };
            let projects = &self.view.shell.projects;
            let project = projects.iter().find(|project| project.id == one.project);
            let root = project.map_or("", |project| project.workspace_root.as_str());
            let there = Place {
                project: &one.project,
                project_title: project.map_or("", |project| project.title.as_str()),
                folder: one.worktree.as_deref().unwrap_or(root),
                branch: one.branch.as_deref(),
                worktree: one.worktree.is_some(),
            };
            agent_model::elsewhere(place(own), there)
        });
        Card {
            model: said.model,
            speed: said.speed,
            effort: said.effort,
            state,
            word: agent_model::hover_state(state, record.status == "interrupted"),
            places,
            preview: agent_model::preview(
                state.is_over(),
                record.result.as_deref().unwrap_or_default(),
                record.progress.as_deref().unwrap_or_default(),
            ),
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

    /// The row whose hover card is up.
    #[must_use]
    pub fn lineage_row(&self, key: &str) -> Option<Agent> {
        self.lineage_rows(&|_| None, Some(key))
            .into_iter()
            .find(|one| one.key == key)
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
            (self.lineage_rows(elsewhere, None).into_iter()).partition(|one| one.active);
        let preparing = (thread.subagents.iter())
            .filter(|record| {
                record.child_thread_id.is_none()
                    && record.remote_child.is_none()
                    && record.status == "running"
            })
            .count();
        Agents {
            of: thread.id.as_str().into(),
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
        if self.details_hidden() || !self.card_shows("lineage") {
            return None;
        }
        // The rows are much to put together, and none counts without a run that is under way.
        let live = |status: &str| panel::status(status).is_live();
        let thread = self.thread()?;
        let runs = thread.subagents.iter().any(|one| live(&one.status)) || {
            self.view.shell.threads.iter()
        }
        .any(|row| row.kin.agent && live(&row.kin.status));
        if !runs {
            return None;
        }
        let counts = self.lineage_counts();
        debug_assert_eq!(counts, {
            let rows = self.lineage_rows(&|_| None, None);
            rows.iter().any(|one| one.active && one.times.is_some())
        });
        counts.then(|| now - now % 1_000 + 1_000)
    }

    /// Whether the time of any of [`Self::lineage_rows`] goes on, without putting them together:
    /// this is asked at every turn of the app, and they are drawn far less often.
    fn lineage_counts(&self) -> bool {
        let Some(thread) = self.thread() else {
            return false;
        };
        let lines = self.subagent_lines_with(&|_| None);
        let parked = |id: &str| {
            let record = thread.subagents.iter().find(|record| record.id == id);
            record.is_none_or(|record| record.parked == Some(true))
        };
        let mut own = { lines.iter() }
            .filter(|line| line.depth == 0 && (line.thread.is_some() || line.remote.is_some()));
        if own.any(|line| {
            let record = line.record.as_deref();
            line.active && line.started.is_some() && record.is_some_and(|id| !parked(id))
        }) {
            return true;
        }
        // One at work that is on no line says its time once it has an end, as `of_record` has it.
        let ended = |record: &Record| {
            let said = |time: &Option<String>| time.as_deref().and_then(millis).is_some();
            panel::status(&record.status).is_live()
                && record.parked != Some(true)
                && said(&record.started_at)
                && said(&record.completed_at)
        };
        if !thread.subagents.iter().any(|record| ended(record)) {
            return false;
        }
        let records: Vec<&Record> = thread.subagents.iter().map(AsRef::as_ref).collect();
        panel::latest(&records).iter().any(|(child, record)| {
            let on_line = |line: &Line| line.depth == 0 && line.thread.as_deref() == Some(*child);
            ended(record) && !lines.iter().any(on_line) && self.view.shell.thread(child).is_none()
        })
    }

    /// The button to the panel "Subagents", and whether that is open.
    pub(super) fn lineage_panel(&self) -> Option<bool> {
        let open = self.in_sight(&Surface::Subagents);
        (open || self.has_subagents()).then_some(open)
    }

    /// "Open subagents in panel", or "Close right panel": the whole panel goes, and its tabs stay.
    pub fn toggle_lineage_panel(&mut self) {
        if !self.in_sight(&Surface::Subagents) {
            self.open_surface(Surface::Subagents);
            return;
        }
        self.toggle_side_tabs();
        // One that was moved out of the panel has no panel to close.
        if self.in_sight(&Surface::Subagents) {
            self.close_surface(&Surface::Subagents.id());
        }
    }
}

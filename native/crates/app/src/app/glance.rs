//! What a row of the thread list says at a glance beyond its word: its pull request, its issues and
//! its running terminals. What the server has to be asked for them, and what a press does.

use std::collections::HashMap;

use talia_native_client::Call;
use talia_native_client::glance::Link;
use talia_native_client::glance::marks::{
    Badge, IssueBadge, SUMMARY, SUMMARY_EVERY, State as PullState, Summary, issue_badge,
};
use talia_native_client::issues::IssueState;
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::time::Millis;

pub mod card;

use super::issues::id as issue_id;
use super::right::Surface;
use crate::app::Main;

/// So many rows of the open shelves are asked about: they come after all others in the list.
const SHELF_ASKED: usize = 30;

#[derive(Default)]
pub struct State {
    /// By project and pull request: what the host answered, and when it was asked.
    pulls: HashMap<String, (Millis, Option<Summary>)>,
    card: card::Card,
    pub(crate) editor: crate::app::row_layout::Editor,
}

/// The marks of one row.
#[derive(Clone, Debug, Default, Hash, PartialEq, Eq)]
pub struct Marks {
    pub pull: Option<Badge>,
    pub issues: Option<IssueBadge>,
    /// Terminals of the thread that run something.
    pub terminals: usize,
}

fn pull_key(project: &str, repository: &str, number: u64) -> String {
    format!("{project}\n{repository}#{number}")
}

impl Main {
    #[must_use]
    pub fn row_marks(&self, row: &ThreadRow) -> Marks {
        let pulls = &row.glance.pull;
        let answered = pulls.branch.as_ref().and_then(|branch| {
            let key = pull_key(&row.project_id, &branch.repository, branch.number);
            self.glance.pulls.get(&key)?.1.as_ref()
        });
        let states: Vec<Option<&IssueState>> = { row.issues.iter() }
            .map(|link| self.issue_state(&issue_id(&link.reference())))
            .collect();
        Marks {
            pull: pulls.badge(answered),
            issues: issue_badge(&row.issues, &states),
            terminals: self.running_terminals(&row.id).count(),
        }
    }

    /// Takes an answer about the branch's pull request, as if the server had given it.
    pub fn set_pull_summary(&mut self, project: &str, repository: &str, number: u64, it: Summary) {
        let key = pull_key(project, repository, number);
        self.glance.pulls.insert(key, (Millis::MAX / 2, Some(it)));
    }

    /// Asks what the rows that are drawn need and nobody has, but for their issues
    /// (`issue_watch`). Returns when to look again.
    pub fn glance_tick(&mut self, now: Millis) -> Option<Millis> {
        self.drafts_tick();
        if !self.view.shell.loaded || Link::of(&self.view.connection).is_some() {
            return None;
        }
        self.follow_terminals();
        let mut shelved = 0;
        let rows: Vec<_> = { self.view.shell.threads.iter() }
            .filter(|row| row.section != Section::Unlisted && self.in_scope(&row.project_id))
            .filter(|row| {
                if !matches!(row.section, Section::Snoozed | Section::Settled) {
                    return true;
                }
                // A closed shelf shows the open thread's row.
                if self.stays_on_shelf(row.section, &row.id) {
                    return true;
                }
                let drawn = self.shelf_open_here(row.section) && shelved < SHELF_ASKED;
                shelved += usize::from(drawn);
                drawn
            })
            .cloned()
            .collect();
        let mut due = None;
        for row in rows {
            if let Some(branch) = &row.glance.pull.branch {
                let key = pull_key(&row.project_id, &branch.repository, branch.number);
                let held = self.glance.pulls.get(&key);
                let merged = held.is_some_and(|(_, summary)| {
                    summary
                        .as_ref()
                        .is_some_and(|it| it.state == PullState::Merged)
                });
                let stale = held.is_none_or(|&(at, _)| now - at >= SUMMARY_EVERY);
                if !merged && stale {
                    let payload = branch.payload(&row.project_id);
                    let last = held.and_then(|(_, summary)| summary.clone());
                    self.glance.pulls.insert(key.clone(), (now, last));
                    let asked = key.clone();
                    self.call(Call::read(SUMMARY, payload), move |main, answer| {
                        // A refusal leaves the last answer; the next look asks again.
                        let found = answer.ok().as_ref().and_then(Summary::read);
                        if let (Some(found), Some(held)) =
                            (found, main.glance.pulls.get_mut(&asked))
                        {
                            held.1 = Some(found);
                        }
                    });
                }
                if !merged {
                    let asked = self.glance.pulls.get(&key).map(|&(at, _)| at);
                    let next = asked.map(|at| at + SUMMARY_EVERY);
                    due = [due, next].into_iter().flatten().min();
                }
            }
        }
        due.filter(|&due| due > now)
    }

    /// A press on the pull request of a row: the thread, with its page beside it, or with the list
    /// of all that is linked to it where the badge stands for several.
    pub fn open_row_pull(&mut self, thread: &str) {
        let Some(row) = self.view.shell.thread(thread).cloned() else {
            return;
        };
        let Some(badge) = self.row_marks(&row).pull else {
            return;
        };
        self.open_thread(thread);
        if badge.several {
            self.open_pulls();
            return;
        }
        let target = badge.target;
        let surface = Surface::PullRequest {
            project: None,
            host: target.host,
            repository: target.repository,
            number: target.number,
        };
        self.open_surface_of(thread, &surface, None);
    }

    /// A press on the issues of a row: the thread, with the list of all that is linked to it beside
    /// it, as for one issue too (`ThreadLinkedIssueBadgeControl`).
    pub fn open_row_issue(&mut self, thread: &str) {
        if self.view.shell.thread(thread).is_none() {
            return;
        }
        self.open_thread(thread);
        self.open_pulls();
    }

    /// A press on the terminal of a row: the thread, with the first that runs beside it.
    pub fn open_row_terminal(&mut self, thread: &str) {
        let Some(first) = self.running_terminals(thread).next().map(str::to_owned) else {
            return;
        };
        self.open_thread(thread);
        self.show_terminal(&first);
    }
}

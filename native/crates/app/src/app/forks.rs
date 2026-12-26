//! Forking a thread, and quoting a selection into a reply: the state, and what changes it.

use std::collections::HashSet;

use talia_native_client::Call;
use talia_native_client::forks::{self, Point};
use talia_native_client::thread::Item;

use super::*;

mod lineage;
mod side;
mod subagents;

pub use lineage::{Agent, Agents, Card, Group, Line, Merge, Parent, Section};
pub(crate) use side::apply;
pub use side::{Chat, SideLine};

#[derive(Default)]
pub struct State {
    lineage: lineage::State,
    side: side::State,
    panel: subagents::Shown,
    /// The answers whose fork the server is making.
    under_way: HashSet<String>,
    /// A fork the server has made: the thread it was asked for in, and the new one, which the list
    /// does not have yet.
    arriving: Option<(String, String)>,
}

impl Main {
    /// Where "Fork from this response" would start, if it is offered under this answer.
    fn fork_point(&self, item: &Item) -> Option<Point> {
        forks::point(self.thread()?, item)
    }

    /// Whether an answer has the button, and whether its fork is under way.
    pub(super) fn fork_button(&self, item: &Item) -> Option<bool> {
        self.fork_point(item)?;
        Some(self.forks.under_way.contains(&item.id))
    }

    /// The last answer of the open thread that can be forked from.
    #[must_use]
    pub(super) fn latest_fork(&self) -> Option<String> {
        let mut items = self.thread()?.items.iter().rev();
        let found = items.find(|item| self.fork_point(item).is_some())?;
        Some(found.id.clone())
    }

    /// `/fork`: the thread forked from its last answer. False when there is none to fork from, which
    /// is said.
    pub(super) fn fork_latest(&mut self) -> bool {
        let Some(item) = self.latest_fork() else {
            self.notice = Some("Cannot fork from the last response.".to_owned());
            return false;
        };
        self.fork(&item);
        true
    }

    /// "Fork from this response": a new thread that goes on from that turn, which is opened when
    /// the list has it (`useTimelineRewind`).
    pub fn fork(&mut self, item: &str) {
        if self.forks.under_way.contains(item) {
            return;
        }
        let found = self.thread().and_then(|thread| {
            let found = thread.items.iter().find(|known| known.id == item)?;
            Some((thread.id.clone(), Arc::clone(found)))
        });
        let Some((source, answer)) = found else {
            return;
        };
        let Some(point) = self.fork_point(&answer) else {
            return;
        };
        let Some(title) = self.thread_row().map(|row| row.title.trim().to_owned()) else {
            return;
        };
        let (command, target) = (self.new_id("command"), self.new_id("thread"));
        let payload = forks::fork(&command, &point, &target, &format!("{title} fork"));
        self.forks.under_way.insert(item.to_owned());
        self.refold();
        let item = item.to_owned();
        self.call(Call::command(payload), move |main, answer| {
            main.forks.under_way.remove(&item);
            match answer {
                Err(refusal) if refusal.text.is_empty() => {
                    main.say(Some(&source), "Failed to fork this response.");
                }
                Err(refusal) => main.say(Some(&source), refusal.text),
                // Unless the user has gone elsewhere since.
                Ok(_) if main.thread_id() == Some(&source) => {
                    main.forks.arriving = Some((source, target));
                    main.open_fork();
                }
                Ok(_) => {}
            }
            main.refold();
        });
    }

    /// Goes to the new fork once it is listed.
    pub(super) fn open_fork(&mut self) {
        let Some((source, target)) = &self.forks.arriving else {
            return;
        };
        let Some(pane) = self.pane_of(source) else {
            self.forks.arriving = None;
            return;
        };
        if self.view.shell.thread(target).is_some() {
            let target = target.clone();
            self.forks.arriving = None;
            self.hear_in(pane, |main| main.open_thread(&target));
        }
    }
}

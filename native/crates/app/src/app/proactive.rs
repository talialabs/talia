//! The panels that open by themselves: what the pane's thread has just come by, put to
//! [`talia_native_client::proactive`], and what that says to open, shown without the keyboard.

use std::sync::Arc;

use talia_native_client::proactive::{Offers, Open, Seen, Watch, KEY};
use talia_native_client::thread::RunStatus;
use talia_native_client::thread_pulls;

use super::Main;
use super::right::Surface;

impl Main {
    /// Looks at the thread of a pane with a conversation, and opens what is new in it.
    pub(super) fn open_panels_unasked(&mut self) {
        let Some(view) = self.thread().filter(|thread| thread.loaded) else {
            return;
        };
        let (id, runs) = (view.id.clone(), Arc::clone(&view.runs));
        let (turns, subagents) = (Arc::clone(&view.turns), Arc::clone(&view.subagents));
        let links = self.linked_pulls();
        let pulls: Vec<_> = thread_pulls::lines(&links)
            .into_iter()
            .map(|line| line.link)
            .collect();
        let has = self.surfaces_of(&id);
        let running = runs.iter().find(|run| run.status == RunStatus::Running);
        let latest = runs
            .iter()
            .rev()
            .find(|run| !matches!(run.status, RunStatus::Held | RunStatus::RolledBack));
        let mut named: Vec<_> = pulls
            .iter()
            .map(|link| format!("{}/{}#{}", link.host, link.repository, link.number))
            .collect();
        named.sort_unstable();
        let seen = Seen {
            thread: &id,
            running: running.map(|run| run.id.as_str()),
            completed: latest
                .filter(|run| run.status == RunStatus::Completed)
                .map(|run| run.id.as_str()),
            turns: &turns,
            subagents: subagents.iter().map(|agent| agent.id.as_str()).collect(),
            subagents_active: subagents.iter().any(|agent| {
                matches!(
                    &*agent.status,
                    "pending" | "preparing" | "running" | "waiting"
                )
            }),
            pulls: named,
            beside: self.panels_beside(&has),
            reading: self.shows_beside(|surface| {
                matches!(
                    surface,
                    Surface::Diff | Surface::PullRequests | Surface::PullRequest { .. }
                )
            }),
        };
        let has = |open: Open| {
            has.iter().any(|surface| match open {
                Open::Subagents => *surface == Surface::Subagents,
                Open::Pulls => *surface == Surface::PullRequests,
                Open::Pull => matches!(surface, Surface::PullRequest { .. }),
                Open::Diff => *surface == Surface::Diff,
            })
        };
        // Off: the thread is watched all the same, and nothing counts as offered.
        let on = self.device().value(KEY) == true;
        let mut unused = Offers::default();
        let mut watch: Option<Watch> = self.panels_watch.take();
        let offers = if on {
            &mut self.panels_offered
        } else {
            &mut unused
        };
        let open = offers.look(&mut watch, &seen, has);
        self.panels_watch = watch;
        let Some(open) = open.filter(|_| on) else {
            return;
        };
        let surface = match (open, pulls.first()) {
            (Open::Subagents, _) => Surface::Subagents,
            (Open::Pulls, _) => Surface::PullRequests,
            (Open::Pull, Some(link)) => Surface::PullRequest {
                project: None,
                host: Some(link.host.clone()),
                repository: link.repository.clone(),
                number: link.number,
            },
            (Open::Pull, None) => return,
            (Open::Diff, _) => {
                self.scope_of_the_start(id.clone());
                Surface::Diff
            }
        };
        self.reveal_tab_of(&id, &surface);
        self.look_at_surface(&id, &surface);
        let beside = self.panels_beside(&self.surfaces_of(&id));
        Offers::opened(&mut self.panels_watch, beside);
    }

    /// What is open beside the pane's thread, and which of it is on the screen.
    fn panels_beside(&self, has: &[Surface]) -> String {
        let mut all: Vec<_> = has
            .iter()
            .map(|surface| {
                let shown = self.shows_beside(|one| one == surface);
                format!("{}{}", surface.id(), if shown { "*" } else { "" })
            })
            .collect();
        all.sort_unstable();
        all.join(" ")
    }
}

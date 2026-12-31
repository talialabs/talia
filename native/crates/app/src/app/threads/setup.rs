//! How far the folder of the open thread is, while a new worktree is made and set up
//! (`useWorktreeSetup`).

use crate::app::notices::Notice;
use std::collections::HashSet;

use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::thread::Kind;
use talia_native_client::threads::setup::{Phase, Setup, Status};
use talia_native_client::threads::{self as start};
use talia_native_client::time::Millis;
use talia_native_client::{Call, Follow, News};

use super::Stage;
use crate::app::Main;

/// The stream of one thread's setup.
pub struct Watch {
    thread: String,
    number: u64,
    setup: Option<Setup>,
    /// It was started here with a new worktree, of which the server may not have told yet.
    asked: bool,
    /// The branch the worktree starts from, in words.
    from: Option<String>,
    /// The lines of the card that are open.
    pub open: HashSet<String>,
    /// Counts what changed, so that the row with the card is drawn again.
    pub revision: u64,
}

impl Main {
    /// Follows the setup of the open thread, when it can have one. What is followed stays while
    /// its thread is open: a setup that failed has no worktree left to tell it by.
    pub(in crate::app) fn watch_setup(&mut self) {
        let watched = self.setup.as_ref().map(|watch| watch.thread.clone());
        let id = self.thread_id().map(str::to_owned);
        let asked = id.as_deref().and_then(|id| self.threads.prepares(id));
        let prepares = asked.is_some();
        let from = asked.and_then(|draft| draft.starts_from.clone());
        if watched.is_some() && watched == id {
            // Asked for once more, after a refusal: maybe from another branch, or in the project's
            // own folder.
            let starts = id.is_some_and(|id| self.threads.starting(&id).is_some());
            if let Some(watch) = self.setup.as_mut().filter(|_| starts) {
                (watch.asked, watch.from) = (prepares, from);
            }
            return;
        }
        if let Some(old) = self.setup.take() {
            self.unfollow(old.number);
        }
        let Some(id) = id else { return };
        let row = self.view.shell.thread(&id);
        let may = row.is_some_and(|row| row.worktree || row.state == ThreadState::Starting);
        if !prepares && !may {
            return;
        }
        let follow = Follow::always("subscribeWorktreeSetup", start::follow_setup(&id));
        let thread = id.clone();
        let number = self.follow(follow, move |main, news| main.heard_setup(&thread, news));
        self.setup = Some(Watch {
            thread: id,
            number,
            setup: None,
            asked: prepares,
            from,
            open: HashSet::new(),
            revision: 0,
        });
    }

    fn heard_setup(&mut self, thread: &str, news: News) {
        let Some(watch) = &mut self.setup else {
            return;
        };
        if watch.thread != thread {
            return;
        }
        let before = (self.setup_failed(), self.setup_goes_first());
        let Some(watch) = &mut self.setup else {
            return;
        };
        match news {
            News::Again => watch.setup = None,
            News::Values(values) => {
                let Some(value) = values.last() else { return };
                let next = Setup::read(value);
                // The server drops a finished setup after a while; the card keeps what it said.
                let held = watch.setup.as_ref();
                if next.is_none() && held.is_some_and(|held| held.phase != Phase::Running) {
                    return;
                }
                watch.setup = next;
                let base = watch.setup.as_ref().and_then(|setup| setup.base.as_ref());
                if let Some(base) = base.filter(|_| watch.from.is_none()) {
                    watch.from = Some(format!("From {base}"));
                }
            }
            News::Ended(_) => return,
        }
        watch.revision += 1;
        self.revision += 1;
        // The "Working" line says it too, and "Thinking" waits for it.
        if before != (self.setup_failed(), self.setup_goes_first()) {
            self.refold();
        }
    }

    /// The new worktree of the thread is not there yet: until then the list has it in the project's
    /// own folder, which is not where it will work (`isPreparingWorktree`,
    /// `resolveEffectiveEnvMode`).
    pub(crate) fn makes_worktree(&self, thread: &ThreadRow) -> bool {
        if thread.worktree {
            return false;
        }
        // Until the list has the thread, what it was asked for with counts: not an earlier start
        // that was refused.
        if let Some(draft) = self.threads.find(&thread.id) {
            return draft.prepares && draft.stage != Stage::Writing;
        }
        let watch = self.setup.as_ref();
        let Some(watch) = watch.filter(|watch| watch.thread == thread.id) else {
            return false;
        };
        // The list may say later than the setup that the folder is there, but not later than that
        // the agent works.
        let begun = thread.run.started.or(thread.run.completed).is_some();
        match &watch.setup {
            Some(setup) if setup.phase == Phase::Running && !setup.agent_started() => true,
            Some(setup) => matches!(setup.phase, Phase::Running | Phase::Done) && !begun,
            None => watch.asked && !begun,
        }
    }

    /// The branch that a worktree which is being made for the thread starts from.
    pub(in crate::app) fn worktree_starts_from(&self, thread: &ThreadRow) -> Option<&str> {
        let watch = self.setup.as_ref()?;
        self.makes_worktree(thread).then_some(())?;
        watch.from.as_deref()
    }

    /// The setup to draw under the first message of the open thread
    /// (`resolveVisibleWorktreeSetup`).
    #[must_use]
    pub fn setup_card(&self) -> Option<(&Setup, &Watch)> {
        let watch = self.setup.as_ref()?;
        if self.thread_id() != Some(watch.thread.as_str()) {
            return None;
        }
        let setup = watch.setup.as_ref()?;
        if setup.phase == Phase::Running {
            return Some((setup, watch));
        }
        let items = self.thread().map_or(&[][..], |thread| &thread.items);
        let mut sent = items
            .iter()
            .filter(|item| matches!(item.kind, Kind::User { .. }));
        // A later message takes it away, unless the setup ended after it.
        let later = sent.nth(1).map(|second| sent.next_back().unwrap_or(second));
        if let Some(later) = later
            && !setup
                .ended
                .zip(later.started)
                .is_some_and(|(end, at)| end > at)
        {
            return None;
        }
        let worked = items
            .iter()
            .any(|item| !matches!(item.kind, Kind::User { .. }));
        setup.shown(worked).then_some((setup, watch))
    }

    /// A stage of the setup shown has failed.
    pub(in crate::app) fn setup_failed(&self) -> bool {
        self.setup_card()
            .is_some_and(|(setup, _)| setup.failed_stage())
    }

    /// The worktree is still being made for the agent, which has not started: its card tells what
    /// goes on (`setupOwnsWorkingSlot`).
    pub(in crate::app) fn setup_goes_first(&self) -> bool {
        self.setup_card().is_some_and(|(setup, _)| {
            let started = { setup.stages.iter() }
                .any(|stage| stage.id == "agent" && stage.status == Status::Done);
            matches!(setup.phase, Phase::Running | Phase::Done) && !started
        })
    }

    /// Since when a stage is counting seconds.
    #[must_use]
    pub fn setup_since(&self) -> Option<Millis> {
        let (setup, _) = self.setup_card()?;
        (setup.phase == Phase::Running).then_some(setup.started)?
    }

    pub fn toggle_setup(&mut self, line: &str) {
        let Some(watch) = &mut self.setup else {
            return;
        };
        if !watch.open.remove(line) {
            watch.open.insert(line.to_owned());
        }
        watch.revision += 1;
        self.revision += 1;
    }

    pub fn cancel_setup(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let call = Call::change("worktreeSetup.cancel", start::cancel_setup(&thread));
        self.call(call, |main, answer| {
            if let Err(refusal) = answer {
                main.notify(Notice::error(refusal.text));
            }
        });
    }
}

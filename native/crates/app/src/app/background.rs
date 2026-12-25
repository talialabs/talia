//! Background tasks and monitors: seeing and stopping them: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use talia_native_client::Call;
use talia_native_client::background::{self, Line, STOP_AGAIN_AFTER, STOP_FAILED, Work};
use talia_native_client::time::Millis;

use super::Main;

#[derive(Default)]
pub struct State {
    /// The line whose details are open: the thread, and whether it is the line for the user.
    open: Option<(String, bool)>,
    /// The Stop sent last, by thread.
    stops: HashMap<String, Stop>,
}

struct Stop {
    tasks: Vec<String>,
    asked: Millis,
    /// The server took it. That does not end the work yet.
    taken: bool,
}

impl Main {
    /// What runs beside the open thread: the line for what only the user can finish, and the line
    /// for the rest.
    #[must_use]
    pub fn background_lines(&self) -> (Option<Line>, Option<Line>) {
        let Some(row) = self.thread_row() else {
            return (None, None);
        };
        let none = Work::default();
        let work = self.thread().map_or(&none, |thread| &thread.work);
        let tasks = match &row.background {
            Some(tasks) => tasks.to_vec(),
            None => work.derive(),
        };
        background::lines(tasks, work)
    }

    #[must_use]
    pub fn background_open(&self, for_user: bool) -> bool {
        let open = self.background.open.as_ref();
        open.is_some_and(|(thread, of)| Some(&**thread) == self.thread_id() && *of == for_user)
    }

    /// The line whose details stand in the window "Background work".
    #[must_use]
    pub fn background_details(&self) -> Option<Line> {
        self.background.open.as_ref()?;
        let (user, own) = self.background_lines();
        { user.into_iter().chain(own) }.find(|line| self.background_open(line.for_user))
    }

    pub fn open_background_work(&mut self, for_user: bool) {
        self.background.open = self.thread_id().map(|id| (id.to_owned(), for_user));
        self.follow_background();
    }

    pub fn close_background_work(&mut self) {
        if self.background.open.take().is_some() {
            self.follow_background();
        }
    }

    /// This pane's thread is left: its window does not come back with it.
    pub(super) fn leave_background_work(&mut self) {
        let open = self.background.open.as_ref();
        if open.is_some_and(|(thread, _)| Some(&**thread) == self.thread_id()) {
            self.close_background_work();
        }
    }

    /// Whether the subagent with the thread `thread` waits for an answer, and to what.
    #[must_use]
    pub fn subagent_asks(&self, thread: &str) -> Option<&'static str> {
        let shell = &self.view.shell;
        let open = self.thread_id()?;
        let asks = |below: &HashMap<String, Vec<String>>| {
            { below.get(open) }.is_some_and(|below| below.iter().any(|one| one == thread))
        };
        if asks(&shell.approving) {
            return Some("Open approval");
        }
        asks(&shell.questioning).then_some("Open question")
    }

    /// Whether the Stop of the open thread's background work is still under way.
    #[must_use]
    pub fn background_stopping(&self, now: Millis) -> bool {
        let id = self.thread_id().unwrap_or_default();
        let Some(stop) = self.background.stops.get(id) else {
            return false;
        };
        if !stop.taken {
            return true;
        }
        let (user, own) = self.background_lines();
        let mut listed = user.iter().chain(&own).flat_map(|line| &line.tasks);
        now < stop.asked + STOP_AGAIN_AFTER
            && listed.any(|shown| stop.tasks.contains(&shown.task.id))
    }

    /// Stops the open thread's background work, all of it: the web app has no Stop for one.
    pub fn stop_background(&mut self, now: Millis) {
        if self.is_running() || self.background_stopping(now) {
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let (user, own) = self.background_lines();
        let tasks = user.iter().chain(&own).flat_map(|line| &line.tasks);
        let stop = Stop {
            tasks: tasks.map(|shown| shown.task.id.clone()).collect(),
            asked: now,
            taken: false,
        };
        self.background.stops.insert(thread.clone(), stop);
        self.notice = None;
        let command = Call::command(background::stop(&thread));
        self.call(command, move |main, answer| match answer {
            Ok(_) => {
                if let Some(stop) = main.background.stops.get_mut(&thread) {
                    stop.taken = true;
                }
            }
            Err(refusal) => {
                main.background.stops.remove(&thread);
                let said = Some(refusal.text).filter(|text| !text.is_empty());
                let words = said.unwrap_or_else(|| STOP_FAILED.to_owned());
                main.say(Some(&thread), words);
            }
        });
    }

    /// Asks for the output that open details show, and lets go of what they show no more.
    pub(super) fn follow_background(&mut self) {
        // All of it has ended: what runs next does not open the window again.
        let here = { self.background.open.as_ref() }
            .is_some_and(|(thread, _)| Some(&**thread) == self.thread_id());
        if here && self.background_details().is_none() {
            self.background.open = None;
        }
        if self.background.open.is_none() && self.followed.is_empty() {
            return;
        }
        let (user, own) = self.background_lines();
        let wanted: HashSet<String> = [user, own]
            .into_iter()
            .flatten()
            .filter(|line| self.background_open(line.for_user))
            .flat_map(|line| line.tasks)
            .filter_map(|shown| shown.output)
            .collect();
        let gone: Vec<String> = { self.followed.difference(&wanted) }.cloned().collect();
        let new: Vec<String> = { wanted.difference(&self.followed) }.cloned().collect();
        self.followed = wanted;
        for item in gone {
            // The item's own row may be open, and asks for the same.
            if !self.open.contains(&item) {
                self.act_details(item, false);
            }
        }
        for item in new {
            self.act_details(item, true);
        }
    }

    /// When a line over the message field next reads differently.
    #[must_use]
    pub(crate) fn background_due(&self, now: Millis) -> Option<Millis> {
        let (user, own) = self.background_lines();
        let counted = user.iter().chain(&own).filter_map(|line| {
            let started = line.started().or_else(|| {
                let open = self.background_open(line.for_user);
                let counting = line.tasks.iter().filter_map(|shown| shown.counting);
                open.then(|| counting.min()).flatten()
            })?;
            let past = (now - started).max(0);
            let step = if past < 10_000 { 100 } else { 1_000 };
            Some(now + step - past % step)
        });
        let id = self.thread_id().unwrap_or_default();
        let again = { self.background.stops.get(id) }
            .map(|stop| stop.asked + STOP_AGAIN_AFTER)
            .filter(|at| *at > now);
        counted.chain(again).min()
    }
}

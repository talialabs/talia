//! Background tasks and monitors: seeing and stopping them: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use serde_json::json;

use talia_native_client::background::{self, Line, RunStop, STOP_AGAIN_AFTER, STOP_FAILED, Work};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Call};

use super::Main;

#[derive(Default)]
pub struct State {
    /// Lines whose details are open: the thread, and whether it is the line for the user.
    open: HashSet<(String, bool)>,
    /// The Stop sent last, by thread.
    stops: HashMap<String, Stop>,
    /// Threads whose Force stop is on its way.
    forcing: HashSet<String>,
    /// Items whose output is asked for because open details show it.
    followed: HashSet<String>,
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
        let id = self.thread_id().unwrap_or_default();
        self.background.open.contains(&(id.to_owned(), for_user))
    }

    pub fn toggle_background(&mut self, for_user: bool) {
        let Some(id) = self.thread_id() else {
            return;
        };
        let key = (id.to_owned(), for_user);
        if !self.background.open.remove(&key) {
            self.background.open.insert(key);
        }
        self.follow_background();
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

    /// A Stop the agent has not finished, if it says something the user needs to see.
    #[must_use]
    pub fn run_stop(&self) -> Option<RunStop> {
        let stop = self.thread()?.work.run_stop()?;
        // A Stop of background work matters only while that work is still pending.
        let over = stop.background && self.background_lines() == (None, None);
        (!over).then_some(stop)
    }

    #[must_use]
    pub fn force_stopping(&self) -> bool {
        let id = self.thread_id().unwrap_or_default();
        self.background.forcing.contains(id)
    }

    /// Kills the processes of an agent that does not answer Stop. The turn is named, so that a
    /// press that comes late cannot end a newer one.
    pub fn force_stop(&mut self) {
        let Some(stop) = self.run_stop().filter(|stop| stop.unresponsive) else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if !self.background.forcing.insert(thread.clone()) {
            return;
        }
        self.notice = None;
        let payload = json!({"threadId": thread, "runId": stop.run});
        let call = Call::change("orchestration.forceStopThread", payload);
        self.call(call, move |main, answer| {
            main.background.forcing.remove(&thread);
            main.notice = background::forced(&answer);
        });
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
                main.notice = Some(said.unwrap_or_else(|| STOP_FAILED.to_owned()));
            }
        });
    }

    /// Asks for the output that open details show, and lets go of what they show no more.
    pub(super) fn follow_background(&mut self) {
        if self.background.open.is_empty() && self.background.followed.is_empty() {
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
        let gone: Vec<String> = { self.background.followed.difference(&wanted) }
            .cloned()
            .collect();
        let new: Vec<String> = { wanted.difference(&self.background.followed) }
            .cloned()
            .collect();
        self.background.followed = wanted;
        for item in gone {
            // The item's own row may be open, and asks for the same.
            if !self.open.contains(&item) {
                self.act(Action::Details { item, open: false });
            }
        }
        for item in new {
            self.act(Action::Details { item, open: true });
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
        let stopped = self.run_stop().and_then(|stop| stop.asked).map(|asked| {
            let past = (now - asked).max(0);
            now + 1_000 - past % 1_000
        });
        counted.chain(again).chain(stopped).min()
    }
}

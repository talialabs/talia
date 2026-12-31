//! Background tasks and monitors: seeing and stopping them, and what the user has said to be done of
//! what they wait for ([`super::to_do`]): the state, and what changes it.

use std::collections::{HashMap, HashSet};

use talia_native_client::Call;
use talia_native_client::background::{
    self, Line, STOP_AGAIN_AFTER, STOP_FAILED, Shown, Task, Work,
};
use talia_native_client::thread::{RunStatus, ThreadView};
use talia_native_client::time::Millis;

use super::Main;
use super::to_do::Told;

#[derive(Default)]
pub struct State {
    /// The thread whose window "Background work" is open.
    open: Option<String>,
    /// The Stop sent last, by thread.
    stops: HashMap<String, Stop>,
    /// What the user has said to be done, while the server still lists it as theirs.
    pub(super) done: Vec<Done>,
    /// What was sent about what the user has to do.
    pub(super) told: Vec<Told>,
    /// The tasks that waited for each thing something is written about, by its request.
    pub(super) waited: HashMap<String, Vec<String>>,
}

/// A "Done". Its mark is hidden here at once. A talia server takes it down when it takes the
/// message; with any other one that is the agent's to do, and it shows again if the agent has not
/// by the end of its turn.
pub(super) struct Done {
    thread: String,
    pub(super) message: String,
    /// The work that waited for it, each with since when: marked anew, it is another wait.
    tasks: Vec<(String, Option<String>)>,
    /// Where the server put the message in its log, once it has it.
    pub(super) sequence: Option<i64>,
}

impl Done {
    pub(super) fn new(thread: &str, message: &str, tasks: Vec<(String, Option<String>)>) -> Self {
        Self {
            thread: thread.to_owned(),
            message: message.to_owned(),
            tasks,
            sequence: None,
        }
    }

    fn is_of(&self, task: &Task) -> bool {
        let mut tasks = self.tasks.iter();
        task.needs_user && tasks.any(|(id, at)| *id == task.id && *at == task.needs_user_at)
    }

    /// The agent has had its turn with the message.
    fn is_heard(&self, thread: &ThreadView, running: bool) -> bool {
        let Some(sequence) = self.sequence else {
            return false;
        };
        let id = Some(self.message.as_str());
        let mut starting = thread.rewind.starting_messages.iter();
        if thread.queued.iter().any(|one| Some(&*one.message) == id)
            || starting.any(|one| Some(&**one) == id)
        {
            return false;
        }
        let item = { thread.items.iter() }.rfind(|item| item.message.as_deref() == id);
        match item.and_then(|item| item.run.as_deref()) {
            Some(run) => { thread.runs.iter() }
                .rfind(|one| one.id == run)
                .is_some_and(|run| !matches!(run.status, RunStatus::Held | RunStatus::Running)),
            None => thread.loaded && thread.rewind.sequence >= sequence && !running,
        }
    }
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
        let mut tasks = match &row.background {
            Some(tasks) => tasks.to_vec(),
            None => work.derive(),
        };
        let done = self.background.done.iter();
        let done: Vec<&Done> = done.filter(|done| done.thread == row.id).collect();
        // It runs on, and the agent waits for it.
        for task in &mut tasks {
            if done.iter().any(|done| done.is_of(task)) {
                task.needs_user = false;
                task.action = None;
                task.awaited = true;
            }
        }
        background::lines(tasks, work)
    }

    /// Lets go of each "Done" that has nothing left to hide, or that the agent has had its turn
    /// with: what still waits then is for the user after all. True where one went.
    fn settle_done(&mut self) -> bool {
        let Some(row) = self.thread_row() else {
            return false;
        };
        if !{ self.background.done.iter() }.any(|done| done.thread == row.id) {
            return false;
        }
        // None while a turn runs or is to come: that says nothing of what still waits.
        let tasks = row.background.clone();
        let id = row.id.clone();
        let running = self.is_running();
        let thread = { self.view.thread.as_deref() }.filter(|thread| thread.id == id);
        let before = self.background.done.len();
        self.background.done.retain(|done| {
            let listed =
                { tasks.as_deref() }.is_none_or(|tasks| tasks.iter().any(|task| done.is_of(task)));
            done.thread != id
                || listed && !thread.is_some_and(|thread| done.is_heard(thread, running))
        });
        self.background.done.len() != before
    }

    #[must_use]
    pub fn background_open(&self) -> bool {
        let open = self.background.open.as_deref();
        open.is_some() && open == self.thread_id()
    }

    /// The line whose details stand in the window "Background work".
    #[must_use]
    pub fn background_details(&self) -> Option<Line> {
        self.background_open()
            .then(|| self.background_lines().1)
            .flatten()
    }

    /// The commands whose output can be read now: those in the window, and all of them under what
    /// the user has to do, where that part of the pill is open.
    fn background_shown(&self) -> impl Iterator<Item = Shown> {
        let (user, own) = self.background_lines();
        let pill = user.is_some() && self.pill_shows_work();
        let window = self.background_open();
        let user = user.filter(|_| pill);
        let own = own.filter(|_| pill || window);
        { user.into_iter().chain(own) }.flat_map(|line| line.tasks)
    }

    pub fn open_background_work(&mut self) {
        self.background.open = self.thread_id().map(str::to_owned);
        self.follow_background();
    }

    pub fn close_background_work(&mut self) {
        if self.background.open.take().is_some() {
            self.follow_background();
        }
    }

    /// This pane's thread is left: its window does not come back with it.
    pub(super) fn leave_background_work(&mut self) {
        if self.background_open() {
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
        if self.settle_done() {
            // It is in the pill again, with its field.
            self.settle_requests();
        }
        self.forget_told();
        // All of it has ended: what runs next does not open the window again.
        if self.background_open() && self.background_details().is_none() {
            self.background.open = None;
        }
        let wanted: HashSet<String> = self
            .background_shown()
            .filter_map(|shown| shown.output)
            .collect();
        if wanted == self.followed {
            return;
        }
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
                let open = !line.for_user && self.background_open();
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

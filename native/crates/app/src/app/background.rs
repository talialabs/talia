//! Background tasks and monitors: seeing and stopping them, and saying that what one of them waited
//! for is done: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use rune::Tx;
use talia_native_client::background::action::Need;
use talia_native_client::background::{
    self, Line, STOP_AGAIN_AFTER, STOP_FAILED, Shown, Task, Work,
};
use talia_native_client::send::Outgoing;
use talia_native_client::thread::{RunStatus, ThreadView};
use talia_native_client::time::Millis;
use talia_native_client::{Action, Call};

use super::Main;

#[derive(Default)]
pub struct State {
    /// The thread whose window "Background work" is open.
    open: Option<String>,
    /// The Stop sent last, by thread.
    stops: HashMap<String, Stop>,
    /// What the user has said to be done, while the server still lists it as theirs.
    done: Vec<Done>,
}

/// A "Done". Its mark is hidden here at once. A talia server takes it down when it takes the
/// message; with any other one that is the agent's to do, and it shows again if the agent has not
/// by the end of its turn.
struct Done {
    thread: String,
    message: String,
    /// The work that waited for it, each with since when: marked anew, it is another wait.
    tasks: Vec<(String, Option<String>)>,
    /// Where the server put the message in its log, once it has it.
    sequence: Option<i64>,
}

impl Done {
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

    /// Whether a "Done" can go to the agent now: where the thread takes no message it cannot.
    #[must_use]
    pub fn takes_done(&self) -> bool {
        !self.rewinding()
            && !self.handoff_closes_composer()
            && self.missing_folder().is_none()
            && self.open_clone().is_none()
            // A message would decline what is asked.
            && self.approvals().next().is_none()
    }

    /// The user has done what `need` names: a message of theirs says so, which wakes the agent. What
    /// is written in the field stays there, as do the changes that wait for the next message.
    pub fn say_done(&mut self, need: &str, tx: &mut Tx) {
        let (user, _) = self.background_lines();
        let needs = user.iter().flat_map(Line::needs);
        let need = { needs }.find(|one| one.key == need);
        let (Some(need), Some(row)) = (need, self.thread_row().filter(|_| self.takes_done()))
        else {
            return;
        };
        let (thread, leave_plan) = (row.id.clone(), row.plan_mode);
        // As they are shown: while a turn runs the row has no list of them.
        let listed = user.iter().flat_map(|line| &line.tasks);
        let tasks = { listed.map(|shown| &shown.task) }
            .filter(|task| need.tasks.contains(&task.id))
            .map(|task| (task.id.clone(), task.needs_user_at.clone()))
            .collect();
        let message = Outgoing {
            id: self.new_id("command"),
            text: done_words(&need),
            queue: self.follow_up_queues(false),
            leave_plan,
            done: need.tasks,
            ..Outgoing::default()
        };
        self.background.done.push(Done {
            thread: thread.clone(),
            message: message.id.clone(),
            tasks,
            sequence: None,
        });
        self.notice = self.field_says(&thread);
        self.stay();
        tx.scroll_to_bottom(self.scroll_key());
        self.record_branch();
        // Not counted among what is written: what fails does not go into the field.
        self.message_sent_off(&thread);
        self.show_sent(&thread, &message);
        self.act(Action::Send { thread, message });
        self.follow_background();
    }

    /// The server has the message `message`, if that is a "Done".
    pub(super) fn done_taken(&mut self, message: &Outgoing, sequence: i64) {
        let mut done = self.background.done.iter_mut();
        if let Some(done) = done.find(|done| done.message == message.id) {
            done.sequence = Some(sequence);
        }
    }

    /// A "Done" did not arrive, or nobody knows: what it was about waits for the user again, and
    /// that is said. False for any other message.
    pub(super) fn done_not_sent(
        &mut self,
        thread: &str,
        message: &Outgoing,
        reason: &str,
        maybe_arrived: bool,
    ) -> bool {
        if message.done.is_empty() {
            return false;
        }
        let of_it = |done: &Done| done.message == message.id;
        self.background.done.retain(|done| !of_it(done));
        self.message_answered(thread, None);
        self.sent_gone(thread, &message.id);
        let said = match maybe_arrived {
            true => format!(
                "It is not known whether \u{201c}Done\u{201d} was sent. {reason} \
                 Look at the thread before you press it again."
            ),
            false => format!("\u{201c}Done\u{201d} was not sent. {reason}"),
        };
        self.say(Some(thread), said);
        true
    }

    /// Lets go of each "Done" that has nothing left to hide, or that the agent has had its turn
    /// with: what still waits then is for the user after all.
    fn settle_done(&mut self) {
        let Some(row) = self.thread_row() else {
            return;
        };
        if !{ self.background.done.iter() }.any(|done| done.thread == row.id) {
            return;
        }
        // None while a turn runs or is to come: that says nothing of what still waits.
        let tasks = row.background.clone();
        let id = row.id.clone();
        let running = self.is_running();
        let thread = { self.view.thread.as_deref() }.filter(|thread| thread.id == id);
        self.background.done.retain(|done| {
            let listed =
                { tasks.as_deref() }.is_none_or(|tasks| tasks.iter().any(|task| done.is_of(task)));
            done.thread != id
                || listed && !thread.is_some_and(|thread| done.is_heard(thread, running))
        });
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
    /// the user has to do, in the opened pill.
    fn background_shown(&self) -> impl Iterator<Item = Shown> {
        let (user, own) = self.background_lines();
        let pill = user.is_some() && self.pill_shows_action();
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
        self.settle_done();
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

/// What the agent reads: its own sentence, and that it is done.
fn done_words(need: &Need) -> String {
    format!("Done: {}", need.words)
}

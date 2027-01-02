//! The pill over the message field: which one thing it says now, and whether it stands open. What
//! it looks like is [`crate::pill_view`]'s.

use std::collections::HashSet;

use rune::ElementInfo;
use talia_native_client::background::{Kind as Work, Line as Background};
use talia_native_client::connection::State as Connection;
use talia_native_client::doing::{self, Changed, Doing, STEP_NAMED_AFTER, Step};
use talia_native_client::requests::Asked;
use talia_native_client::thread::agent::State as AgentState;
use talia_native_client::thread::panel::Line as Helper;
use talia_native_client::thread::{Kind, RunStatus, ThreadView};
use talia_native_client::time::Millis;
use talia_native_client::timeline::Row;
use talia_native_parts::surface::Surface;

use talia_native_client::wire::Question;

use super::fold::Whole;
use super::notices::Notice;
use super::pill_notices::Over;
use super::{App, Ask, Main, Screen, pill_asks};

/// What a turn changed is said for this long after it, and after one has looked at it.
const CHANGED_FOR: Millis = 12_000;

/// How long the name of a step stays after it: the next one takes a moment to begin, and the end of
/// the turn too.
const NAMED_ON: Millis = 1_000;

/// How long a message has to rest after its last letter before what asks opens over it.
const TYPED_FOR: Millis = 1_500;

/// The key of a pane's pill, before that of the pane.
const KEY: &str = "pill:";

/// What a pane keeps of its pill.
#[derive(Default)]
pub struct State {
    pub surface: Surface,
    /// Opened by hand, or closed where it opens by itself: of which thread, where one is open,
    /// and what it said.
    turned: Option<(Option<String>, About)>,
    /// The turn that was seen at work here: its thread, and it.
    ran: Option<(String, String)>,
    /// The message whose turn was last begun here.
    begun: Option<String>,
    /// The step that is named.
    named: Option<Named>,
    /// When what a turn changed was last closed.
    looked: Option<Millis>,
    /// One was looking at it, or at what stood before it, at the last tick.
    watched: bool,
    /// The turn whose changes are told no more.
    old: Option<String>,
    /// The answer's field has the keyboard.
    pub(crate) answering: bool,
    /// Return went on from the answer's field: the caret goes along to the next question.
    pub(crate) typed_on: bool,
    /// When a letter of the message was last typed.
    typed: Option<Millis>,
    /// What asks came while the message was being typed, and waits closed until that rests.
    held: bool,
    /// What waits for an answer.
    pub(super) asks: pill_asks::State,
    /// What the user has to do and has been closed over. Each new one opens once, also one that
    /// is asked for again.
    shut: HashSet<Shut>,
    /// The one of them that the field was last for: its request, what it asks, and since when.
    pub(super) to_do: Option<(String, String, Option<String>)>,
    /// The thread whose running work is unfolded under what the user has to do.
    work_open: Option<String>,
}

/// A step of a turn, as the pill says it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Named {
    run: String,
    words: String,
    /// When it is named no more, once it is over.
    until: Option<Millis>,
}

/// A thread, a task that waits for the user, and since when it does: marked anew, it is another
/// wait, as with "Done".
type Shut = (Option<String>, String, Option<String>);

/// What the pill is about. Another one is another pill: it does not stay open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About {
    /// Something waits for a yes or a no, here or in a thread under this one.
    Approval,
    /// A question waits for its answer, likewise.
    Asked,
    /// A secret or a link is asked for, on a card with buttons of its own.
    Card,
    /// One of them was just answered.
    Answered,
    /// Something runs that only the user can finish.
    ForUser,
    /// Something about the thread or its machine that the user should know.
    Notice(Over),
    /// A turn runs, or something it left running.
    Work,
    /// What the turn that has just ended changed.
    Changed,
}

impl About {
    fn opens_itself(self) -> bool {
        self.asks() || matches!(self, Self::Notice(Over::Accounts | Over::Switch))
    }

    /// The turn and what it changed are one thing to look at: open, it stays so when it ends.
    fn is_as(self, other: Self) -> bool {
        let turn = |one| matches!(one, Self::Work | Self::Changed);
        self == other || turn(self) && turn(other)
    }

    /// It waits for an answer.
    pub(crate) fn asks(self) -> bool {
        matches!(
            self,
            Self::Approval | Self::Asked | Self::Card | Self::ForUser
        )
    }
}

/// What the closed pill says.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub about: About,
    pub words: String,
    /// What the user has to do, after the words.
    pub detail: Option<String>,
    /// How much else runs meanwhile.
    pub beside: usize,
    /// Since when, where it counts.
    pub since: Option<Millis>,
    /// Nothing moves: no sign turns.
    pub rests: bool,
}

/// It is something the agent does, and has gone on for long enough. Between two steps there is none.
fn is_named(step: &Step, now: Millis) -> bool {
    !step.item.is_empty() && step.lasts(now)
}

impl Main {
    /// The open thread has a message field, and so a pill that says what it does.
    pub(crate) fn has_pill(&self) -> bool {
        match self.thread_row() {
            Some(row) => row.runs_under.is_none(),
            None => !self.thread().is_some_and(ThreadView::is_gone),
        }
    }

    /// Whether a thread that is shown beside another takes messages there.
    pub(crate) fn writes_beside(&self, thread: &str) -> bool {
        let row = self.view.shell.thread(thread);
        row.is_none_or(|row| row.runs_under.is_none())
    }

    /// Why no answer can be given now: it would not reach the server, and is not kept either, as an
    /// approval of minutes ago may be for something that is over (T3 Code sends none then too).
    pub(crate) fn no_answer_now(&self) -> Option<&'static str> {
        (!self.is_connected()).then_some(crate::composer::RECONNECTING)
    }

    /// Says so of a press that came all the same: by a key, or just before the line went.
    pub(super) fn say_no_answer(&mut self) {
        if let Some(why) = self.no_answer_now() {
            self.notify(Notice::warning(why));
        }
    }

    pub(crate) fn is_connected(&self) -> bool {
        matches!(self.view.connection, Connection::Connected { .. })
    }

    /// The pill says what the turn does, and the conversation leaves it to it. While one looks for
    /// something in the thread it is there to be found. Without a connection too: a line that came
    /// into the conversation for that time would push away what is read.
    pub(crate) fn pill_tells(&self) -> bool {
        let finds =
            self.navigate.find.is_some() && self.navigate.thread.as_deref() == self.thread_id();
        !finds && self.has_pill()
    }

    /// A message was sent whose turn the pill is going to tell of. Its room is there with the
    /// message: given only with the turn, it would push the message up a second time.
    pub(crate) fn pill_comes(&self) -> bool {
        self.has_pill() && { self.thread_id() }.is_some_and(|thread| self.is_starting_turn(thread))
    }

    /// Whether the pill is there, or about to be. A turn has room for it also while it may not say
    /// that it works: until the notice of the lost connection comes into it.
    pub(super) fn needs_pill_room(&self, now: Millis) -> bool {
        let Whole {
            working,
            compacting,
            ..
        } = self.whole();
        let of_turn = self.has_pill() && working.or(*compacting).is_some();
        of_turn || self.pill_comes() || self.pill_face(now).is_some() || self.was_told_of_turn()
    }

    /// The pill has said what the last turn changed, and went when that was old. Its room stays
    /// until the next turn: it goes by the time alone, and what one reads would jump with it.
    fn was_told_of_turn(&self) -> bool {
        { self.ended_here() }.is_some_and(|(run, _)| {
            self.pill.old.as_deref() == Some(run)
                && self.has_pill()
                && self.changed_by(run).is_some()
        })
    }

    /// Leaves out of the conversation what the pill says: that it thinks, and the subagents of the
    /// running turn but for those that failed or need the user.
    pub(super) fn leave_to_pill(&mut self, rows: &mut Vec<Row>, asking: &HashSet<String>) {
        // What was opened of the turn before is not opened of this one.
        let turn = |(_, about): &mut (Option<String>, About)| about.is_as(About::Work);
        let begun = self.thread_id().and_then(|thread| self.begun_here(thread));
        if let Some(message) = begun.map(str::to_owned)
            && self.pill.begun.as_ref() != Some(&message)
        {
            self.pill.turned.take_if(turn);
            self.pill.begun = Some(message);
        }
        let run = self.thread().and_then(doing::running);
        let run = run.map(|run| run.id.clone());
        if let (Some(run), Some(thread)) = (&run, self.thread_id().map(str::to_owned)) {
            let ran = Some((thread, run.clone()));
            // One that was begun here was there from the key on.
            let other = !self.thread().is_some_and(|it| self.is_run_of_here(it));
            if other && self.pill.ran.as_ref().is_some_and(|_| self.pill.ran != ran) {
                self.pill.turned.take_if(turn);
            }
            self.pill.ran = ran;
        }
        if !self.pill_tells() {
            return;
        }
        let more = run.as_ref().map(|run| format!("agents:{run}"));
        rows.retain(|row| match row {
            Row::Thinking { .. } => false,
            Row::More { key, .. } => more.as_ref() != Some(key),
            Row::Item(item) => match &item.kind {
                Kind::Agent(agent) => {
                    let needed = matches!(agent.state, AgentState::Failed | AgentState::Waiting)
                        || { agent.thread.as_ref() }.is_some_and(|thread| asking.contains(thread));
                    needed || !(agent.state.is_live() || run.is_some() && item.run == run)
                }
                _ => true,
            },
            _ => true,
        });
    }

    /// The one thing the pill says now; none where there is nothing.
    #[must_use]
    pub fn pill_face(&self, now: Millis) -> Option<Face> {
        // What waits for an answer waits without a connection too.
        if let Some(face) = self.pill_ask_face() {
            // What is left for later stays closed for hours, and hides no news for that long.
            let later = face.about == About::ForUser && !self.pill_is_open(About::ForUser);
            let news = later.then(|| self.notice_face(now, false)).flatten();
            return news.or(Some(face));
        }
        { self.notice_face(now, false) }
            .or_else(|| self.work_face(now))
            .or_else(|| self.notice_face(now, true))
    }

    /// What the pill says of the turn, where nothing goes before that.
    #[must_use]
    pub fn work_face(&self, now: Millis) -> Option<Face> {
        // Without a connection nobody knows what still runs. One that is back in a moment is not
        // spoken of, and then the pill does not go and come either.
        if !self.has_pill() || !(self.is_connected() || self.was_just_connected(now)) {
            return None;
        }
        // What waits for the user is asked for before this.
        let (_, own) = self.background_lines();
        let row = |at: Option<usize>| Some(&self.rows.get(at?)?.row);
        let working = row(self.whole().working).and_then(|row| match row {
            Row::Working {
                since,
                paused,
                compacting,
                ..
            } => Some((*since, paused.is_some(), *compacting)),
            _ => None,
        });
        if let Some((since, paused, compacting)) = working {
            let words = match (paused, compacting) {
                (true, _) => "Waiting for you".to_owned(),
                (_, true) => "Compacting context".to_owned(),
                _ => self.work_words(self.counted_at(now)),
            };
            return Some(Face {
                about: About::Work,
                words,
                detail: None,
                beside: 0,
                since: since.filter(|_| !paused),
                rests: paused,
            });
        }
        // One that has a line of its own in the conversation instead of the "Working" line.
        let compacting = row(self.whole().compacting).and_then(|row| match row {
            Row::Item(item) => Some(item),
            _ => None,
        });
        if let Some(item) = compacting {
            let run = { self.thread() }.and_then(|thread| {
                let of = item.run.as_deref();
                thread.runs.iter().rfind(|run| Some(&*run.id) == of)
            });
            return Some(Face {
                about: About::Work,
                words: "Compacting context".to_owned(),
                detail: None,
                beside: 0,
                since: run.and_then(|run| run.started).or(item.started),
                rests: false,
            });
        }
        // From the key on, and not only when the server has told of the turn.
        if let Some(since) = { self.thread_id() }
            .filter(|_| self.held.is_none())
            .and_then(|thread| self.begins_since(thread))
        {
            return Some(Face {
                about: About::Work,
                words: "Working".to_owned(),
                detail: None,
                beside: 0,
                since: Some(since),
                rests: false,
            });
        }
        if let Some(line) = &own {
            return Some(Face {
                about: About::Work,
                words: waits_words(line),
                detail: None,
                beside: 0,
                since: line.tasks.iter().filter_map(|shown| shown.started).min(),
                rests: false,
            });
        }
        self.just_changed(now).map(|words| Face {
            about: About::Changed,
            words,
            detail: None,
            beside: 0,
            since: None,
            rests: true,
        })
    }

    /// What the closed pill says of what the user has to do.
    pub(super) fn to_do_face(&self) -> Option<Face> {
        let (user, own) = self.background_lines();
        let line = user?;
        Some(Face {
            about: About::ForUser,
            beside: own.map_or(0, |line| line.tasks.len()),
            since: { line.needs().into_iter() }
                .filter_map(|need| need.since)
                .min(),
            words: line.title,
            detail: line.detail,
            rests: true,
        })
    }

    fn work_words(&self, now: Millis) -> String {
        let doing = self.doing().unwrap_or_default();
        if !doing.commands.is_empty() {
            return "Working".to_owned();
        }
        // Open, the step has a line of its own.
        let open = self.pill_is_open(About::Work);
        if let Some(step) = { doing.step.as_ref() }.filter(|step| !open && is_named(step, now)) {
            return step.words.clone();
        }
        let helpers = match &doing.step {
            Some(_) => 0,
            None => self.helpers().iter().filter(|line| line.active).count(),
        };
        if helpers > 0 {
            return on_subagents(helpers);
        }
        let named = { self.pill.named.as_ref() }.filter(|named| {
            let run = self.thread().and_then(doing::running);
            !open
                && run.is_some_and(|run| run.id == named.run)
                && named.until.is_none_or(|until| now < until)
        });
        named.map_or_else(|| "Working".to_owned(), |named| named.words.clone())
    }

    /// Notes which step is named, and from when on it no longer is. True when what the pill says
    /// may be another thing by that.
    pub(super) fn name_step(&mut self, now: Millis) -> bool {
        let run = self.thread().and_then(doing::running);
        let run = run.map(|run| run.id.clone());
        let step = self.doing().and_then(|doing| doing.step);
        let step = step.filter(|step| is_named(step, now));
        let named = match (run, step) {
            (Some(run), Some(step)) => Some(Named {
                run,
                words: step.words,
                until: None,
            }),
            (Some(run), None) => { self.pill.named.clone() }
                .filter(|named| named.run == run)
                .map(|named| Named {
                    until: named.until.or(Some(now + NAMED_ON)),
                    ..named
                })
                .filter(|named| named.until.is_none_or(|until| now < until)),
            (None, _) => None,
        };
        let gone = self.pill.named.is_some() && named.is_none();
        self.pill.named = named;
        gone
    }

    /// What the running turn is at.
    #[must_use]
    pub fn doing(&self) -> Option<Doing> {
        let thread = self.thread()?;
        let root = self.thread_row().map(|row| &*row.root);
        doing::running(thread).map(|run| doing::doing(thread, run, root))
    }

    /// The files the running turn has changed, or the one that has just ended.
    #[must_use]
    pub fn changed_now(&self) -> Option<Changed> {
        let thread = self.thread()?;
        doing::changed(thread, self.turn_here(thread)?)
    }

    /// Whether the newest diff of a turn is that of the turn the pill counts the files of.
    pub(super) fn has_diff_of_now(&self) -> bool {
        self.thread().is_some_and(|thread| {
            let newest = thread.turns.last().map(|turn| turn.run.as_str());
            newest.is_some() && newest == self.turn_here(thread)
        })
    }

    /// The turn that runs, or the last one that was seen at work here. None while the next one was
    /// begun here and does not run yet: what the one before did is no part of it.
    fn turn_here<'a>(&'a self, thread: &'a ThreadView) -> Option<&'a str> {
        if self.waits_for_run() {
            return None;
        }
        let ran = { self.pill.ran.as_ref() }.filter(|(of, _)| *of == thread.id);
        let ran = ran.map(|(_, run)| run.as_str());
        { doing::running(thread) }.map_or(ran, |run| Some(&run.id))
    }

    /// The subagents at work, and those the running turn or the one that has just ended started.
    #[must_use]
    pub fn helpers(&self) -> Vec<Helper> {
        let Some(thread) = self.thread().filter(|thread| !thread.subagents.is_empty()) else {
            return Vec::new();
        };
        let run = self.turn_here(thread);
        let own = |record: &str| {
            let record = { thread.subagents.iter() }.find(|one| one.id == record);
            run.is_some() && record.is_some_and(|one| one.run_id.as_deref() == run)
        };
        let mut lines = self.subagent_lines();
        lines.retain(|line| line.active || line.record.as_deref().is_some_and(own));
        lines
    }

    /// The turn that was at work here and has ended, with when that was, or when one last looked
    /// at it.
    fn ended_here(&self) -> Option<(&str, Millis)> {
        let thread = self.thread()?;
        let (_, run) = self.pill.ran.as_ref().filter(|(of, _)| *of == thread.id)?;
        let ended = { thread.runs.iter() }.rfind(|one| one.id == *run)?;
        let completed = ended.completed?;
        let since = self.pill.looked.map_or(completed, |at| at.max(completed));
        (ended.status == RunStatus::Completed).then_some((run, since))
    }

    /// The same while that is new, with the time at which it is old: none while one looks at it.
    fn just_ended(&self, now: Millis) -> Option<(&str, Option<Millis>)> {
        let (run, since) = self.ended_here()?;
        if self.pill.old.as_deref() == Some(run) {
            return None;
        }
        let looks = self.pill.watched || self.pill_is_looked_at(now);
        let until = (!looks).then_some(since + CHANGED_FOR);
        until
            .is_none_or(|until| now < until)
            .then_some((run, until))
    }

    /// What a turn changed grows old: once old it stays so, whatever is opened later, and only from
    /// when nobody looks at it any more, also where what one looked at went by itself. True when it
    /// has just become old.
    pub(super) fn age_pill(&mut self, now: Millis) -> bool {
        let looks = self.pill_is_looked_at(now);
        let ended = { self.ended_here() }.map(|(run, since)| (run.to_owned(), since));
        let watched = std::mem::replace(&mut self.pill.watched, looks);
        match ended {
            Some((run, since)) if !watched && !looks && since + CHANGED_FOR <= now => {
                let before = self.pill.old.replace(run);
                return before != self.pill.old;
            }
            Some(_) if watched && !looks => self.pill.looked = Some(now),
            _ => {}
        }
        false
    }

    /// The thread is left, and with it what one looked at in its pill.
    pub(super) fn leave_pill(&mut self) {
        self.pill.watched = false;
    }

    /// The pill is open at the turn that has ended, or at what goes before it, with the turn in its
    /// list; or something in it waits for an answer.
    fn pill_is_looked_at(&self, now: Millis) -> bool {
        let before = self.pill_ask_face();
        let before = before.or_else(|| self.notice_face(now, false));
        let about = before.map_or(About::Changed, |face| face.about);
        about.asks() || self.pill_is_open(about)
    }

    fn just_changed(&self, now: Millis) -> Option<String> {
        let (run, _) = self.just_ended(now)?;
        self.changed_by(run)
    }

    /// What the pill says that a turn changed, or that it had subagents.
    fn changed_by(&self, run: &str) -> Option<String> {
        let thread = self.thread()?;
        if let Some(changed) = doing::changed(thread, run) {
            return Some(match changed.count {
                1 => "1 file changed".to_owned(),
                count => format!("{count} files changed"),
            });
        }
        let of_run = { thread.subagents.iter() }.filter(|one| one.run_id.as_deref() == Some(run));
        match of_run.count() {
            0 => None,
            1 => Some("1 subagent".to_owned()),
            count => Some(format!("{count} subagents")),
        }
    }

    #[must_use]
    pub fn pill_is_open(&self, about: About) -> bool {
        let turned =
            self.pill.turned.as_ref().is_some_and(|(thread, of)| {
                thread.as_deref() == self.thread_id() && of.is_as(about)
            });
        turned != self.pill_opens(about)
    }

    /// Whether what runs is unfolded under what the user has to do.
    #[must_use]
    pub fn work_unfolded(&self) -> bool {
        self.pill.work_open.is_some() && self.pill.work_open.as_deref() == self.thread_id()
    }

    pub fn fold_work(&mut self) {
        let open = self.thread_id().filter(|_| !self.work_unfolded());
        self.pill.work_open = open.map(str::to_owned);
        self.follow_background();
    }

    /// The pill stands open with what the user has to do, and with what runs under it.
    pub(super) fn pill_shows_work(&self) -> bool {
        let shown = { self.pill_ask() }.is_some_and(|one| one.waits.about == About::ForUser);
        shown && self.work_unfolded() && self.pill_is_open(About::ForUser)
    }

    fn pill_opens(&self, about: About) -> bool {
        if about == About::ForUser {
            let needs = self.needs_of_user();
            return !self.pill.held && needs.iter().any(|need| !self.are_shut(need));
        }
        about.opens_itself() && !(about.asks() && self.pill.held)
    }

    /// Each thing the user has to do for what runs, by the tasks that wait for it.
    fn needs_of_user(&self) -> Vec<Vec<Shut>> {
        let thread = self.thread_id().map(str::to_owned);
        let Some(line) = self.background_lines().0 else {
            return Vec::new();
        };
        let marked = |id: &String| {
            let shown = line.tasks.iter().find(|shown| shown.task.id == *id);
            let at = shown.and_then(|shown| shown.task.needs_user_at.clone());
            (thread.clone(), id.clone(), at)
        };
        { line.needs().into_iter() }
            .map(|need| need.tasks.iter().map(marked).collect())
            .collect()
    }

    fn are_shut(&self, need: &[Shut]) -> bool {
        need.iter().all(|one| self.pill.shut.contains(one))
    }

    /// The first thing to do that the pill was not closed over.
    pub(super) fn new_to_do(&self) -> Option<String> {
        let all = self.to_do().into_iter().zip(self.needs_of_user());
        { all }.find_map(|((request, _), need)| (!self.are_shut(&need)).then_some(request))
    }

    /// Whether the pill was closed over this one.
    pub(super) fn is_shut(&self, request: &str) -> bool {
        let mut all = self.to_do().into_iter().zip(self.needs_of_user());
        all.any(|((one, _), need)| one == request && self.are_shut(&need))
    }

    /// Opens this one again, which the person went to.
    pub(super) fn unshut(&mut self, request: &str) {
        let all = self.to_do().into_iter().zip(self.needs_of_user());
        for ((one, _), need) in all {
            if one == request {
                self.pill.shut.retain(|shut| !need.contains(shut));
            }
        }
    }

    /// The question in the pill while it is there to be read.
    #[must_use]
    pub fn asks_in_sight(&self) -> Option<(&Asked, &Ask, &Question)> {
        self.asks().filter(|_| self.pill_is_open(About::Asked))
    }

    /// Another request has come into the pill. While a message is being typed it waits closed: a
    /// letter of it, or the press on Send, would answer.
    pub(super) fn pill_is_asked(&mut self) {
        self.pill.turned.take_if(|(_, about)| about.asks());
        let now = self.time_noted();
        let types = { self.pill.typed }.is_some_and(|at| (at..at + TYPED_FOR).contains(&now));
        self.pill.held = types && !self.draft.text.is_empty();
    }

    /// A letter of the message was typed.
    pub(crate) fn pill_typed(&mut self, now: Millis) {
        self.pill.typed = Some(now);
    }

    /// Opens what came while a message was typed, once that rests or has gone. True when it did.
    pub(super) fn release_pill(&mut self, now: Millis) -> bool {
        let next = self.say_no_more(now);
        let rests = self.pill.typed.is_none_or(|at| at + TYPED_FOR <= now);
        if !self.pill.held || !(rests || self.draft.text.is_empty()) {
            return next;
        }
        self.open_ask();
        true
    }

    /// Opens what waits for an answer.
    pub(super) fn open_ask(&mut self) {
        self.pill.held = false;
        self.pill.turned.take_if(|(_, about)| about.asks());
    }

    /// Opens the question of the open thread, or what else waits.
    pub fn show_waiting(&mut self) {
        let own = self.question().map(|asked| asked.request.clone());
        match own {
            Some(request) => self.show_ask(&request),
            None => self.open_ask(),
        }
    }

    /// A notice that opens by itself has come anew: it was closed for the time before.
    pub(super) fn unfold_notice(&mut self, over: Over) {
        let is = |about: &About| *about == About::Notice(over);
        self.pill.turned.take_if(|(_, about)| is(about));
    }

    pub fn turn_pill(&mut self, about: About) {
        let thread = self.thread_id().map(str::to_owned);
        let open = self.pill_is_open(about);
        let turned = open == self.pill_opens(about);
        // What it says of the turn that has ended is old some time after one has looked.
        if open {
            self.pill.looked = Some(self.time_noted());
        }
        if about == About::ForUser {
            // Closed, these stay closed; one that comes later opens.
            for need in self.needs_of_user().into_iter().flatten() {
                match open {
                    true => self.pill.shut.insert(need),
                    false => self.pill.shut.remove(&need),
                };
            }
            self.pill.turned = None;
            self.pill.held = false;
        } else {
            self.pill.turned = turned.then_some((thread, about));
        }
        if matches!(about, About::Asked | About::ForUser) && !self.pill_is_open(about) {
            self.finish_answer_dictation();
        }
        if about == About::ForUser && open {
            // What an agent asks may have waited behind it.
            self.settle_requests();
        }
        self.follow_background();
    }

    /// When the pill next says something else, but for its time.
    pub(super) fn pill_due(&self, now: Millis) -> Option<Millis> {
        let named = { self.doing().into_iter() }
            .filter_map(|doing| Some(doing.step?.since? + STEP_NAMED_AFTER))
            .find(|at| *at > now);
        let after = self.pill.named.as_ref().and_then(|named| named.until);
        let held = { self.pill.typed.filter(|_| self.pill.held) }.map(|at| at + TYPED_FOR);
        let old = self.just_ended(now).and_then(|(_, until)| until);
        let counts = self.pill_face(now).is_some_and(|face| face.since.is_some());
        let second = (counts && self.is_connected()).then(|| now - now % 1_000 + 1_000);
        { named.into_iter().chain(old) }
            .chain(second)
            .chain(held)
            .chain(after)
            .chain(self.pill_said_until())
            .min()
    }

    /// The pill has the way to the end: one has scrolled away from it, and no button of its own
    /// says that something waits there.
    #[must_use]
    pub fn pill_leads_to_end(&self) -> bool {
        self.navigate.away
            && self.navigate.find.is_none()
            && self.navigate.approvals == (0, 0)
            && self.error_row().is_none()
    }

    /// The key of the pill of this pane.
    #[must_use]
    pub fn pill_key(&self) -> String {
        format!("{KEY}{}", self.pane_key())
    }

    /// What was opened by hand closes with a press beside it. True where that changed something.
    fn close_pill(&mut self) -> bool {
        let by_hand = |(_, about): &mut (Option<String>, About)| !about.opens_itself();
        let closed = self.pill.turned.take_if(by_hand).is_some();
        if closed {
            self.pill.looked = Some(self.time_noted());
            self.follow_background();
        }
        closed
    }
}

/// "Waiting on 2 subagents" where nothing else runs, else what the line says.
fn waits_words(line: &Background) -> String {
    let agents = { line.tasks.iter() }.all(|shown| shown.task.kind() == Work::Subagent);
    match agents {
        true => on_subagents(line.tasks.len()),
        false => line.title.clone(),
    }
}

fn on_subagents(count: usize) -> String {
    match count {
        1 => "Waiting on a subagent".to_owned(),
        count => format!("Waiting on {count} subagents"),
    }
}

impl App {
    /// A press at `place`: an opened pill it is not on closes. True where one did.
    pub(crate) fn pressed_beside_pill(&mut self, shown: &[ElementInfo], place: [f32; 2]) -> bool {
        let on = |one: &&ElementInfo| {
            let [x, y, width, height] = one.visible;
            !one.exiting
                && (x..x + width).contains(&place[0])
                && (y..y + height).contains(&place[1])
        };
        let pills = { shown.iter().filter(on) }.filter_map(|one| one.key.as_deref());
        let hit: Vec<&str> = pills.filter(|key| key.starts_with(KEY)).collect();
        let front = match &mut self.screen {
            Screen::Main(main) => Some(&mut **main),
            Screen::Pairing(_) => None,
        };
        let mut closed = false;
        for main in front.into_iter().chain(self.machines.every_parked()) {
            for pane in main.panes() {
                let done = main.in_pane(pane, |main| {
                    !hit.contains(&&*main.pill_key()) && main.close_pill()
                });
                closed |= done.unwrap_or_default();
            }
        }
        closed
    }
}

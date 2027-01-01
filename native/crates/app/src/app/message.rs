//! The message being written: sent, taken back, stopped.

use talia_native_client::doing;
use talia_native_client::side;
use talia_native_client::thread::{Queued, RunStatus};
use talia_native_client::turns::resume;
use talia_native_client::ways::{self, Files};
use talia_native_client::{Call, background};

use super::threads::{Draft, STARTED_BEFORE, Stage, UNKNOWN_LAUNCH};
use super::ways::Then;
use super::*;

/// A Stop that nothing has said anything about for this long can be pressed again
/// (`STOP_PENDING_MAX_MS`).
const STOP_PENDING_MAX: Millis = 10_000;
/// The web app's words when a Stop is refused without any.
const INTERRUPT_FAILED: &str = "Failed to interrupt the current turn.";

const NOT_KNOWN_SENT: &str = "It is not known whether the message was sent.";

/// A Stop of a turn that was pressed.
pub(super) struct TurnStop {
    /// The turn that ran then.
    run: Option<String>,
    /// Since when its button waits. That of a side chat does not, but the key does.
    asked: Millis,
}

impl Main {
    /// Says this of a thread where it is about that thread: over its field now if it is on the
    /// screen, and otherwise when it is opened, for as long as the words it is about are there. A
    /// side chat is never open itself: its news is said over the field of the thread beside it.
    pub(super) fn say_of(&mut self, thread: &str, said: String) {
        let (at, heard) = self.heard_where(thread, said.clone());
        if let Some(pane) = self.pane_of(&at) {
            self.in_pane(pane, |main| main.say_here(heard));
        } else {
            self.doubts.insert(thread.to_owned(), said);
        }
    }

    /// The thread beside whose field that of `thread` is, and what `thread` is called there: a
    /// side chat's, or a subagent's that is not open itself.
    fn field_beside(&self, thread: &str) -> Option<(String, &'static str)> {
        if let Some(parent) = self.side_parent(thread) {
            return Some((parent, "Side chat"));
        }
        let row = self.view.shell.thread(thread)?;
        let parent = row.kin.parent.as_deref().filter(|_| row.kin.agent)?;
        let parent = self.view.shell.thread(parent)?.id.clone();
        self.pane_of(thread)
            .is_none()
            .then_some((parent, "Subagent"))
    }

    /// The thread over whose field news of `thread` is read, and the news as it is said there.
    fn heard_where(&self, thread: &str, said: String) -> (String, String) {
        match self.field_beside(thread) {
            Some((parent, name)) => (parent, format!("{name}: {said}")),
            None => (thread.to_owned(), said),
        }
    }

    /// The threads beside `parent` that something is said of.
    fn said_beside(&self, parent: &str) -> Vec<String> {
        let mut beside: Vec<String> = (self.doubts.keys())
            .filter(|thread| {
                self.field_beside(thread)
                    .is_some_and(|(of, _)| of == parent)
            })
            .cloned()
            .collect();
        beside.sort_unstable();
        beside
    }

    /// What is said over the field of `thread` of its own messages, and of those written beside
    /// it.
    pub(super) fn doubts_of(&self, thread: &str) -> Option<String> {
        let own = self.doubts.get(thread).cloned();
        let beside = self.said_beside(thread).into_iter().filter_map(|beside| {
            let said = self.doubts.get(&beside)?.clone();
            Some(self.heard_where(&beside, said).1)
        });
        let all: Vec<String> = own.into_iter().chain(beside).collect();
        (!all.is_empty()).then(|| all.join(" "))
    }

    /// What was said of a message beside `parent` goes with the words it was about.
    pub(super) fn settle_said_beside(&mut self, parent: &str) {
        for thread in self.said_beside(parent) {
            let written = self.side_drafts().any(|(of, _)| *of == thread)
                || self
                    .drafts
                    .get(&thread)
                    .is_some_and(|words| !words.is_empty())
                || !self.pictures_for(&thread).is_empty()
                || !self.files_for(&thread).is_empty();
            if !written {
                self.doubts.remove(&thread);
            }
        }
    }

    /// What was said of `thread`'s message is done with: it leaves the line where it is said.
    pub(super) fn forget_doubt(&mut self, thread: &str) {
        let Some(said) = self.doubts.remove(thread) else {
            return;
        };
        let (at, heard) = self.heard_where(thread, said);
        if let Some(pane) = self.pane_of(&at) {
            self.in_pane(pane, |main| {
                let line = main.notice.as_ref();
                if line.is_some_and(|line| line.contains(&heard)) {
                    main.notice = main.field_says(&at);
                }
            });
        }
    }

    /// Says why a message is in its field again, and does not call it unsent when the server may
    /// have it. Of a thread that is not on the screen it is said over the window too.
    pub(super) fn say_not_sent(&mut self, thread: &str, reason: &str, maybe_arrived: bool) {
        let said = if maybe_arrived {
            self.doubt_message(thread, reason)
        } else {
            format!("Not sent. {reason}")
        };
        self.say_of(thread, said.clone());
        if self.pane_of(thread).is_none() {
            self.say_in(Some(thread), said);
        }
    }

    /// The server may have a message whose words are in its field again: that is said for as long
    /// as they are there.
    pub(super) fn doubt_message(&mut self, thread: &str, reason: &str) -> String {
        let said =
            format!("{NOT_KNOWN_SENT} {reason} Look at the thread before you send it again.");
        self.doubts.insert(thread.to_owned(), said.clone());
        said
    }

    /// What was said of a side chat's message before the list said whose side chat it is: it is
    /// said beside that thread when the chat is there.
    pub(super) fn say_side_doubt(&mut self, thread: &str) {
        let Some((parent, _)) = self.field_beside(thread) else {
            return;
        };
        if let Some(pane) = self
            .pane_of(&parent)
            .filter(|_| self.doubts.contains_key(thread))
        {
            self.in_pane(pane, |main| {
                if let Some(said) = main.field_says(&parent) {
                    main.say_here(said);
                }
            });
        }
    }

    /// Whether what stands written for `thread` may have arrived already, as was said of it: that
    /// is kept with the words, so that a start says it again.
    pub(super) fn may_have_arrived(&self, thread: &str) -> bool {
        let said = self.doubts.get(thread);
        [NOT_KNOWN_SENT, UNKNOWN_LAUNCH, STARTED_BEFORE]
            .iter()
            .any(|start| said.is_some_and(|said| said.starts_with(start)))
    }

    /// Puts a message that did not arrive back into its thread's field.
    pub(super) fn put_back(&mut self, thread: &str, text: String) {
        if self.put_back_side(thread, &text) {
            return;
        }
        // What was typed since stays.
        let before = |since: &str| match since {
            "" => text.clone(),
            since => format!("{text}\n\n{since}"),
        };
        let Some(pane) = self.pane_of(thread) else {
            let kept = self.drafts.entry(thread.to_owned()).or_default();
            *kept = before(kept);
            return;
        };
        self.in_pane(pane, |main| {
            if let Some(kept) = main.words_aside_mut() {
                // The field holds an answer or a queued message's words: it goes back with the
                // thread's own.
                *kept = before(kept);
            } else {
                let both = before(&main.draft_words());
                main.set_draft_words(&both);
            }
        });
    }

    /// What the button beside the field does.
    pub fn send(&mut self, tx: &mut Tx) {
        let queue = self.follow_up_queues(false);
        self.send_as(tx, queue);
    }

    /// `queue` has the message wait for the running turn to end.
    pub fn send_as(&mut self, tx: &mut Tx, queue: bool) {
        self.own_input();
        if self.dictation_takes_send(queue) {
            return;
        }
        // Nothing goes while a pasted key waits.
        if let Some(why) = self.keys_block() {
            self.notify(Notice::error(why));
            return;
        }
        let free = !self.rewinding() && self.editing_queued().is_none();
        if free && (self.side_command() || self.limits_command()) {
            return;
        }
        // Nothing is sent while the thread's feedback is on its way.
        if self.feedback_uploading() || free && self.feedback_command() {
            return;
        }
        // Nothing goes into a thread that is being rewound; the text stays.
        if self.rewinding() {
            return;
        }
        if self.editing_queued().is_some() {
            // A queued message stays in its thread, so saving `/side` would send it there.
            if side::parse(&self.draft_words()).is_some() {
                let why = "A queued message can't move to a side chat. \
                           Remove /side or /btw to save it.";
                self.notify(Notice::warning("Queued message not updated").text(why));
                return;
            }
            self.save_queued_edit();
            return;
        }
        // With nothing written, Return does what "Resume thread" does.
        if self.resume_offer().is_some() {
            self.resume_thread(tx);
            return;
        }
        self.send_then(tx, queue, None);
    }

    /// Sends the message and goes where `then` says. False when there is nothing to send, or the
    /// field holds something else than a message.
    pub fn send_then(&mut self, tx: &mut Tx, queue: bool, then: Option<Then>) -> bool {
        if self.editing_queued().is_some() {
            return false;
        }
        if self.rewinding() {
            return true;
        }
        if let Some(why) = self.keys_block() {
            self.notify(Notice::error(why));
            return true;
        }
        // Not `feedback_command`: what goes through here was not all pressed just now, as a
        // message that was held, and nothing goes to OpenAI without its own press.
        if self.limits_command() || self.feedback_uploading() {
            return true;
        }
        let text = self.message_to_send();
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        // Nothing goes beside the message that is making the thread's worktree.
        if self.is_launching_worktree(&thread) {
            return true;
        }
        if self.awaits_row(&thread) {
            self.notice = Some("Not sent. The thread is still loading.".into());
            return true;
        }
        let attached =
            !self.pictures().is_empty() || !self.files().is_empty() || self.is_awaited(&thread);
        if text.is_empty() && !attached {
            return false;
        }
        // What a link has just put there is not sent by a press that was on its way.
        if self.just_moved() && self.holds_linked() {
            return false;
        }
        // A thread that moved away, or is moving, takes no messages here, nor one without a folder.
        if self.handoff_closes_composer() || self.missing_folder().is_some() {
            return true;
        }
        // A message waits until the server has its files.
        self.renew_files();
        let state = match ways::files(self.files()) {
            Files::Up if self.is_awaited(&thread) => Files::Going,
            state => state,
        };
        match state {
            Files::Failed(_) => return true,
            Files::Going => {
                self.hold(&thread, queue, then);
                return true;
            }
            Files::Up => {}
        }
        // A new thread's message waits for the checkout that the thread was opened for: it would
        // start in the project's own folder (`readPendingWorkspaceDefault`). And one for a message
        // before it that is not with the server yet.
        if self.checkout_runs(&thread) || self.would_overtake(&thread) {
            self.hold(&thread, queue, then);
            return true;
        }
        // Nothing works in a folder whose repository is not there yet.
        if self.open_clone().is_some() {
            return true;
        }
        self.cancel_held(&thread);
        self.linked_sent(&thread);
        let step = self.step_after(then);
        self.keep_shown_tab();
        if self.new_draft().is_some() {
            if self.machine_is_preparing() {
                return true;
            }
            // Where new threads are spread, the machine is looked at before the first message.
            // One whose project's commands were just approved has been looked at: another look
            // would forget the approval and ask again, for ever.
            if !self.commands_cleared(&thread) && !self.machine_settled(queue, then) {
                // For the sends that do not look at once themselves: the next frame.
                tx.wake_after_key(super::spread::WAKE, std::time::Duration::ZERO);
                return true;
            }
            self.launch(tx, then);
            // It said why, if it was not started.
            let writing = |draft: &Draft| draft.stage == Stage::Writing;
            if self.new_draft().is_none_or(writing) {
                return true;
            }
            if then == Some(Then::New) {
                self.started_in_background(&thread);
                self.take_step(step);
            }
            return true;
        }
        // `/fork` as the whole message forks instead of being sent, as in the web app.
        let replying = self.pending_reply().is_some();
        if text.eq_ignore_ascii_case("/fork")
            && !attached
            && !replying
            && self.approvals().next().is_none()
        {
            if self.fork_latest() {
                self.draft.replace_text("");
            }
            return true;
        }
        // `/clear` as the whole message arms a fresh session and nothing is sent.
        if text.eq_ignore_ascii_case("/clear")
            && !attached
            && !replying
            && self.fresh_offered()
            && self.message_context(&thread, &text).is_none()
        {
            self.arm_fresh();
            self.draft.replace_text("");
            return true;
        }
        if self.chooses_new_worktree() {
            return self.launch_started(thread, then, step, tx);
        }
        // A message while approvals wait declines them, as in the web app.
        let waiting: Vec<(String, Reply)> = self
            .approvals()
            .filter(|approval| approval.waiting.reply != Reply::Lost)
            .map(|approval| (approval.request.clone(), approval.waiting.reply))
            .collect();
        // The words would be the reason of an answer that is already on its way: they stay.
        if let Some((request, Reply::LiveFeedback)) = waiting.first()
            && !attached
            && self.is_decided(request)
        {
            self.notice = Some("The answer to the approval is still on its way.".into());
            return true;
        }
        // Whether it goes behind a compaction is what the field showed.
        let compact_first = self
            .compaction_offer()
            .is_some_and(|offer| resume::compacts_first(offer.keep, &text));
        self.leave_quotes();
        // Another `TextEdit` would lose the keyboard's focus.
        self.draft.replace_text("");
        self.doubts.remove(&thread);
        self.forget_gone_draft(&thread);
        self.notice = self.field_says(&thread);
        self.came_back.remove(&thread);
        self.follow_sent(tx);
        if let Some((request, Reply::LiveFeedback)) = waiting.first()
            && !attached
        {
            let request = request.clone();
            self.decide_with(&request, Decision::Decline, Some(text));
            self.take_step(step);
            return true;
        }
        for (request, _) in waiting {
            self.decide(&request, Decision::Decline);
        }
        self.record_branch();
        let fresh = self.fresh_armed();
        if fresh {
            self.disarm_fresh();
        }
        let row = self.view.shell.thread(&thread).cloned();
        let (model, access) = self.take_changes(row.as_deref());
        let text = self.take_reply(&thread, text);
        // The comments of the diff and the side chats that the words point at.
        let context = self.with_thread_context(self.message_context(&thread, &text), &text);
        let message = Outgoing {
            id: self.new_id("command"),
            context,
            leave_plan: row.as_ref().is_some_and(|row| row.plan_mode),
            text,
            // A Stop can have come while it waited to be sent.
            queue: queue || self.takes_none_yet(&thread),
            follows: self.goes_into_turn(&thread),
            pictures: self.field.take(&thread),
            files: self.take_files(&thread),
            model,
            access,
            compact_first,
            fresh,
            done: Vec::new(),
        };
        self.message_sent_off(&thread);
        self.sending(&thread, &message);
        self.show_sent(&thread, &message);
        self.act(Action::Send { thread, message });
        self.take_step(step);
        true
    }

    pub(super) fn append_to_draft(&mut self, typed: &str) {
        if typed.trim().is_empty() {
            return;
        }
        // Not into a queued message's words.
        let words = match self.own_draft_words().trim_end() {
            "" => typed.to_owned(),
            draft => format!("{draft}\n\n{typed}"),
        };
        self.in_own_draft(|draft| super::quotes::put(draft, &words));
    }

    /// Whether a Stop of the open thread's turn is still under way: its button waits, and no second
    /// `thread.stop` goes out (the web app's `useStopPhase`).
    #[must_use]
    pub fn turn_stopping(&self, now: Millis) -> bool {
        let id = self.thread_id().unwrap_or_default();
        self.is_running() && self.stop_waits(id, self.running_run(), now)
    }

    /// Whether the Stop of `run`, which runs in `thread`, was pressed just now.
    pub(super) fn stop_waits(&self, thread: &str, run: Option<&str>, now: Millis) -> bool {
        let stop = self.turn_stops.get(thread);
        // Another turn has its own Stop.
        stop.is_some_and(|stop| now < stop.asked + STOP_PENDING_MAX && stop.run.as_deref() == run)
    }

    /// When the button is free again, though nothing has said how the Stop went.
    pub(super) fn turn_stop_due(&self, now: Millis) -> Option<Millis> {
        let stop = self.turn_stops.get(self.thread_id()?)?;
        Some(stop.asked + STOP_PENDING_MAX).filter(|due| *due > now)
    }

    /// Whether the turn that runs in `thread` was stopped, here or elsewhere, and has not ended:
    /// nothing that is sent reaches its agent any more (`runStopRequested`). However long that takes.
    #[must_use]
    pub(crate) fn is_stopping(&self, thread: &str) -> bool {
        let pressed = self.turn_stops.get(thread);
        let pressed = pressed.and_then(|stop| stop.run.as_deref());
        if let Some(view) = self.loaded_view(thread) {
            return doing::running(view)
                .is_some_and(|run| run.stop_asked || pressed == Some(run.id.as_str()));
        }
        let row = self.view.shell.thread(thread);
        row.zip(pressed)
            .is_some_and(|(row, run)| row.facts.runs(run))
    }

    /// What is loaded of `thread`, where it is the open one or a side chat.
    fn loaded_view(&self, thread: &str) -> Option<&ThreadView> {
        let open = self.thread().filter(|view| view.id == thread);
        open.or_else(|| self.side_chat(thread)?.view())
    }

    /// Forgets each Stop whose turn has ended. "Retry" of a workspace's preparation begins the same
    /// run again, here or in another window, and that one was not stopped.
    pub(super) fn settle_stops(&mut self) {
        let mut stops = std::mem::take(&mut self.turn_stops);
        stops.retain(|thread, stop| {
            let Some(run) = stop.run.as_deref() else {
                return true;
            };
            if let Some(view) = self.loaded_view(thread) {
                let mut runs = view.runs.iter();
                return runs.all(|one| one.id != run || one.status == RunStatus::Running);
            }
            // The list may not have heard of the run yet.
            let row = self.view.shell.thread(thread);
            row.is_none_or(|row| row.facts.run().0 != Some(run) || row.facts.runs(run))
        });
        self.turn_stops = stops;
    }

    /// Whether "Send now" of a queued message has to wait until the turn has stopped. Not for a
    /// command, which has a turn of its own, nor while that turn is a compaction, which is skipped
    /// (`stopBlocksPromotion`).
    #[must_use]
    pub(crate) fn stop_blocks(&self, one: &Queued) -> bool {
        self.open_is_stopping() && !one.is_command() && !self.thread().is_some_and(doing::compacts)
    }

    /// [`Self::is_stopping`] of the open thread.
    #[must_use]
    pub(crate) fn open_is_stopping(&self) -> bool {
        self.thread_id()
            .is_some_and(|thread| self.is_stopping(thread))
    }

    fn running_run(&self) -> Option<&str> {
        let runs = self.thread()?.runs.iter().rev();
        let mut running = runs.filter(|run| run.status == RunStatus::Running);
        running.next().map(|run| run.id.as_str())
    }

    pub fn stop(&mut self, now: Millis) {
        if self.turn_stopping(now) {
            return;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let run = self.running_run().map(str::to_owned);
        self.notice = None;
        self.press_stop(thread, run, now, |main, why| main.notice = Some(why));
    }

    /// Stops what runs in `thread`, and keeps in mind that this was pressed. `refused` is told why
    /// the server did not.
    pub(super) fn press_stop(
        &mut self,
        thread: String,
        run: Option<String>,
        asked: Millis,
        refused: impl FnOnce(&mut Self, String) + 'static,
    ) {
        // What waits to be sent was meant for the turn that ends. Its words are in the field still.
        self.cancel_held(&thread);
        self.turn_stops
            .insert(thread.clone(), TurnStop { run, asked });
        let command = Call::command(background::stop(&thread));
        self.call(command, move |main, answer| {
            if let Err(refusal) = answer {
                main.turn_stops.remove(&thread);
                let said = Some(refusal.text).filter(|text| !text.is_empty());
                refused(main, said.unwrap_or_else(|| INTERRUPT_FAILED.to_owned()));
            }
        });
    }
}

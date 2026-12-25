//! The lines over the message field that offer something to do: force stop an agent that ignores
//! Stop, resume or clear its goal, put the thread's branch back, and what to do about a usage limit.

use std::cell::RefCell;
use std::collections::HashSet;

use talia_native_client::Call;
use talia_native_client::commands::{self, Delivery};
use talia_native_client::time::Millis;
use talia_native_client::turns::banners::{self, FORCE_STOP, Goal, GoalLine, LimitLine, RunStop};
use talia_native_client::turns::plan;

use super::Main;
use super::notices::Notice;
use super::pill_notices::Over;

#[derive(Default)]
pub struct State {
    /// The thread a Force stop is on its way for.
    forcing: Option<String>,
    /// The thread a change about a usage limit is on its way for.
    limiting: Option<String>,
    /// Usage limit notices that were put away, by run and reset.
    limits_dismissed: HashSet<String>,
    /// Branch notices that were put away.
    branches_dismissed: HashSet<String>,
    /// The branch notice that was last drawn: it stays when the field is emptied.
    branch_shown: RefCell<Option<String>>,
    /// The branch notice whose restore waits to be confirmed.
    restoring: Option<String>,
    /// When that question came up, by Rune's clock.
    restore_shown: Option<f64>,
    /// Its "Cancel" has been given the keyboard.
    restore_focused: bool,
}

/// A thread that last ran on another branch than is checked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Branches {
    pub thread: String,
    pub checked_out: String,
    /// Putting it back asks first, since something is not committed.
    pub confirm: bool,
}

impl Main {
    /// The Stop the open thread waits on, if it is worth a line: one for what a turn left running
    /// only while that still runs.
    #[must_use]
    pub fn pending_stop(&self) -> Option<&RunStop> {
        let stop = self.thread()?.stop.as_ref()?;
        let (user, own) = self.background_lines();
        (!stop.background || user.is_some() || own.is_some()).then_some(stop)
    }

    #[must_use]
    pub fn can_force_stop(&self) -> bool {
        self.server_config().value()["environment"]["capabilities"]["threadForceStop"] == true
    }

    #[must_use]
    pub fn forcing_stop(&self) -> bool {
        self.turns.banners.forcing.as_deref() == self.thread_id()
    }

    pub fn force_stop(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(stop) = self.pending_stop().filter(|stop| stop.unresponsive) else {
            return;
        };
        if !self.can_force_stop() || self.turns.banners.forcing.is_some() {
            return;
        }
        let payload = banners::force_stop(&thread, &stop.run);
        self.send_force_stop(thread, payload);
    }

    /// Force stop from the list of a machine's heaviest agents, whatever run the thread is on.
    pub(crate) fn force_stop_agent(&mut self, thread: &str) {
        if !self.can_force_stop() || self.turns.banners.forcing.is_some() {
            return;
        }
        let payload = serde_json::json!({"threadId": thread});
        self.send_force_stop(thread.to_owned(), payload);
    }

    #[must_use]
    pub(crate) fn forcing_agent(&self, thread: &str) -> bool {
        self.turns.banners.forcing.as_deref() == Some(thread)
    }

    fn send_force_stop(&mut self, thread: String, payload: serde_json::Value) {
        self.turns.banners.forcing = Some(thread);
        self.call(Call::change(FORCE_STOP, payload), |main, answer| {
            main.turns.banners.forcing = None;
            match answer {
                Ok(answer) => {
                    if let Some((title, text)) = banners::forced(&answer) {
                        let notice = Notice::info(title);
                        main.notify(match text {
                            Some(text) => notice.text(text),
                            None => notice,
                        });
                    }
                }
                Err(refusal) => {
                    let notice = Notice::error("Could not force stop the agent");
                    main.notify(notice.text(refusal.text));
                }
            }
        });
    }

    /// The open thread's goal, and what its line says.
    #[must_use]
    pub fn goal(&self) -> Option<(&Goal, GoalLine)> {
        let row = self.thread_row()?;
        let goal = row.goal.as_deref()?;
        let providers = self.server_config().value()["providers"].as_array();
        let driver = providers
            .into_iter()
            .flatten()
            .find(|one| one["instanceId"] == row.provider.as_str())
            .and_then(|one| one["driver"].as_str())
            .unwrap_or(&row.provider);
        Some((goal, banners::goal_line(goal, driver, self.is_running())))
    }

    /// Sends `/goal resume` or `/goal clear` by itself, as the web app does; what is typed stays.
    pub fn goal_command(&mut self, command: &'static str) {
        let Some(row) = self.thread_row() else {
            return;
        };
        let (thread, planning) = (row.id.clone(), row.plan_mode);
        let failed = if command == banners::CLEAR_GOAL {
            "Failed to clear goal."
        } else {
            "Failed to resume goal."
        };
        let leave = planning.then(|| plan::leave_plan_mode(&self.new_id("command"), &thread));
        let delivery = if self.is_running() {
            Delivery::Steer
        } else {
            Delivery::Auto
        };
        let id = self.new_id("command");
        let message = commands::message(&id, &thread, command, delivery);
        self.notice = None;
        let asked = thread.clone();
        let send = move |main: &mut Main| {
            main.call(Call::command(message), move |main, answer| {
                if answer.is_err() {
                    main.say(Some(&thread), failed);
                }
            });
        };
        let Some(leave) = leave else {
            return send(self);
        };
        // As in the web app: where plan mode cannot be left, that is said and nothing is sent.
        self.call(Call::command(leave), move |main, answer| match answer {
            Ok(_) => send(main),
            Err(refusal) => main.say(Some(&asked), refusal.text),
        });
    }

    /// The thread's branch and the checked out one, where they differ.
    pub(super) fn branches(&self) -> Option<(String, String)> {
        let row = self.thread_row()?;
        // Without the folder's own status there is nothing to say and nothing to record.
        let changes = self.own_changes();
        let checkout = changes.filter(|checkout| checkout.cwd == row.cwd)?;
        let (was, now) = banners::branch_mismatch(
            row.branch.as_deref(),
            checkout.branch.as_deref(),
            row.worktree,
        )?;
        Some((was.to_owned(), now.to_owned()))
    }

    fn branch_key(&self, was: &str, now: &str) -> String {
        format!("{}:{was}:{now}", self.thread_id().unwrap_or_default())
    }

    /// The notice that the branch changed. As in the web app it comes up once something is written.
    #[must_use]
    pub fn branch_changed(&self) -> Option<Branches> {
        let (was, now) = self.branches()?;
        let key = self.branch_key(&was, &now);
        let state = &self.turns.banners;
        if state.branches_dismissed.contains(&key) {
            return None;
        }
        let written = !self.draft.text.trim().is_empty()
            || !self.pictures().is_empty()
            || !self.files().is_empty();
        let shown = state.branch_shown.borrow().as_deref() == Some(key.as_str());
        if !written && !shown {
            return None;
        }
        *state.branch_shown.borrow_mut() = Some(key.clone());
        Some(Branches {
            thread: was,
            checked_out: now,
            confirm: state.restoring.as_deref() == Some(key.as_str()),
        })
    }

    pub fn dismiss_branch(&mut self) {
        if let Some((was, now)) = self.branches() {
            let key = self.branch_key(&was, &now);
            self.turns.banners.restoring = None;
            self.turns.banners.branches_dismissed.insert(key);
        }
    }

    /// Checks the thread's branch out again. With uncommitted changes it asks first.
    pub fn restore_branch(&mut self, confirmed: bool) {
        let Some((was, now)) = self.branches() else {
            return;
        };
        let dirty = self.own_changes().is_some_and(|one| one.dirty);
        if dirty && !confirmed {
            self.turns.banners.restoring = Some(self.branch_key(&was, &now));
            self.turns.banners.restore_shown = None;
            self.turns.banners.restore_focused = false;
            self.unfold_notice(Over::Switch);
            return;
        }
        self.turns.banners.restoring = None;
        self.choose_branch(&was);
    }

    pub(crate) fn switch_question_shown(&mut self, clock: f64) {
        self.turns.banners.restore_shown = Some(clock);
    }

    /// Whether "Cancel" is to take the keyboard: once, however often the pill draws it anew.
    pub(crate) fn switch_question_focuses(&mut self) -> bool {
        !std::mem::replace(&mut self.turns.banners.restore_focused, true)
    }

    /// Whether a press of the pointer may answer it: not until a double click would be over.
    #[must_use]
    pub(crate) fn takes_switch_answer(&self, clock: f64, double_click: f64) -> bool {
        let shown = self.turns.banners.restore_shown;
        shown.is_some_and(|shown| clock - shown >= double_click.max(0.5))
    }

    pub fn keep_branch(&mut self) {
        self.turns.banners.restoring = None;
    }

    /// A message goes on on the checked out branch, which the thread records first.
    pub(super) fn record_branch(&mut self) {
        let Some((_, now)) = self.branches() else {
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let id = self.new_id("command");
        let command = commands::branch(&id, &thread, &now);
        self.call(Call::command(command), move |main, answer| {
            if let Err(refusal) = answer {
                main.say(Some(&thread), refusal.text);
            }
        });
    }

    /// The usage limit that ended the latest run, and what can be done about it.
    #[must_use]
    pub fn limit_line(&self, now: Millis) -> Option<LimitLine> {
        let limited = self.thread_row()?.limited.as_deref()?;
        let asks = self.approvals().next().is_some() || self.question().is_some();
        let line = limited.line(asks, now);
        let key = self.limit_key(&line);
        (!self.turns.banners.limits_dismissed.contains(&key)).then_some(line)
    }

    fn limit_key(&self, line: &LimitLine) -> String {
        let reset = self.thread_row().and_then(|row| row.limited.as_ref());
        let reset = reset.and_then(|limited| limited.reset_at.as_deref());
        format!("{}:{}", line.run, reset.unwrap_or_default())
    }

    pub fn dismiss_limit(&mut self, now: Millis) {
        if let Some(line) = self.limit_line(now) {
            let key = self.limit_key(&line);
            self.turns.banners.limits_dismissed.insert(key);
        }
    }

    /// A change about the limit is on its way.
    #[must_use]
    pub fn limit_saving(&self) -> bool {
        self.turns.banners.limiting.as_deref() == self.thread_id()
    }

    /// Snoozes until the reset or wakes, or with `resume` arms or cancels resuming at it.
    pub fn change_limit(&mut self, resume: bool, now: Millis) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(line) = self.limit_line(now) else {
            return;
        };
        let choice = if resume { &line.resume } else { &line.snooze };
        let Some(choice) = choice.as_ref().filter(|choice| !choice.disabled) else {
            return;
        };
        let Some(reset) = &line.reset_at else {
            return;
        };
        if self.turns.banners.limiting.is_some() {
            return;
        }
        let id = self.new_id("command");
        let (snooze, resumes) = match resume {
            true => (None, Some(choice.value)),
            false => (Some(choice.value), None),
        };
        let command = banners::recover(&id, &thread, &line.run, reset, snooze, resumes);
        self.turns.banners.limiting = Some(thread);
        self.notice = None;
        self.call(Call::command(command), move |main, answer| {
            main.turns.banners.limiting = None;
            if let Err(refusal) = answer {
                let what = if resume {
                    "Could not change auto-resume"
                } else {
                    "Could not snooze thread"
                };
                main.notify(Notice::error(what).text(refusal.text));
            }
        });
    }

    /// When a line changes by itself: a Stop's time counts seconds, a limit's countdown minutes.
    #[must_use]
    pub fn banners_due(&self, now: Millis) -> Option<Millis> {
        let second = self.pending_stop().map(|_| now - now % 1_000 + 1_000);
        let limited = self.thread_row().and_then(|row| row.limited.as_ref());
        let minute = limited.map(|_| now - now % 60_000 + 60_000);
        second.into_iter().chain(minute).min()
    }
}

//! The list as the server will have it once it has done what it was just told. A press shows at
//! once and not only after the way there and back: each command that was sent changes the row of its
//! thread here as the server changes the thread (`dispatchThreadMutation`), and the row goes where
//! the server will put it. Until when is the app's to say (`app/outbox.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use super::{Section, ShellView, ThreadRow, ThreadState, order, sort};
use crate::thread_groups::{Group, Member};
use crate::threads::outbox::Change;
use crate::threads::snooze;
use crate::time::{Millis, millis};
use crate::usage::iso;

/// What one command makes of the row of its thread.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    Settle,
    /// An undo gives back when the thread had been taken out of the settled ones before.
    Unsettle(Option<Option<String>>),
    Snooze(String),
    Wake,
    Pin(Option<String>),
    Unpin,
    /// Its place among the active ones.
    Place(String),
    Unread,
    Title(String),
    Group(Option<Group>),
    /// The list leaves it out.
    Archive,
}

impl Effect {
    /// None for a command whose result only the server knows, or that no row shows.
    #[must_use]
    pub fn of(command: &Value) -> Option<Self> {
        let text = |name: &str| command[name].as_str().map(str::to_owned);
        Some(match command["type"].as_str()? {
            "thread.settle" => Self::Settle,
            "thread.unsettle" => Self::Unsettle(
                { command.get("restoreUnsettledAt") }.map(|at| at.as_str().map(str::to_owned)),
            ),
            "thread.snooze" => Self::Snooze(text("snoozedUntil")?),
            "thread.unsnooze" => Self::Wake,
            "thread.pin" => Self::Pin(text("orderKey")),
            "thread.unpin" => Self::Unpin,
            "thread.active.reorder" => Self::Place(text("orderKey")?),
            "thread.mark-unread" => Self::Unread,
            "thread.metadata.update" => Self::Title(text("title")?),
            "thread.group.set" => Self::Group(match &command["group"] {
                Value::Null => None,
                group => Some(serde_json::from_value(group.clone()).ok()?),
            }),
            "thread.archive" => Self::Archive,
            _ => return None,
        })
    }
}

/// What was asked of a thread and is not in the server's list yet, in the order it was sent.
#[derive(Clone, Debug)]
pub struct Ahead {
    pub thread: String,
    pub effects: Vec<Effect>,
    /// When, by the clock of [`ShellView::clock`].
    pub at: Millis,
}

impl ShellView {
    /// The time it is at the server, as far as its list says: a clock here that is behind would
    /// put what was just done under what was done before.
    #[must_use]
    pub fn clock(&self, now: Millis) -> Millis {
        let written = self.threads.iter().filter_map(|row| row.facts.updated_at());
        written.max().map_or(now, |newest| newest.max(now))
    }

    /// The list with what was just asked done to it; none when that is nothing of it.
    #[must_use]
    pub fn with_ahead(&self, ahead: &[Ahead], now: Millis) -> Option<Self> {
        let rows = self.threads.iter().enumerate();
        let places: HashMap<&str, usize> = rows.map(|(at, row)| (row.id.as_str(), at)).collect();
        let mut shown = None;
        for one in ahead {
            let Some(&at) = places.get(one.thread.as_str()) else {
                continue;
            };
            let shown = shown.get_or_insert_with(|| self.clone());
            for effect in &one.effects {
                let sleeps = match effect {
                    Effect::Group(Some(group)) => shown.sleeps_with(at, &group.id, now),
                    _ => None,
                };
                let row = Arc::make_mut(&mut shown.threads[at]);
                row.foresee(effect, one.at, now);
                if let Some(until) = sleeps {
                    row.snooze_until(&until);
                }
            }
        }
        let mut shown = shown?;
        sort(&mut shown.threads);
        Some(shown)
    }

    /// Until when the thread sleeps once it is in `group`: with the last of its members, where all
    /// of them sleep and nothing of the thread asks for the user (`joinedGroupSnooze`).
    fn sleeps_with(&self, at: usize, group: &str, now: Millis) -> Option<String> {
        let row = &self.threads[at];
        let member = |row: &ThreadRow| row.group.as_ref().is_some_and(|it| it.group.id == group);
        let calls = row.facts.raised_hand()
            || matches!(
                row.state,
                ThreadState::NeedsApproval | ThreadState::NeedsInput | ThreadState::Failed
            );
        let stays = member(row) || row.pinned || row.is_settled() || row.snooze.is_some();
        if stays || calls || !row.can_snooze(now) {
            return None;
        }
        let mut last: Option<&super::Snooze> = None;
        for row in self.threads.iter().filter(|row| row.listed && member(row)) {
            let snooze = row.snooze.as_ref().filter(|snooze| snooze.until > now)?;
            if last.is_none_or(|last| snooze.until > last.until) {
                last = Some(snooze);
            }
        }
        last.map(|snooze| snooze.written.clone())
    }

    /// The list without these threads.
    #[must_use]
    pub fn without(&self, gone: &[String]) -> Self {
        let mut view = self.clone();
        view.threads.retain(|row| !gone.contains(&row.id));
        view
    }
}

impl ThreadRow {
    /// Whether the server takes an archive of it, as far as its row says.
    #[must_use]
    pub fn takes_archive(&self) -> bool {
        // A task it gave away and that runs is among its work in the background.
        self.can_archive && !self.facts.held()
    }

    /// Settling would end its work in the background, and what was just written to it waits for
    /// its turn: the server refuses both.
    fn takes_settle(&self, now: Millis) -> bool {
        self.takes(&Change::Settle, now)
            && !self.facts.held()
            && !snooze::waits_for_a_run(self.unadopted, now)
    }

    fn foresee(&mut self, effect: &Effect, at: Millis, now: Millis) {
        match effect {
            // What the server refuses is not shown first.
            Effect::Settle if self.takes_settle(now) => self.settle(&iso(at)),
            Effect::Snooze(until) => {
                let snoozed_until = until.clone();
                let just_written = snooze::waits_for_a_run(self.unadopted, now);
                if self.takes(&Change::Snooze { snoozed_until }, now) && !just_written {
                    self.snooze_until(until);
                }
            }
            Effect::Unsettle(restored) => self.unsettle(restored.as_ref(), at),
            Effect::Wake => self.end_snooze(),
            Effect::Pin(key) => self.pin(key.as_deref(), at),
            Effect::Unpin => {
                (self.pinned, self.pin_key) = (false, None);
                self.stand(at);
            }
            Effect::Place(key) if !self.pinned && !self.is_settled() => self.place(key, at),
            Effect::Unread => self.unread(),
            Effect::Title(title) => {
                self.title.clone_from(title);
                (self.retitling, self.retitling_since) = (false, None);
            }
            Effect::Group(group) => {
                self.group = group.clone().map(|group| {
                    Arc::new(Member {
                        group,
                        created: self.created.unwrap_or_default(),
                        anchor: self.made(),
                        run: self
                            .run
                            .requested
                            .max(self.run.completed)
                            .unwrap_or_default(),
                        stamped: self.active_at,
                    })
                });
            }
            Effect::Settle | Effect::Place(_) | Effect::Archive => {}
        }
    }

    /// Also where the server settled it by itself.
    fn is_settled(&self) -> bool {
        self.settled || self.settled_at.is_some()
    }

    fn left_settled(&self) -> Option<Millis> {
        self.unsettled_at.as_deref().and_then(millis)
    }

    /// When it was made, or last taken out of the settled ones.
    fn made(&self) -> Millis {
        self.created.max(self.left_settled()).unwrap_or_default()
    }

    /// When the server's dates say that it last returned to the list.
    fn returned(&self) -> Millis {
        let runs = self.run.requested.max(self.run.completed);
        self.made().max(runs.unwrap_or_default())
    }

    /// Its section and its place there by what is said of it now, or those it has once it is awake.
    fn stand(&mut self, at: Millis) {
        let awake = if self.is_settled() {
            let settled = self.settled_at.as_deref().and_then(millis);
            (Section::Settled, settled.unwrap_or(at))
        } else if self.pinned {
            (Section::Active, self.created.unwrap_or_default())
        } else if self.glance.at_work && self.asking.is_none() {
            (Section::Working, self.sent)
        } else {
            (Section::Active, self.returned())
        };
        self.since = (awake.0 == Section::Working)
            .then(|| self.run.started.or(self.run.requested))
            .flatten();
        if let Some(snooze) = &mut self.snooze {
            snooze.awake = awake;
        } else if self.section != Section::Unlisted {
            (self.section, self.order) = awake;
        }
    }

    /// Its place among the active ones by its own dates.
    fn sort_anew(&mut self) {
        let key = self.active_key.as_deref();
        self.active_sort = order::sort_key(key, self.active_at, self.returned());
        self.made_sort = key.map_or_else(|| order::implied(self.made()), str::to_owned);
        let (anchor, stamped) = (self.made(), self.active_at);
        if let Some(group) = &mut self.group {
            let group = Arc::make_mut(group);
            (group.anchor, group.stamped) = (anchor, stamped);
        }
    }

    pub(super) fn settle(&mut self, at: &str) {
        (self.settled, self.pinned, self.pin_key) = (true, false, None);
        self.settled_at = Some(at.to_owned());
        self.snooze = None;
        // The time it was last taken back goes with its place.
        if self.active_key.take().is_some() {
            (self.active_at, self.unsettled_at) = (None, None);
            self.unsettled_guessed = false;
            self.sort_anew();
        }
        self.stand(self.order);
        self.say_settled();
    }

    fn say_settled(&mut self) {
        if let Some(limited) = &mut self.limited {
            Arc::make_mut(limited).settled = self.settled;
        }
    }

    fn unsettle(&mut self, restored: Option<&Option<String>>, at: Millis) {
        if !self.is_settled() {
            return;
        }
        (self.settled, self.settled_at) = (false, None);
        let left = restored.map_or_else(|| Some(iso(at)), Clone::clone);
        // Given back as it was, it stands where it stood: that can be by a return that only this
        // app has seen (`returns.rs`).
        if left != self.unsettled_at {
            self.unsettled_at = left;
            self.unsettled_guessed = restored.is_none();
            self.stirred = self.stirred.max(self.made());
            self.sort_anew();
        }
        self.stand(at);
        self.say_settled();
    }

    pub(super) fn snooze_until(&mut self, written: &str) {
        let Some(until) = millis(written) else {
            return;
        };
        let awake = match &self.snooze {
            Some(snooze) => snooze.awake,
            None => (self.section, self.order),
        };
        self.snooze = Some(super::Snooze {
            until,
            written: written.to_owned(),
            awake,
        });
        if self.section != Section::Unlisted {
            self.section = Section::Snoozed;
        }
        self.order = -until;
    }

    fn end_snooze(&mut self) {
        let Some(snooze) = self.snooze.take() else {
            return;
        };
        self.facts.end_snooze();
        if self.section != Section::Unlisted {
            (self.section, self.order) = snooze.awake;
        }
    }

    fn pin(&mut self, key: Option<&str>, at: Millis) {
        // What the server settled by itself stays so: its pin is not seen.
        if self.is_settled() && !self.settled {
            return;
        }
        self.unsettle(None, at);
        self.end_snooze();
        if !self.pinned {
            self.pinned = true;
            self.pin_key = key.map(str::to_owned);
        }
        self.stand(at);
    }

    fn place(&mut self, key: &str, at: Millis) {
        (self.active_key, self.active_at) = (Some(key.to_owned()), Some(at));
        self.sort_anew();
    }

    /// Its latest answer counts as not seen: the time of the last visit is the one just before.
    fn unread(&mut self) {
        let Some(done) = self.run.completed.filter(|_| self.can_mark_unread) else {
            return;
        };
        self.facts.visit(done - 1);
        self.marks.visited = Some(iso(done - 1));
        self.glance.unread(&self.facts);
        if matches!(self.state, ThreadState::Idle | ThreadState::Woke) {
            self.state = if self.facts.run().1 == Some("failed") {
                ThreadState::Failed
            } else {
                ThreadState::Completed
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::{ShellFold, Thread};
    use super::*;
    use crate::notices::undo::{Done, plan};

    const AT: &str = "2026-12-21T12:00:00.000Z";

    fn now() -> Millis {
        millis(AT).expect("a time")
    }

    /// A thread whose only answer was seen.
    fn thread() -> Value {
        json!({
            "id": "t", "projectId": "p", "title": "t", "status": "completed",
            "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
            "runtimeMode": "full-access", "createdAt": "2026-12-21T09:00:00.000Z",
            "updatedAt": "2026-12-21T10:09:00.000Z",
            "latestUserMessageAt": "2026-12-21T10:05:00.000Z",
            "latestRunRequestedAt": "2026-12-21T10:05:00.000Z",
            "latestRunCompletedAt": "2026-12-21T10:08:00.000Z",
            "lastVisitedAt": "2026-12-21T10:09:00.000Z",
            "latestRunId": "r",
        })
    }

    fn with(mut thread: Value, change: &Value) -> Value {
        for (name, value) in change.as_object().expect("an object") {
            thread[name] = value.clone();
        }
        thread
    }

    fn view(thread: &Value) -> ShellView {
        let mut fold = ShellFold::default();
        fold.keep(serde_json::from_value::<Thread>(thread.clone()).expect("a thread"));
        fold.view()
    }

    fn foreseen(view: &ShellView, commands: &[Value]) -> ShellView {
        let ahead = Ahead {
            thread: "t".into(),
            effects: commands.iter().filter_map(Effect::of).collect(),
            at: now(),
        };
        assert_eq!(ahead.effects.len(), commands.len());
        view.with_ahead(&[ahead], now()).expect("the thread")
    }

    /// What the list goes by.
    fn place(view: &ShellView) -> impl PartialEq + std::fmt::Debug + use<> {
        let row = &view.threads[0];
        (
            (row.section, row.order, row.state, row.settled),
            (row.pinned, row.pin_key.clone(), row.title.clone()),
            (row.active_sort.clone(), row.made_sort.clone()),
            (row.unsettled_at.clone(), row.settled_at.clone()),
            (row.snooze.clone(), row.group.clone()),
        )
    }

    /// What is shown at once of `command` is what the list says once the server has made `change`.
    #[track_caller]
    fn becomes(before: &Value, command: Value, change: Value) {
        let shown = foreseen(&view(before), &[command]);
        assert_eq!(place(&shown), place(&view(&with(before.clone(), &change))));
    }

    #[test]
    fn each_command_shows_what_the_server_makes_of_it() {
        let active = thread();
        let settled = with(
            thread(),
            &json!({"settledOverride": "settled", "settledAt": "2026-12-21T11:00:00.000Z"}),
        );
        let pinned = with(
            thread(),
            &json!({"pinnedAt": "2026-12-21T11:00:00.000Z", "pinOrderKey": "a1"}),
        );
        let until = "2026-12-22T09:00:00.000Z";
        let asleep = with(
            thread(),
            &json!({"snoozedUntil": until, "snoozedAt": "2026-12-21T11:00:00.000Z"}),
        );
        let put = json!({"settledOverride": "settled", "settledAt": AT,
            "pinnedAt": null, "pinOrderKey": null});
        becomes(&active, json!({"type": "thread.settle"}), put.clone());
        becomes(&pinned, json!({"type": "thread.settle"}), put);
        becomes(
            &settled,
            json!({"type": "thread.unsettle", "reason": "user"}),
            json!({"settledOverride": "active", "settledAt": null, "unsettledAt": AT}),
        );
        becomes(
            &settled,
            json!({"type": "thread.unsettle", "restoreUnsettledAt": null}),
            json!({"settledOverride": "active", "settledAt": null, "unsettledAt": null}),
        );
        becomes(
            &active,
            json!({"type": "thread.snooze", "snoozedUntil": until}),
            json!({"snoozedUntil": until, "snoozedAt": AT}),
        );
        becomes(
            &asleep,
            json!({"type": "thread.unsnooze", "reason": "user"}),
            json!({"snoozedUntil": null, "snoozedAt": null}),
        );
        becomes(
            &active,
            json!({"type": "thread.pin", "orderKey": "a2"}),
            json!({"pinnedAt": AT, "pinOrderKey": "a2"}),
        );
        becomes(
            &settled,
            json!({"type": "thread.pin"}),
            json!({"pinnedAt": AT, "settledOverride": "active", "settledAt": null,
                "unsettledAt": AT}),
        );
        becomes(
            &pinned,
            json!({"type": "thread.unpin"}),
            json!({"pinnedAt": null, "pinOrderKey": null}),
        );
        becomes(
            &active,
            json!({"type": "thread.active.reorder", "orderKey": "a5"}),
            json!({"activeOrderKey": "a5", "activeOrderAt": AT}),
        );
        becomes(
            &active,
            json!({"type": "thread.mark-unread"}),
            json!({"lastVisitedAt": "2026-12-21T10:07:59.999Z"}),
        );
        becomes(
            &active,
            json!({"type": "thread.metadata.update", "title": "Winter lamps"}),
            json!({"title": "Winter lamps"}),
        );
        let group = json!({"id": "g", "name": "Lamps"});
        becomes(
            &active,
            json!({"type": "thread.group.set", "group": group}),
            json!({ "group": group }),
        );
    }

    #[test]
    fn what_was_taken_back_leaves_the_list_as_it_was() {
        let before = view(&thread());
        let shown = foreseen(
            &before,
            &[
                json!({"type": "thread.settle"}),
                json!({"type": "thread.unsettle", "restoreUnsettledAt": null}),
            ],
        );
        assert_eq!(place(&shown), place(&before));
        let shown = foreseen(
            &before,
            &[
                json!({"type": "thread.pin", "orderKey": "a1"}),
                json!({"type": "thread.unpin"}),
            ],
        );
        assert_eq!(place(&shown), place(&before));
    }

    #[test]
    fn a_working_thread_is_not_shown_as_settled() {
        let works = with(
            thread(),
            &json!({"status": "running", "activeRunId": "r", "latestRunCompletedAt": null}),
        );
        // Its turn is over, and what it started goes on.
        let goes_on = with(
            thread(),
            &json!({"pendingBackgroundTasks": [
                {"taskId": "b", "kind": "background_task", "awaited": true}
            ]}),
        );
        let just_written = with(
            thread(),
            &json!({"latestUserMessageAt": "2026-12-21T11:59:59.000Z"}),
        );
        for refuses in [&works, &goes_on, &just_written] {
            let before = view(refuses);
            let shown = foreseen(&before, &[json!({"type": "thread.settle"})]);
            assert_eq!(place(&shown), place(&before));
        }
        assert!(view(&thread()).threads[0].takes_archive());
        assert!(!view(&goes_on).threads[0].takes_archive());
        assert!(!view(&works).threads[0].takes_archive());
    }

    #[test]
    fn one_that_joins_a_sleeping_group_sleeps_with_it() {
        let group = json!({"id": "g", "name": "Lamps"});
        let member = |id: &str, until: Option<&str>| {
            with(
                thread(),
                &json!({"id": id, "group": group, "snoozedUntil": until,
                    "snoozedAt": until.map(|_| "2026-12-21T11:00:00.000Z")}),
            )
        };
        let until = |own: Value, second: Option<&str>| {
            let mut fold = ShellFold::default();
            for one in [
                own,
                member("a", Some("2026-12-22T09:00:00.000Z")),
                member("b", second),
            ] {
                fold.keep(serde_json::from_value::<Thread>(one).expect("a thread"));
            }
            let join = json!({"type": "thread.group.set", "group": group});
            let shown = foreseen(&fold.view(), &[join]);
            let row = shown.thread("t").expect("the thread");
            assert!(row.group.is_some());
            row.snoozed_until().map(str::to_owned)
        };
        let late = "2026-12-23T09:00:00.000Z";
        assert_eq!(until(thread(), Some(late)).as_deref(), Some(late));
        assert_eq!(until(thread(), None), None, "one of them is awake");
        let pinned = with(thread(), &json!({"pinnedAt": AT}));
        assert_eq!(until(pinned, Some(late)), None);
        let failed = with(thread(), &json!({"status": "failed"}));
        assert_eq!(until(failed, Some(late)), None);
    }

    #[test]
    fn a_time_that_was_guessed_is_in_no_undo() {
        let settled = with(
            thread(),
            &json!({"settledOverride": "settled", "settledAt": AT}),
        );
        let back = |commands: &[Value]| {
            let shown = foreseen(&view(&settled), commands);
            let steps = plan(Done::Settled, &shown.threads[0]);
            steps[0]
                .command("c", "t")
                .get("restoreUnsettledAt")
                .cloned()
        };
        assert_eq!(back(&[json!({"type": "thread.unsettle"})]), None);
        assert_eq!(back(&[json!({"type": "thread.pin"})]), None);
        // That one is the server's own.
        let real = "2026-12-21T11:00:00.000Z";
        let undone = json!({"type": "thread.unsettle", "restoreUnsettledAt": real});
        assert_eq!(back(&[undone]), Some(json!(real)));
    }

    #[test]
    fn only_what_a_row_shows_has_an_effect() {
        for kind in ["thread.delete", "thread.visit", "thread.runtime-mode.set"] {
            assert_eq!(Effect::of(&json!({ "type": kind })), None);
        }
        let model = json!({"type": "thread.metadata.update", "modelSelection": {}});
        assert_eq!(Effect::of(&model), None);
    }
}

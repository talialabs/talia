//! When what was typed into a file is written: the web app's save session of one file
//! (`files/fileSaveSessions.ts` over `files/fileSaveCoordinator.ts`). A write is asked for half a
//! second after the last letter, at once when the file is left, and never two at a time. Nothing
//! here does anything: each step says what is to be done.
//!
//! Beyond the web app, a write can be [`Save::refuse`]d, when the file on the disk is not the one
//! the text was made from, and nothing is written until the person has said which of the two
//! stays.

use std::mem;

use crate::time::Millis;

/// The pause after the last letter.
pub const DEBOUNCE: Millis = 500;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Something is not on the disk yet, or everything is.
    Pending(bool),
    /// Write this, and answer with [`Save::written`].
    Write(String),
    /// This is on the disk, and nothing newer is waiting.
    Saved(String),
    /// A write failed. Said once until a write succeeds.
    FailureShown,
    FailureGone,
    /// Nobody holds the file and nothing is under way.
    Closed,
}

/// `FileSaveCoordinator`.
#[derive(Debug, Default)]
struct Writes {
    latest: String,
    latest_revision: u64,
    confirmed_revision: u64,
    changed_at: Millis,
    /// The revision being written, and what it says.
    saving: Option<(u64, String)>,
    flushing: bool,
    /// The file was left during a write, so a failed write of the newest text is tried once more.
    retry_failed: bool,
    /// When the next write is due.
    due: Option<Millis>,
}

impl Writes {
    fn unconfirmed(&self) -> bool {
        self.latest_revision != self.confirmed_revision
    }
}

/// The state of one file that is being edited.
#[derive(Debug)]
pub struct Save {
    writes: Writes,
    /// A session is open: the file is held, or its last write is not over.
    open: bool,
    held: bool,
    flushing_on_release: bool,
    failure_shown: bool,
    /// What is not on the disk. It outlives the session.
    unsaved: Option<String>,
    writable: bool,
    refused: bool,
}

impl Default for Save {
    fn default() -> Self {
        Self {
            writes: Writes::default(),
            open: false,
            held: false,
            flushing_on_release: false,
            failure_shown: false,
            unsaved: None,
            writable: true,
            refused: false,
        }
    }
}

impl Save {
    /// The text that is not on the disk yet.
    #[must_use]
    pub fn unsaved(&self) -> Option<&str> {
        self.unsaved.as_deref()
    }

    /// The disk was not as expected, and the question waits.
    #[must_use]
    pub fn is_refused(&self) -> bool {
        self.refused
    }

    #[must_use]
    pub fn is_writing(&self) -> bool {
        self.writes.saving.is_some()
    }

    #[must_use]
    pub fn has_failed(&self) -> bool {
        self.failure_shown
    }

    /// When [`Save::tick`] has something to do.
    #[must_use]
    pub fn due(&self) -> Option<Millis> {
        self.writes.due
    }

    fn can_write(&self) -> bool {
        self.writable && !self.refused
    }

    /// The file is shown.
    pub fn hold(&mut self, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.held {
            return effects;
        }
        self.held = true;
        if self.open {
            if self.writes.unconfirmed() {
                effects.push(Effect::Pending(true));
            }
        } else {
            self.open = true;
            self.writes = Writes::default();
            self.flushing_on_release = false;
            self.recover(now, &mut effects);
        }
        effects
    }

    /// The file is left: what waits is written at once.
    pub fn leave(&mut self, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !mem::take(&mut self.held) {
            return effects;
        }
        self.flushing_on_release = true;
        self.flush(now, &mut effects);
        effects
    }

    /// The text as it is now. Nothing is written for a file that nobody holds.
    pub fn edit(&mut self, contents: String, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.unsaved = Some(contents.clone());
        if self.open && self.held {
            self.change(contents, now, &mut effects);
        }
        effects
    }

    /// Writes what waits now rather than after the pause.
    pub fn write_now(&mut self, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.open {
            self.writes.due = None;
            self.writes.flushing = true;
            self.writes.retry_failed = self.writes.saving.is_some();
            self.persist(now, &mut effects);
        }
        effects
    }

    pub fn tick(&mut self, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.writes.due.is_some_and(|due| due <= now) {
            self.writes.due = None;
            self.persist(now, &mut effects);
        }
        effects
    }

    /// The answer to an [`Effect::Write`].
    pub fn written(&mut self, succeeded: bool, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some((revision, contents)) = self.writes.saving.take() else {
            return effects;
        };
        let mut confirmed = false;
        if succeeded {
            self.writes.confirmed_revision = revision;
            if mem::take(&mut self.failure_shown) {
                effects.push(Effect::FailureGone);
            }
            // Text that is newer than what was written stays unsaved.
            if self.unsaved.as_ref() == Some(&contents) {
                self.unsaved = None;
                effects.push(Effect::Saved(contents));
                confirmed = true;
            }
        } else if !mem::replace(&mut self.failure_shown, true) {
            effects.push(Effect::FailureShown);
        }
        let wrote_latest = revision == self.writes.latest_revision;
        let retry = self.writes.retry_failed && !succeeded && wrote_latest;
        if wrote_latest {
            self.writes.retry_failed = false;
        }
        if wrote_latest && !retry {
            if confirmed {
                effects.push(Effect::Pending(false));
            }
            self.settle(now, &mut effects);
            return effects;
        }
        if self.writes.flushing {
            self.persist(now, &mut effects);
        } else {
            let waited = now - self.writes.changed_at;
            self.writes.due = Some(now + (DEBOUNCE - waited).max(0));
        }
        effects
    }

    /// Whether writing is possible: there is a connection that may write. Regaining it takes up
    /// what is unsaved.
    pub fn set_writable(&mut self, writable: bool, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        let regained = writable && !self.writable;
        self.writable = writable;
        if regained && self.open {
            self.recover(now, &mut effects);
        }
        effects
    }

    /// The write did not reach the server. Its text stays, and is taken up when writing is
    /// possible again.
    pub fn lost(&mut self, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.writable = false;
        if self.writes.saving.take().is_some() {
            self.writes.due = None;
            self.settle(now, &mut effects);
        }
        effects
    }

    /// The write was not made, because the disk says something else than what the text was made
    /// from.
    pub fn refuse(&mut self, now: Millis) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.refused = true;
        self.writes.saving = None;
        self.writes.due = None;
        self.settle(now, &mut effects);
        effects
    }

    /// The person's text stays: it is written at once.
    pub fn keep_mine(&mut self, now: Millis) -> Vec<Effect> {
        self.refused = false;
        let mut effects = Vec::new();
        if self.open {
            self.recover(now, &mut effects);
            effects.extend(self.write_now(now));
        }
        effects
    }

    /// The disk's text stays: what was typed is given up.
    pub fn give_up(&mut self) -> Vec<Effect> {
        self.refused = false;
        self.unsaved = None;
        self.writes = Writes::default();
        let mut effects = Vec::new();
        if mem::take(&mut self.failure_shown) {
            effects.push(Effect::FailureGone);
        }
        effects.push(Effect::Pending(false));
        effects
    }

    fn change(&mut self, contents: String, now: Millis, effects: &mut Vec<Effect>) {
        let writes = &mut self.writes;
        writes.flushing = false;
        writes.retry_failed = false;
        writes.latest = contents;
        writes.latest_revision += 1;
        writes.changed_at = now;
        writes.due = Some(now + DEBOUNCE);
        effects.push(Effect::Pending(true));
    }

    fn recover(&mut self, now: Millis, effects: &mut Vec<Effect>) {
        if !self.can_write() {
            return;
        }
        if let Some(unsaved) = self.unsaved.clone() {
            self.change(unsaved, now, effects);
        }
    }

    fn flush(&mut self, now: Millis, effects: &mut Vec<Effect>) {
        self.writes.due = None;
        self.writes.flushing = true;
        self.writes.retry_failed = self.writes.saving.is_some();
        self.persist(now, effects);
    }

    fn persist(&mut self, now: Millis, effects: &mut Vec<Effect>) {
        if self.writes.saving.is_some() {
            return;
        }
        if !self.writes.unconfirmed() || !self.can_write() {
            self.settle(now, effects);
            return;
        }
        let writes = &mut self.writes;
        writes.saving = Some((writes.latest_revision, writes.latest.clone()));
        effects.push(Effect::Write(writes.latest.clone()));
    }

    fn settle(&mut self, now: Millis, effects: &mut Vec<Effect>) {
        self.writes.flushing = false;
        self.writes.retry_failed = false;
        if !mem::take(&mut self.flushing_on_release) {
            return;
        }
        if !self.held {
            self.open = false;
            effects.push(Effect::Closed);
        } else if self.writes.unconfirmed() {
            // Held again while the flush failed: tried once more.
            self.recover(now, effects);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    const EXPECTED: &str = include_str!("../../tests/upstream/expected/file_saves.json");

    fn word(effect: Effect) -> Option<String> {
        Some(match effect {
            Effect::Pending(pending) => format!("pending {pending}"),
            Effect::Write(contents) => format!("write {contents}"),
            Effect::Saved(contents) => format!("saved {contents}"),
            Effect::FailureShown => "failure shown".to_owned(),
            Effect::FailureGone => "failure gone".to_owned(),
            Effect::Closed => "closed".to_owned(),
        })
    }

    /// The clock of `file_saves.mjs`: a timer that is due fires at its own time.
    fn pass(save: &mut Save, now: &mut Millis, until: Millis, trace: &mut Vec<String>) {
        while let Some(due) = save.due().filter(|due| *due <= until) {
            *now = due;
            trace.extend(save.tick(due).into_iter().filter_map(word));
        }
        *now = until;
    }

    fn run(steps: &[Value]) -> Vec<String> {
        let mut save = Save::default();
        let mut now = 0;
        let mut trace = Vec::new();
        for step in steps {
            let what = step[0].as_str().expect("a step");
            let shown = match &step[1] {
                Value::Null => String::new(),
                Value::String(text) => text.clone(),
                other => other.to_string(),
            };
            trace.push(format!("> {what} {shown}").trim().to_owned());
            let effects = match what {
                "open" => save.hold(now),
                "leave" => save.leave(now),
                "type" => save.edit(shown, now),
                "answer" if save.is_writing() => save.written(shown == "ok", now),
                "writable" => save.set_writable(step[1] == true, now),
                "wait" => {
                    let until = now + step[1].as_i64().expect("a time");
                    pass(&mut save, &mut now, until, &mut trace);
                    Vec::new()
                }
                _ => Vec::new(),
            };
            trace.extend(effects.into_iter().filter_map(word));
        }
        trace
    }

    #[test]
    fn writes_are_made_when_the_web_app_makes_them() {
        let expected: Value = serde_json::from_str(EXPECTED).expect("the recording");
        let cases = expected.as_object().expect("cases");
        assert!(cases.len() >= 19);
        for (name, case) in cases {
            let wanted: Vec<&str> = case["trace"]
                .as_array()
                .expect("a trace")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let steps = case["steps"].as_array().expect("steps");
            assert_eq!(run(steps), wanted, "{name}");
        }
    }

    #[test]
    fn a_refused_write_waits_for_the_answer() {
        let mut save = Save::default();
        save.hold(0);
        save.edit("mine".to_owned(), 0);
        assert_eq!(save.tick(DEBOUNCE), [Effect::Write("mine".to_owned())]);
        assert_eq!(save.refuse(600), []);
        // Nothing is written while the question waits, however long, whatever is typed.
        save.edit("mine too".to_owned(), 700);
        assert_eq!(save.tick(5000), []);
        assert_eq!(save.write_now(5000), []);
        assert_eq!(save.leave(5000), [Effect::Closed]);
        assert_eq!(save.hold(6000), []);
        assert_eq!(save.unsaved(), Some("mine too"));
        assert_eq!(
            save.keep_mine(7000),
            [Effect::Pending(true), Effect::Write("mine too".to_owned())]
        );
        assert_eq!(
            save.written(true, 7100),
            [Effect::Saved("mine too".to_owned()), Effect::Pending(false)]
        );

        save.edit("other".to_owned(), 8000);
        save.tick(8500);
        save.refuse(8600);
        assert_eq!(save.give_up(), [Effect::Pending(false)]);
        assert_eq!(save.unsaved(), None);
        assert_eq!(save.tick(20_000), []);
    }

    #[test]
    fn text_is_kept_while_the_server_is_out_of_reach() {
        let mut save = Save::default();
        save.hold(0);
        save.edit("a".to_owned(), 0);
        save.tick(DEBOUNCE);
        assert_eq!(save.lost(600), []);
        assert_eq!(save.leave(700), [Effect::Closed]);
        assert_eq!(save.unsaved(), Some("a"));
        assert_eq!(save.set_writable(true, 800), []);
        assert_eq!(save.hold(900), [Effect::Pending(true)]);
        assert_eq!(save.tick(1400), [Effect::Write("a".to_owned())]);
    }
}

//! The offer to compact a thread whose prompt cache has run out, as the message field makes it: the
//! next message goes behind a compaction of its own, unless the user would rather keep the whole
//! history. Nothing is sent before the user presses Send.

use std::collections::HashSet;

use serde_json::{Value, json};
use talia_native_client::everywhere::Change;
use talia_native_client::time::Millis;
use talia_native_client::turns::resume;

use crate::app::Main;

/// Where this device keeps the providers the user told never to ask again.
const DISMISSED: &str = "resumeCompactionDismissed";

#[derive(Default)]
pub struct State {
    /// The last look at the clock: the offer stands by what this says.
    now: Millis,
    /// The threads whose next message keeps the whole history.
    keeps: HashSet<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offer {
    /// What the history holds.
    pub tokens: u64,
    /// The user would rather send all of it.
    pub keep: bool,
}

impl Main {
    /// "Compact idle threads", for every provider that has no choice of its own.
    #[must_use]
    pub fn idle_compaction(&self) -> resume::Mode {
        resume::global_mode(self.server_config().settings())
    }

    /// Whether the server knows all three choices.
    #[must_use]
    pub fn reads_compaction_modes(&self) -> bool {
        resume::reads_modes(self.server_config().settings())
    }

    pub fn set_idle_compaction(&mut self, mode: resume::Mode) {
        if !self.may_write_settings() {
            return;
        }
        let patch = resume::patch(self.server_config().settings(), mode);
        self.share_for_all(Change::Compaction(mode));
        self.change_settings(json!({ "patch": patch }));
    }

    /// What the message field offers for the open thread.
    #[must_use]
    pub fn compaction_offer(&self) -> Option<Offer> {
        let (tokens, at) = self.compaction_due()?;
        let thread = self.thread_id()?;
        (at <= self.resume.now).then(|| Offer {
            tokens,
            keep: self.resume.keeps.contains(thread),
        })
    }

    /// The size of the history, and from when it is offered, as far as all else allows.
    fn compaction_due(&self) -> Option<(u64, Millis)> {
        let thread = self.thread()?;
        let facts = &thread.resume;
        let usage = facts.usage?;
        let selection = self.selection()?;
        let instance = &selection.instance_id;
        let provider = self.catalog().provider(instance)?;
        let at = resume::available_at(&provider.driver, usage)?;
        let config = self.server_config();
        let free = !facts.held
            && !facts.dismissed
            && !self.never_offered(instance)
            && resume::mode(config.settings(), instance) != resume::Mode::Off
            && !resume::hands_over(facts, &config.value()["providers"], instance)
            && self.new_draft().is_none()
            && !self.rewinding()
            && self.editing_queued().is_none()
            && !self.fresh_armed()
            && !self.handoff_closes_composer()
            && self.open_clone().is_none()
            && self.compact_unavailable().is_none();
        free.then_some((usage.used, at))
    }

    /// The chip beside the field: keep the whole history, or compact after all.
    pub fn toggle_keep_history(&mut self) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        // A message that waits for its files was held with the other choice.
        self.cancel_held(&thread);
        if !self.resume.keeps.remove(&thread) {
            self.resume.keeps.insert(thread);
        }
    }

    fn dismissal(&self, instance: &str) -> String {
        format!("{}:{instance}", self.quotes.environment)
    }

    fn never_offered(&self, instance: &str) -> bool {
        let kept = self.device().value(DISMISSED);
        let own = self.dismissal(instance);
        kept.as_array()
            .is_some_and(|all| all.iter().any(|one| *one == own))
    }

    /// Takes the time, and keeps a "Don't ask again" that the thread records.
    pub(super) fn resume_tick(&mut self, now: Millis) {
        self.resume.now = now;
        let dismissed = self.thread().is_some_and(|thread| thread.resume.dismissed);
        if !dismissed {
            return;
        }
        let instance = self
            .selection()
            .map(|selection| selection.instance_id.clone());
        let Some(instance) = instance.filter(|instance| !self.never_offered(instance)) else {
            return;
        };
        let own = self.dismissal(&instance);
        self.change_preference(DISMISSED, |kept| {
            let mut all = match kept {
                Value::Array(all) => all,
                _ => Vec::new(),
            };
            all.push(json!(own));
            Value::Array(all)
        });
    }

    /// When the offer comes, if nothing else changes.
    pub(super) fn resume_due(&self, now: Millis) -> Option<Millis> {
        let (_, at) = self.compaction_due()?;
        (at > now).then_some(at)
    }
}

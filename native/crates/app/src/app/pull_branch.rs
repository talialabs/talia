//! The presses on a pull request's page that bring its branch up to its base and that leave the
//! merging to the host, or take it back.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde_json::Value;
use talia_native_client::commits::pulls;
use talia_native_client::commits::refusal_words;
use talia_native_client::time::Millis;
use talia_native_client::{Call, pull_branch, pull_review};

use super::Main;
use super::commits::pulls::{Shown, Stack};
use super::notices::Notice;
use super::pages::Page;

/// The host's work on an action can take a while.
const ACT_WITHIN: Duration = Duration::from_secs(120);
/// How long a button asks to be pressed again: there is a sentence beside it to read.
const ASKS_FOR: Millis = 8_000;
/// What would be done a second time by a second press, long after the first.
fn once(action: &str) -> bool {
    action == "revert"
}

pub(crate) fn asks_twice(action: &str) -> bool {
    !matches!(action, "draft" | "reopen")
}

#[derive(Default)]
pub struct State {
    /// By page: what runs, and the number of that try.
    running: HashMap<String, (u64, &'static str)>,
    tries: u64,
    armed: Option<Armed>,
    /// What was sent once and may have been done: by page, action and head.
    asked: HashSet<(String, &'static str, String)>,
}

/// A button asks to be pressed again: what the first press named.
struct Armed {
    page: String,
    action: &'static str,
    head: String,
    method: String,
    at: Millis,
}

impl State {
    /// True when one was on its way: its answer is not heard any more.
    pub(super) fn take_over(&mut self, old: &Self) -> bool {
        // What may have been done stays so with another pairing.
        self.asked.extend(old.asked.iter().cloned());
        !old.running.is_empty()
    }
}

/// What a press was drawn for.
#[derive(Clone)]
pub struct Drawn {
    pub page: String,
    /// The head the page showed, for an update; the one a merge applies to, for auto-merge.
    pub head: Option<String>,
}

impl Main {
    /// What runs on the shown page.
    #[must_use]
    pub fn pull_branch_running(&self) -> Option<&'static str> {
        let key = self.shown_pull()?.key;
        self.pull_branch
            .running
            .get(&key)
            .map(|(_, action)| *action)
    }

    /// Whether "Auto-merge" waits for its second press.
    #[must_use]
    pub fn pull_auto_armed(&self) -> bool {
        self.pull_branch_asks("enable-auto-merge")
    }

    /// Whether "Update with rebase" waits for its second press.
    #[must_use]
    pub fn pull_rebase_armed(&self) -> bool {
        self.pull_branch_asks("update-branch")
    }

    pub(crate) fn pull_branch_asks(&self, action: &str) -> bool {
        let shown = self.shown_pull().map(|shown| shown.key);
        { self.pull_branch.armed.as_ref() }.is_some_and(|armed| {
            armed.action == action && shown.as_deref() == Some(armed.page.as_str())
        })
    }

    pub(crate) fn disarm_pull_branch(&mut self) -> bool {
        self.pull_branch.armed.take().is_some()
    }

    /// Since when the button of `action` asks.
    pub(crate) fn pull_action_asked(&self, action: &str) -> Option<Millis> {
        let armed = self.pull_branch.armed.as_ref();
        armed
            .filter(|armed| armed.action == action)
            .map(|armed| armed.at)
    }

    /// The one button's question alone: the other's button is a press elsewhere to it.
    pub(crate) fn disarm_pull_question(&mut self, key: &str, action: &str) {
        if { self.pull_branch.armed.as_ref() }
            .is_some_and(|armed| armed.page == key && armed.action == action)
        {
            self.pull_branch.armed = None;
        }
    }

    pub(super) fn disarm_pull_branch_of(&mut self, key: &str) {
        if { self.pull_branch.armed.as_ref() }.is_some_and(|armed| armed.page == key) {
            self.pull_branch.armed = None;
        }
    }

    /// What was confirmed on this page is not sent after all.
    pub(super) fn pull_branch_unsent(&mut self, key: &str) {
        self.pull_branch.running.remove(key);
    }

    /// Whether this press answers the question; the first one asks it.
    fn pull_branch_confirmed(&mut self, asked: Armed) -> bool {
        let now = asked.at;
        let answers = { self.pull_branch.armed.as_ref() }.is_some_and(|one| {
            one.page == asked.page
                && one.action == asked.action
                && one.head == asked.head
                && one.method == asked.method
                && now < one.at + ASKS_FOR
        });
        if !answers {
            self.disarm_pulls();
            self.pull_branch.armed = Some(asked);
        }
        answers
    }

    pub(super) fn pull_branch_tick(&mut self, now: Millis) -> bool {
        let over = { self.pull_branch.armed.as_ref() }.is_some_and(|one| one.at + ASKS_FOR <= now);
        if over {
            self.pull_branch.armed = None;
        }
        over
    }

    pub(super) fn pull_branch_changes_at(&self) -> Option<Millis> {
        self.pull_branch.armed.as_ref().map(|one| one.at + ASKS_FOR)
    }

    /// The shown page, if it is still the one a press was drawn for and may be acted on.
    fn branch_page(&self, drawn: &Drawn, action: &str) -> Option<Shown> {
        let shown = self.shown_pull().filter(|shown| shown.key == drawn.page)?;
        let page = self.pull_page()?;
        let detail = page.detail.as_ref()?;
        let head = if action == "update-branch" {
            detail.head_sha.as_deref()
        } else {
            page.seen_head()
        };
        let may = self.pull_may_write()
            && page.fresh
            && !page.merging
            && !self.pull_branch.running.contains_key(&shown.key)
            && !self.pull_stack_holds(&shown)
            && head == drawn.head.as_deref()
            // Runs are approved for a head that was seen, and no newer one.
            && (action != "approve-workflows"
                || detail.head_sha.is_some() && page.unseen_head().is_none())
            && pull_review::can_perform(detail, action)
            && (!matches!(action, "enable-auto-merge" | "disable-auto-merge")
                || !detail.may_be_stacked()
                || page.stack == Stack::Alone
                // A stack is switched off by its number, and not out of the queue.
                || action == "disable-auto-merge"
                    && page.stack == Stack::Stacked
                    && page.stack_number.is_some()
                    && detail.merge_queue.is_none());
        may.then_some(shown)
    }

    pub fn update_pull_branch(&mut self, drawn: &Drawn, method: &str, now: Millis) {
        self.note_time(now);
        let Some(shown) = self.branch_page(drawn, "update-branch") else {
            return;
        };
        let offered = self
            .pull_page()
            .and_then(|page| page.detail.as_ref())
            .is_some_and(|detail| pull_review::update_methods(detail).contains(&method));
        if !offered {
            return;
        }
        // A rebase rewrites what is on the host: it is asked twice.
        if method == "rebase"
            && !self.pull_branch_confirmed(Armed {
                page: shown.key.clone(),
                action: "update-branch",
                head: drawn.head.clone().unwrap_or_default(),
                method: method.to_owned(),
                at: now,
            })
        {
            return;
        }
        let payload = pull_branch::payload(
            shown.payload.clone(),
            "update-branch",
            None,
            Some(method),
            None,
        );
        let hint = (method == "rebase").then_some(pull_branch::REBASE_HINT);
        self.send_pull_branch(shown, "update-branch", payload, hint);
    }

    /// The first press asks, a second one while it asks reads the pull request again and
    /// switches auto-merge on if it still is what was asked about: the host may merge at once.
    pub fn enable_pull_auto_merge(&mut self, drawn: &Drawn, now: Millis) {
        self.note_time(now);
        let Some(shown) = self.branch_page(drawn, "enable-auto-merge") else {
            return;
        };
        let (Some(method), Some(head)) = (self.merge_method(), drawn.head.clone()) else {
            return;
        };
        let confirmed = self.pull_branch_confirmed(Armed {
            page: shown.key.clone(),
            action: "enable-auto-merge",
            head,
            method: method.clone(),
            at: now,
        });
        if !confirmed || self.pull_page().is_some_and(|page| page.reading) {
            return;
        }
        self.disarm_pulls();
        self.pull_branch.tries += 1;
        let number = self.pull_branch.tries;
        self.pull_branch
            .running
            .insert(shown.key.clone(), (number, "enable-auto-merge"));
        self.confirm_merge(shown, method, true, now);
    }

    /// Whether a revert of this head was sent already.
    #[must_use]
    pub(crate) fn pull_action_sent(&self, drawn: &Drawn, action: &'static str) -> bool {
        let head = drawn.head.clone().unwrap_or_default();
        let asked = (drawn.page.clone(), action, head);
        self.pull_branch.asked.contains(&asked)
    }

    /// Close, reopen, back to draft, revert, delete the branch, approve its workflows. What
    /// cannot be taken back by another press here asks twice.
    pub fn press_pull_action(&mut self, drawn: &Drawn, action: &'static str, now: Millis) {
        self.note_time(now);
        let Some(shown) = self.branch_page(drawn, action) else {
            return;
        };
        if self.pull_action_sent(drawn, action) {
            return;
        }
        if asks_twice(action)
            && !self.pull_branch_confirmed(Armed {
                page: shown.key.clone(),
                action,
                head: drawn.head.clone().unwrap_or_default(),
                method: String::new(),
                at: now,
            })
        {
            return;
        }
        let head = drawn.head.as_deref();
        let payload = pull_branch::payload(shown.payload.clone(), action, None, None, head);
        let sent = once(action).then(|| {
            let head = drawn.head.clone().unwrap_or_default();
            (shown.key.clone(), action, head)
        });
        if let Some(sent) = &sent {
            self.pull_branch.asked.insert(sent.clone());
        }
        self.send_pull_branch(shown, action, payload, None);
    }

    pub fn disable_pull_auto_merge(&mut self, drawn: &Drawn) {
        let Some(shown) = self.branch_page(drawn, "disable-auto-merge") else {
            return;
        };
        let mut payload = pull_branch::payload(
            shown.payload.clone(),
            "disable-auto-merge",
            None,
            None,
            None,
        );
        let page = self.pull_page();
        let stack = page.filter(|page| page.stack == Stack::Stacked);
        if let Some(number) = stack.and_then(|page| page.stack_number) {
            payload["stackNumber"] = number.into();
        }
        self.send_pull_branch(shown, "disable-auto-merge", payload, None);
    }

    pub(super) fn send_pull_branch(
        &mut self,
        shown: Shown,
        action: &'static str,
        payload: Value,
        hint: Option<&'static str>,
    ) {
        self.pull_branch.tries += 1;
        let number = self.pull_branch.tries;
        self.pull_branch
            .running
            .insert(shown.key.clone(), (number, action));
        self.disarm_pulls();
        self.notice = None;
        let kind = self
            .pull_page()
            .and_then(|page| page.detail.as_ref())
            .map(|detail| detail.provider.clone())
            .unwrap_or_default();
        let call = Call::change(pulls::RUN_ACTION, payload).within(ACT_WITHIN);
        self.call(call, move |main, answer| {
            let held = main.pull_branch.running.get(&shown.key);
            if held.is_none_or(|(held, _)| *held != number) {
                return;
            }
            main.pull_branch.running.remove(&shown.key);
            let which = format!("#{}", shown.number);
            match answer {
                // Merged, queued, on or off: the read that follows says which.
                Ok(_)
                    if matches!(action, "enable-auto-merge" | "disable-auto-merge")
                        && main.report_auto_merge(&shown.key, action) => {}
                Ok(_) => {
                    let words = pull_review::done_words(action, &kind);
                    main.notify(Notice::success(words).text(which));
                }
                Err(refusal) => {
                    // What the host did not take may be asked for again.
                    if refusal.never_sent() || !pull_review::unsure(&refusal) {
                        main.pull_branch
                            .asked
                            .retain(|(page, done, _)| *page != shown.key || *done != action);
                    }
                    let words = refusal_words(&refusal);
                    let title = pull_review::failed_words(action, &kind);
                    let notice = if refusal.never_sent() {
                        Notice::error(title).text(format!("{which}: {words} Nothing was sent."))
                    } else if pull_review::unsure(&refusal) {
                        let look = if action == "revert" {
                            "the browser shows whether its pull request was opened."
                        } else {
                            "look at it before trying again."
                        };
                        Notice::error("No answer came; it may have been done")
                            .text(format!("{which}: {look}"))
                    } else {
                        let own = pull_review::hint_words(action, &kind);
                        let hint = hint.unwrap_or(&own);
                        let why = pull_review::readable_failure(&words, hint);
                        Notice::error(title).text(format!("{which}: {why}"))
                    };
                    main.notify(notice);
                }
            }
            // Whatever was answered, what is on the page is from before it.
            main.doubt_pull_page(&shown.key);
            if main.page() == Some(Page::Pulls) {
                main.refresh_pulls();
            }
            main.reread_pull(shown);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::State;

    #[test]
    fn what_was_asked_for_stays_so_with_another_pairing() {
        let asked = ("p1:44".to_owned(), "revert", "abc".to_owned());
        let mut old = State::default();
        old.asked.insert(asked.clone());
        let mut new = State::default();
        assert!(!new.take_over(&old));
        assert!(new.asked.contains(&asked));
    }
}

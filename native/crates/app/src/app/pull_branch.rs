//! The presses on a pull request's page that bring its branch up to its base and that leave the
//! merging to the host, or take it back.

use std::collections::HashMap;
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
/// How long auto-merge asks to be pressed again, as the merge button does.
const ASKS_FOR: Millis = 3_000;
/// A second press sooner than this is the same hand still pressing.
const TOO_SOON: Millis = 400;

#[derive(Default)]
pub struct State {
    /// By page: what runs, and the number of that try.
    running: HashMap<String, (u64, &'static str)>,
    tries: u64,
    armed: Option<Armed>,
}

/// "Auto-merge" asks to be pressed again: what the first press named.
struct Armed {
    page: String,
    head: String,
    method: String,
    at: Millis,
}

impl State {
    /// True when one was on its way: its answer is not heard any more.
    pub(super) fn take_over(&mut self, old: &Self) -> bool {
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
        let shown = self.shown_pull().map(|shown| shown.key);
        { self.pull_branch.armed.as_ref() }
            .is_some_and(|armed| shown.as_deref() == Some(armed.page.as_str()))
    }

    pub(crate) fn disarm_pull_branch(&mut self) -> bool {
        self.pull_branch.armed.take().is_some()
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
            && head == drawn.head.as_deref()
            && pull_review::can_perform(detail, action)
            && (action == "update-branch"
                || !detail.may_be_stacked()
                || page.stack == Stack::Alone);
        may.then_some(shown)
    }

    pub fn update_pull_branch(&mut self, drawn: &Drawn, method: &str) {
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

    /// The first press asks, a second one while it asks switches auto-merge on.
    pub fn enable_pull_auto_merge(&mut self, drawn: &Drawn, now: Millis) {
        self.note_time(now);
        let Some(shown) = self.branch_page(drawn, "enable-auto-merge") else {
            return;
        };
        let (Some(method), Some(head)) = (self.merge_method(), drawn.head.clone()) else {
            return;
        };
        let asked = { self.pull_branch.armed.as_ref() }.filter(|one| {
            one.page == shown.key
                && one.head == head
                && one.method == method
                && now < one.at + ASKS_FOR
        });
        let Some(asked) = asked else {
            self.disarm_pulls();
            self.pull_branch.armed = Some(Armed {
                page: shown.key,
                head,
                method,
                at: now,
            });
            return;
        };
        if now < asked.at + TOO_SOON {
            return;
        }
        let payload = pull_branch::payload(
            shown.payload.clone(),
            "enable-auto-merge",
            Some(&method),
            None,
            Some(&head),
        );
        self.send_pull_branch(shown, "enable-auto-merge", payload, None);
    }

    pub fn disable_pull_auto_merge(&mut self, drawn: &Drawn) {
        let Some(shown) = self.branch_page(drawn, "disable-auto-merge") else {
            return;
        };
        let payload = pull_branch::payload(
            shown.payload.clone(),
            "disable-auto-merge",
            None,
            None,
            None,
        );
        self.send_pull_branch(shown, "disable-auto-merge", payload, None);
    }

    fn send_pull_branch(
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
                Ok(_) => {
                    let words = pull_review::done_words(action, &kind);
                    main.notify(Notice::success(words).text(which));
                }
                Err(refusal) => {
                    let words = refusal_words(&refusal);
                    let title = pull_review::failed_words(action, &kind);
                    let notice = if refusal.never_sent() {
                        Notice::error(title).text(format!("{which}: {words} Nothing was sent."))
                    } else if pull_review::unsure(&refusal) {
                        Notice::error("No answer came; it may have been done")
                            .text(format!("{which}: look at it before trying again."))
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

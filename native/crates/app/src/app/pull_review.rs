//! What is done with a pull request from the list and from its page: the row's quick actions
//! and the menu of forges.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;
use talia_native_client::commits::pulls::{self, Detail};
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_list::{Entry, Provider};
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal, pull_review};

use super::Main;
use super::notices::Notice;
use super::pages::Page;

mod row_merge;
mod sweep;

/// The host's work on an action can take a while.
const ACT_WITHIN: Duration = Duration::from_secs(120);
/// What was pressed is sent within this, or not at all.
const PRESSED_WITHIN: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct State {
    /// Shift is held: the rows show what can be done with them (speed mode).
    pub(crate) speed: bool,
    /// By [`Entry::key`]: what runs, and the number of that try.
    running: HashMap<String, (u64, &'static str)>,
    tries: u64,
    /// Every forge that a list has named since the last refresh.
    hosts: Vec<Provider>,
    /// What the server says of this session: none until it has, or where it cannot.
    may_write: Option<bool>,
    may_operate: Option<bool>,
    session_asked: bool,
    session_failed: bool,
    /// The row whose "Merge" asks to be pressed again, and since when.
    merge_asked: Option<(String, Millis)>,
    /// A drag over "Close", and the batches it started.
    sweeps: sweep::Sweeps,
}

impl State {
    #[must_use]
    pub fn speed(&self) -> bool {
        self.speed
    }

    /// The action under way on this row.
    #[must_use]
    pub fn running(&self, key: &str) -> Option<&'static str> {
        self.running.get(key).map(|(_, action)| *action)
    }

    #[must_use]
    pub fn hosts(&self) -> &[Provider] {
        &self.hosts
    }

    /// Takes in the forges of an answer, so that a list narrowed to one still offers the others.
    pub(super) fn remember(&mut self, providers: &[Provider]) {
        for provider in providers {
            let held =
                { self.hosts.iter_mut() }.find(|one| one.host.eq_ignore_ascii_case(&provider.host));
            match held {
                None => self.hosts.push(provider.clone()),
                Some(held) => {
                    let configured = held.configured || provider.configured;
                    *held = provider.clone();
                    held.configured = configured;
                }
            }
        }
    }

    /// Whether a row's action was sent, or about to be, and has no answer yet.
    pub(super) fn on_their_way(&self) -> bool {
        !self.running.is_empty()
    }

    pub(super) fn forget_hosts(&mut self) {
        self.hosts.clear();
    }

    /// What the row of this entry offers.
    #[must_use]
    pub fn offered(&self, entry: &Entry) -> Vec<&'static str> {
        let actions = pull_review::host_actions(&self.hosts, &entry.host, &entry.provider);
        pull_review::quick_actions(&entry.state, entry.is_draft, &actions)
    }
}

/// One press of a quick action.
#[derive(Clone)]
struct Press {
    entry: Entry,
    action: &'static str,
    number: u64,
    /// When it was pressed.
    at: Millis,
    /// The button said that it is ready to merge: it is merged only while that is so.
    claimed: bool,
}

impl Press {
    fn payload(&self) -> Value {
        pulls::reference(
            &self.entry.project_id,
            &self.entry.repository,
            self.entry.number,
            Some(&self.entry.host),
        )
    }
}

impl Main {
    /// Shift went down or up.
    pub fn set_pull_speed(&mut self, speed: bool) {
        self.pull_review.speed = speed;
    }

    pub fn set_pull_host(&mut self, host: Option<String>) {
        self.close_pull_menu();
        self.filter_pulls(|filter| filter.host = host);
    }

    /// Does a row's action at once; a second press while it runs does nothing.
    pub fn quick_pull(&mut self, entry: &Entry, action: &'static str, now: Millis) {
        self.quick(entry, action, now, false);
    }

    fn quick(&mut self, entry: &Entry, action: &'static str, now: Millis, claimed: bool) {
        let key = entry.key();
        if self.pull_review.running.contains_key(&key) {
            return;
        }
        if self.pull_stack_holds_one(&entry.host, &entry.repository, entry.number) {
            let words = "Its stack is being worked on, or it is not known how that ended. Open it \
                         and look at the layers first.";
            self.notify(
                Notice::error(pull_review::failed_words(action, &entry.provider)).text(words),
            );
            return;
        }
        self.pull_review.tries += 1;
        let number = self.pull_review.tries;
        self.pull_review.running.insert(key, (number, action));
        self.notice = None;
        self.note_time(now);
        let press = Press {
            entry: entry.clone(),
            action,
            number,
            at: now,
            claimed,
        };
        if action == "merge" {
            self.quick_read(press);
        } else {
            let payload = press.payload();
            self.quick_send(press, payload);
        }
    }

    /// Whether this try is still the row's.
    fn quick_current(&self, press: &Press) -> bool {
        let held = self.pull_review.running.get(&press.entry.key());
        held.is_some_and(|(number, _)| *number == press.number)
    }

    /// A merge reads the pull request first: how it may be merged, and whether it is in a stack.
    fn quick_read(&mut self, press: Press) {
        let mut payload = press.payload();
        payload["allowStale"] = false.into();
        let call = Call::change(pulls::DETAIL, payload).within(PRESSED_WITHIN);
        self.call(call, move |main, answer| {
            if !main.quick_current(&press) {
                return;
            }
            let read = answer.map_err(Failure::Refused).and_then(|value| {
                serde_json::from_value::<Detail>(value)
                    .map_err(|error| Failure::Said(error.to_string()))
            });
            let detail = match read {
                Ok(detail) => detail,
                Err(failure) => return main.quick_failed(&press, failure, false),
            };
            if !pull_review::can_perform(&detail, "merge") {
                let why = "This pull request cannot be merged.".to_owned();
                return main.quick_failed(&press, Failure::Said(why), false);
            }
            if press.claimed && !press.entry.still_ready(&detail) {
                let why = "It has changed since the list was read. Look at it first.".to_owned();
                main.quick_failed(&press, Failure::Said(why), false);
                return main.refresh_pulls();
            }
            if !detail.capabilities.stack_actions {
                return main.quick_merge(press, &detail);
            }
            let call = Call::change(pulls::STACK, press.payload()).within(PRESSED_WITHIN);
            main.call(call, move |main, answer| {
                if !main.quick_current(&press) {
                    return;
                }
                match answer {
                    Ok(Value::Null) => main.quick_merge(press, &detail),
                    Ok(_) => {
                        let why = "Open this pull request to merge its stack.".to_owned();
                        main.quick_failed(&press, Failure::Said(why), false);
                    }
                    Err(refusal) => main.quick_failed(&press, Failure::Refused(refusal), false),
                }
            });
        });
    }

    fn quick_merge(&mut self, press: Press, detail: &Detail) {
        let allowed = pull_review::merge_methods(detail);
        let config = self.settings.config().value();
        let wanted = [
            pulls::default_method(config, &press.entry.project_id),
            self.commits.pulls.last_method(),
            None,
        ];
        let Some(method) = pulls::preselected(&allowed, wanted) else {
            let why = "No merge method is available for this repository.".to_owned();
            return self.quick_failed(&press, Failure::Said(why), false);
        };
        let payload = pulls::merge_payload(press.payload(), method, detail.head_sha.as_deref());
        self.quick_send(press, payload);
    }

    fn quick_send(&mut self, press: Press, mut payload: Value) {
        if self.pressed_too_long_ago(press.at) {
            let why = "Reading it again took more than 15 seconds. Nothing was sent.".to_owned();
            return self.quick_failed(&press, Failure::Said(why), false);
        }
        payload["action"] = press.action.into();
        let call = Call::change(pulls::RUN_ACTION, payload)
            .within(ACT_WITHIN)
            .since(press.at);
        self.call(call, move |main, answer| {
            if !main.quick_current(&press) {
                return;
            }
            match answer {
                Ok(_) => {
                    main.pull_review.running.remove(&press.entry.key());
                    let words = pull_review::done_words(press.action, &press.entry.provider);
                    let which = format!("{} #{}", press.entry.repository, press.entry.number);
                    main.notify(Notice::success(words).text(which));
                    main.pull_was_changed(&press.entry);
                }
                Err(refusal) => main.quick_failed(&press, Failure::Refused(refusal), true),
            }
        });
    }

    /// `sent`: the action itself left, so a lost answer leaves it open whether it was done.
    fn quick_failed(&mut self, press: &Press, failure: Failure, sent: bool) {
        self.pull_review.running.remove(&press.entry.key());
        let kind = &press.entry.provider;
        let number = press.entry.number;
        let title = pull_review::failed_words(press.action, kind);
        let hint = pull_review::hint_words(press.action, kind);
        let mut maybe = false;
        let notice = match failure {
            Failure::Said(why) => Notice::error(title).text(format!("#{number}: {why}")),
            Failure::Refused(refusal) => {
                let words = refusal_words(&refusal);
                maybe = sent && pull_review::unsure(&refusal);
                if maybe {
                    Notice::error("No answer came; it may have been done")
                        .text(format!("#{number}: look at it before trying again."))
                } else if refusal.tag == NOT_REACHED {
                    Notice::error(title).text(format!("#{number}: {words} Nothing was sent."))
                } else {
                    let why = pull_review::readable_failure(&words, &hint);
                    Notice::error(title).text(format!("#{number}: {why}"))
                }
            }
        };
        self.notify(notice);
        if maybe {
            self.pull_was_changed(&press.entry);
        }
    }

    /// Whether this session may change anything on a forge. Allowed until the server says
    /// otherwise: it refuses what may not be done.
    #[must_use]
    pub fn pull_may_write(&self) -> bool {
        self.pull_review.may_write != Some(false)
    }

    /// Whether this session may have an agent work, as writing a review guide does.
    #[must_use]
    pub fn pull_may_operate(&self) -> bool {
        self.pull_review.may_operate != Some(false)
    }

    /// Lets a check that failed be made again.
    pub(super) fn forget_failed_pull_session(&mut self) {
        if std::mem::take(&mut self.pull_review.session_failed) {
            self.pull_review.session_asked = false;
        }
    }

    /// Asks once what this session may do.
    pub(crate) fn check_pull_session(&mut self) {
        if std::mem::replace(&mut self.pull_review.session_asked, true) {
            return;
        }
        self.with_session(|main, session| match session {
            Some(session) => main.note_pull_session(&session),
            // Not with every change of the screen: when the pull requests are opened again, or
            // over the next connection.
            None => {
                main.pull_review.session_failed = true;
                main.after_reconnect(Self::forget_failed_pull_session);
            }
        });
    }

    /// What `/api/auth/session` said.
    pub fn note_pull_session(&mut self, session: &Value) {
        self.pull_review.may_write = Some(pull_review::may_write(session));
        self.pull_review.may_operate = Some(pull_review::may_operate(session));
        self.lock_issues(!self.pull_may_write());
    }

    /// The forge may have something new to say of this one.
    fn pull_was_changed(&mut self, entry: &Entry) {
        self.forget_pull_page(entry);
        if self.shows_page(Page::Pulls) {
            self.refresh_pulls();
        }
    }
}

enum Failure {
    Refused(Refusal),
    Said(String),
}

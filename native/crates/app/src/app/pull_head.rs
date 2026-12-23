//! What the header of a pull request's page keeps: whether it is scrolled out of sight, the
//! threads the request is linked from, "Approve" at its top and the switch for maintainer edits.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;
use talia_native_client::commits::refusal_words;
use talia_native_client::issues::{self, LinkedThread};
use talia_native_client::pull_head::{self, Own, Verdicts};
use talia_native_client::time::Millis;
use talia_native_client::{Call, pull_review};

use super::Main;
use super::commits::pulls::Shown;
use super::notices::Notice;
use super::pages::Page;

/// The host's work on a write can take a while.
const WITHIN: Duration = Duration::from_secs(120);
/// How long "Approve" asks to be pressed again (the web app's).
const ASKS_FOR: Millis = 3_000;
/// A second press sooner than this is the same hand still pressing.
const TOO_SOON: Millis = 400;

#[derive(Default)]
pub struct State {
    /// The page whose header is scrolled out of sight.
    scrolled: Option<String>,
    /// By page.
    linked: HashMap<String, Linked>,
    /// The page whose list of linked threads is open.
    listing: Option<String>,
    /// By page: how often its activity was read, and the verdicts of the last reading.
    verdicts: HashMap<String, (u64, Verdicts)>,
    /// "Approve" asks to be pressed again.
    armed: Option<Armed>,
    /// By page: the number of the approval that is on its way.
    approving: HashMap<String, u64>,
    /// By page: an approval that was sent, until the activity has been read again.
    sent: HashMap<String, Sent>,
    /// The page whose menu of more actions is open.
    more: Option<String>,
    /// By page: what the switch for maintainer edits was set to, until the page is read again.
    edits: HashMap<String, Edits>,
    tries: u64,
}

struct Armed {
    page: String,
    head: String,
    at: Millis,
}

struct Sent {
    head: String,
    /// How often the activity had been read when the answer came.
    read: u64,
    /// The host took it; else no answer came.
    taken: bool,
}

#[derive(Clone, Copy)]
struct Edits {
    number: u64,
    value: bool,
    saving: bool,
}

/// What stands for "Approve" at the top of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Approval {
    /// A review was begun and is finished in the composer.
    Finish,
    Approved,
    /// Sent without an answer: not again until the activity says.
    Unsure,
    Sending,
    Offered {
        armed: bool,
    },
}

/// What `pullRequests.linkedThreads` said of one page.
#[derive(Default)]
struct Linked {
    /// The number of the last asking: an answer to an earlier one is dropped.
    number: u64,
    /// What was read last; it stays while it is asked again.
    threads: Vec<LinkedThread>,
    failed: bool,
}

/// The threads of the list that are linked from it.
pub(crate) struct Threads {
    pub page: String,
    /// The id and the title of each.
    pub threads: Vec<(String, String)>,
    pub listing: bool,
}

impl Main {
    #[must_use]
    pub(crate) fn pull_head_scrolled(&self) -> bool {
        let scrolled = self.pull_head.scrolled.as_deref();
        scrolled.is_some() && scrolled == self.pull_key().as_deref()
    }

    /// Whether this changed anything.
    pub(crate) fn set_pull_head_scrolled(&mut self, page: &str, scrolled: bool) -> bool {
        let is = self.pull_head.scrolled.as_deref() == Some(page);
        if scrolled == is {
            return false;
        }
        self.pull_head.scrolled = scrolled.then(|| page.to_owned());
        true
    }

    /// Asked with every read of the page: a thread may have taken it up since.
    pub(crate) fn load_pull_threads(&mut self, shown: &Shown) {
        self.pull_head.tries += 1;
        let number = self.pull_head.tries;
        let page = shown.key.clone();
        self.pull_head
            .linked
            .entry(page.clone())
            .or_default()
            .number = number;
        let call = Call::read("pullRequests.linkedThreads", shown.payload.clone());
        self.call(call, move |main, answer| {
            let Some(linked) = main.pull_head.linked.get_mut(&page) else {
                return;
            };
            if linked.number != number {
                return;
            }
            linked.failed = answer.is_err();
            if let Ok(answer) = answer {
                linked.threads = issues::read_linked_threads(&answer);
            }
        });
    }

    /// What the header says of them: on the page of all pull requests, where some are known or
    /// the asking failed.
    pub(crate) fn pull_threads_linked(&self) -> Option<Threads> {
        if self.page() != Some(Page::Pulls) {
            return None;
        }
        let page = self.pull_key()?;
        let linked = self.pull_head.linked.get(&page)?;
        // One that the list does not show cannot be opened from here.
        let threads: Vec<(String, String)> = { linked.threads.iter() }
            .filter_map(|thread| self.view.shell.thread(&thread.id))
            .map(|row| (row.id.clone(), row.title.clone()))
            .collect();
        (!threads.is_empty() || linked.failed).then(|| Threads {
            listing: self.pull_head.listing.as_deref() == Some(page.as_str()),
            threads,
            page,
        })
    }

    /// The press on the count: the list, or the asking again where it failed.
    pub(crate) fn press_pull_threads(&mut self, page: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        if self.pull_head.listing.take().is_some() {
            return;
        }
        let linked = self.pull_head.linked.get(page);
        if linked.is_some_and(|linked| linked.failed) {
            self.load_pull_threads(&shown);
        } else {
            self.pull_head.listing = Some(shown.key);
        }
    }

    pub(crate) fn close_pull_threads(&mut self) {
        self.pull_head.listing = None;
    }

    /// Heard with every reading of the activity.
    pub(crate) fn hear_pull_verdicts(&mut self, page: &str, activity: &Value) {
        let held = self.pull_head.verdicts.entry(page.to_owned()).or_default();
        held.0 += 1;
        held.1 = pull_head::verdicts(activity);
    }

    /// What stands at the top for the shown page; none where the web app says nothing.
    pub(crate) fn pull_approval(&self) -> Option<Approval> {
        let key = self.pull_key()?;
        let page = self.pull_page()?;
        let detail = page.detail.as_ref()?;
        let (read, verdicts) = self.pull_head.verdicts.get(&key)?;
        let own = pull_head::own_review(detail, verdicts)?;
        if !self.pull_may_write() {
            return None;
        }
        if self.pull_review_started() {
            return Some(Approval::Finish);
        }
        let head = page.seen_head().unwrap_or_default();
        let sent = { self.pull_head.sent.get(&key) }
            .filter(|sent| sent.head == head && sent.read == *read);
        Some(match (own, sent) {
            _ if self.pull_head.approving.contains_key(&key) => Approval::Sending,
            (Own::Approved, _) => Approval::Approved,
            (_, Some(sent)) if sent.taken => Approval::Approved,
            (_, Some(_)) => Approval::Unsure,
            _ => Approval::Offered {
                armed: { self.pull_head.armed.as_ref() }
                    .is_some_and(|armed| armed.page == key && armed.head == head),
            },
        })
    }

    /// The first press asks, a second one while it asks approves the head that is shown.
    pub(crate) fn approve_pull(&mut self, page: &str, head: Option<&str>, now: Millis) {
        self.note_time(now);
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let seen = self.pull_page().and_then(|page| page.seen_head());
        if seen != head
            || !matches!(self.pull_approval(), Some(Approval::Offered { .. }))
            // The composer is sending a review of its own.
            || self.pull_sending()
        {
            return;
        }
        let head = head.unwrap_or_default().to_owned();
        let asked = { self.pull_head.armed.as_ref() }.filter(|armed| {
            armed.page == shown.key && armed.head == head && now < armed.at + ASKS_FOR
        });
        let Some(asked) = asked.map(|armed| armed.at) else {
            self.disarm_pulls();
            self.pull_head.armed = Some(Armed {
                page: shown.key,
                head,
                at: now,
            });
            return;
        };
        if now < asked + TOO_SOON {
            return;
        }
        self.disarm_pulls();
        self.notice = None;
        self.pull_head.tries += 1;
        let number = self.pull_head.tries;
        self.pull_head.approving.insert(shown.key.clone(), number);
        let mut payload = shown.payload.clone();
        payload["verdict"] = "approve".into();
        payload["body"] = "".into();
        payload["comments"] = Value::Array(Vec::new());
        if !head.is_empty() {
            payload["expectedHeadSha"] = head.clone().into();
        }
        let call = Call::change("pullRequests.submitReview", payload).within(WITHIN);
        self.call(call, move |main, answer| {
            if main.pull_head.approving.get(&shown.key) != Some(&number) {
                return;
            }
            main.pull_head.approving.remove(&shown.key);
            let read = { main.pull_head.verdicts.get(&shown.key) }.map_or(0, |held| held.0);
            let which = format!("#{}", shown.number);
            let failed = "The review could not be submitted";
            let sent = |taken| Sent {
                head: head.clone(),
                read,
                taken,
            };
            match answer {
                Ok(_) => {
                    main.pull_head.sent.insert(shown.key.clone(), sent(true));
                    main.notify(Notice::success("Review submitted").text(which));
                }
                Err(refusal) if refusal.never_sent() => {
                    let words = refusal_words(&refusal);
                    let text = format!("{which}: {words} Nothing was sent.");
                    main.notify(Notice::error(failed).text(text));
                    return;
                }
                Err(refusal) if pull_review::unsure(&refusal) => {
                    main.pull_head.sent.insert(shown.key.clone(), sent(false));
                    let text = format!("{which}: look at it before approving again.");
                    let notice = Notice::error("No answer came; it may have been done");
                    main.notify(notice.text(text));
                }
                Err(refusal) => {
                    let words = refusal_words(&refusal);
                    let why = "Something went wrong. Try again.";
                    let why = pull_review::readable_failure(&words, why);
                    main.notify(Notice::error(failed).text(format!("{which}: {why}")));
                }
            }
            main.doubt_pull_page(&shown.key);
            main.reread_pull(shown);
        });
    }

    /// Whether "Approve" of this page is on its way.
    #[must_use]
    pub(crate) fn pull_approving(&self, page: &str) -> bool {
        self.pull_head.approving.contains_key(page)
    }

    /// Whether "Approve" of the shown page asks, and whether it is on its way.
    #[must_use]
    pub fn pull_approve_state(&self) -> (bool, bool) {
        let offered = self.pull_approval();
        (
            matches!(offered, Some(Approval::Offered { armed: true })),
            matches!(offered, Some(Approval::Sending)),
        )
    }

    /// True when the question was there.
    pub(crate) fn disarm_pull_approval(&mut self) -> bool {
        self.pull_head.armed.take().is_some()
    }

    pub(crate) fn disarm_pull_approval_of(&mut self, key: &str) {
        if { self.pull_head.armed.as_ref() }.is_some_and(|armed| armed.page == key) {
            self.pull_head.armed = None;
        }
    }

    pub(super) fn pull_head_tick(&mut self, now: Millis) -> bool {
        let over = { self.pull_head.armed.as_ref() }.is_some_and(|one| one.at + ASKS_FOR <= now);
        if over {
            self.pull_head.armed = None;
        }
        over
    }

    pub(super) fn pull_head_changes_at(&self) -> Option<Millis> {
        self.pull_head.armed.as_ref().map(|one| one.at + ASKS_FOR)
    }

    #[must_use]
    pub(crate) fn pull_more_open(&self) -> bool {
        let more = self.pull_head.more.as_deref();
        more.is_some() && more == self.pull_key().as_deref()
    }

    pub(crate) fn show_pull_more(&mut self, open: bool) {
        self.pull_head.more = self.pull_key().filter(|_| open);
    }

    /// The switch for maintainer edits as it stands, and whether it is being saved; none where
    /// it is not offered.
    #[must_use]
    pub(crate) fn pull_maintainer_edits(&self) -> Option<(bool, bool)> {
        let detail = self.pull_page()?.detail.as_ref()?;
        if !pull_head::may_switch_maintainer_edits(detail) {
            return None;
        }
        let chosen = self.pull_head.edits.get(&self.pull_key()?);
        Some(chosen.map_or_else(
            || (detail.maintainer_can_modify == Some(true), false),
            |chosen| (chosen.value, chosen.saving),
        ))
    }

    /// Lets maintainers push to the branch or not (`may`, as the drawn switch asks), of the page
    /// the menu was drawn for.
    pub(crate) fn switch_maintainer_edits(&mut self, page: &str, may: bool) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        // A read in between may have switched it already.
        if self.pull_maintainer_edits() != Some((!may, false)) {
            return;
        }
        if !self.pull_may_write() {
            return;
        }
        self.pull_head.tries += 1;
        let number = self.pull_head.tries;
        let before = self.pull_head.edits.insert(
            shown.key.clone(),
            Edits {
                number,
                value: may,
                saving: true,
            },
        );
        self.notice = None;
        let mut payload = shown.payload.clone();
        payload["maintainerCanModify"] = may.into();
        let call = Call::change("pullRequests.update", payload).within(WITHIN);
        self.call(call, move |main, answer| {
            let held = main.pull_head.edits.get_mut(&shown.key);
            let Some(held) = held.filter(|held| held.number == number) else {
                return;
            };
            held.saving = false;
            if let Err(refusal) = answer {
                // Back to what stood there before.
                match before {
                    Some(before) => main.pull_head.edits.insert(shown.key.clone(), before),
                    None => main.pull_head.edits.remove(&shown.key),
                };
                let which = format!("#{}", shown.number);
                let failed = "Could not save maintainer access";
                let words = refusal_words(&refusal);
                if refusal.never_sent() {
                    let text = format!("{which}: {words} Nothing was sent.");
                    main.notify(Notice::error(failed).text(text));
                    return;
                }
                let notice = if pull_review::unsure(&refusal) {
                    let text = format!("{which}: look at it before trying again.");
                    Notice::error("No answer came; it may have been done").text(text)
                } else {
                    let why = pull_review::readable_failure(&words, "Try again.");
                    Notice::error(failed).text(format!("{which}: {why}"))
                };
                main.notify(notice);
            }
            main.doubt_pull_page(&shown.key);
            main.reread_pull(shown);
        });
    }

    /// The page was read: what the host says stands again.
    pub(crate) fn pull_head_read(&mut self, page: &str) {
        if self
            .pull_head
            .edits
            .get(page)
            .is_some_and(|one| !one.saving)
        {
            self.pull_head.edits.remove(page);
        }
    }
}

impl State {
    /// True when a write was on its way: its answer is not heard any more.
    pub(super) fn take_over(&mut self, old: &Self) -> bool {
        !old.approving.is_empty() || old.edits.values().any(|one| one.saving)
    }
}

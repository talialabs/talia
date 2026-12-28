//! What the header of a pull request's page keeps: whether it is short, the threads the request is
//! linked from, "Approve", the switch for maintainer edits, and what its menu does with a thread:
//! "Fix findings" and the checkouts.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use serde_json::Value;
use talia_native_client::commits::refusal_words;
use talia_native_client::issues::{self, LinkedThread};
use talia_native_client::pull_head::{self, Own, Verdicts};
use talia_native_client::pull_need::Standing;
use talia_native_client::pullwork::{self, Subject, Unresolved};
use talia_native_client::review::Record;
use talia_native_client::starts::pull::{self, Prepared};
use talia_native_client::time::Millis;
use talia_native_client::{Call, pull_checks, pull_review};

use super::Main;
use super::commits::pulls::Shown;
use super::notices::Notice;
use super::pages::Page;
use super::pull_code::Tab;
use super::pull_edit::Part;
use super::pull_machines::Refused;

/// The host's work on a write can take a while.
const WITHIN: Duration = Duration::from_secs(120);
/// How long "Approve" asks to be pressed again (the web app's).
const ASKS_FOR: Millis = 3_000;
const READ_OVER: &str = "The task is in the composer. Read it over, then send.";

/// What was scrolled to as the header became short.
struct Folding {
    /// How tall the short one was taken to be.
    low: f32,
    /// What is scrolled, and to where.
    path: String,
    down: f32,
}

#[derive(Default)]
pub struct State {
    /// The pages whose header is short, by the pane and the tab that was scrolled.
    folded: HashSet<(String, String, Tab)>,
    /// By pane and page: how tall the whole header was drawn last.
    tall: HashMap<(String, String), f32>,
    /// By pane and page: how tall the short one was drawn last.
    low: HashMap<(String, String), f32>,
    /// A header that has just become short and is not drawn yet, by pane and page.
    folding: HashMap<(String, String), Folding>,
    /// The page whose list of ways to check it out is open.
    checkout: Option<String>,
    /// By page.
    linked: HashMap<String, Linked>,
    /// The page whose list of linked threads is open.
    listing: Option<String>,
    /// By page: how often its activity was read, and what the last reading said.
    heard: HashMap<String, Heard>,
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
    /// The new thread for which a checkout is being prepared from the menu.
    preparing: Option<String>,
    /// The machine its hand-offs go to.
    pub(super) machines: super::pull_machines::State,
    tries: u64,
}

#[derive(Default)]
struct Heard {
    read: u64,
    verdicts: Verdicts,
    open: Unresolved,
}

/// Where "Fix findings" stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Findings {
    Ready,
    /// The conversation is not read yet.
    Reading,
    /// It could not be read.
    Unread,
}

/// What a checkout from the menu is for.
enum Then {
    Say {
        title: &'static str,
        words: String,
    },
    Task {
        prompt: String,
        records: Vec<Record>,
    },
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
    /// The server said since the last asking that links have changed.
    told: bool,
}

/// The threads of the list that are linked from it.
pub(crate) struct Threads {
    pub page: String,
    /// The id and the title of each.
    pub threads: Vec<(String, String)>,
    pub listing: bool,
}

impl Main {
    /// Whether the header of the page is its short form on this tab. Never while its title is
    /// being written.
    #[must_use]
    pub(crate) fn pull_head_folded(&self, tab: Tab) -> bool {
        let pane = self.place().to_owned();
        let folded = |page| self.pull_head.folded.contains(&(pane, page, tab));
        self.pull_field(Part::Title).is_none() && self.pull_key().is_some_and(folded)
    }

    /// How tall the whole header is.
    pub(crate) fn note_pull_head(&mut self, page: &str, tall: f32) {
        let key = (self.place().to_owned(), page.to_owned());
        self.pull_head.tall.insert(key, tall);
    }

    /// How tall the short header is. It is as tall as its buttons need, which is known only once it
    /// is drawn: where it was taken to be another height, what is to be scrolled, and to where, so
    /// that what is read stays.
    pub(crate) fn note_short_pull_head(&mut self, page: &str, low: f32) -> Option<(String, f32)> {
        let key = (self.place().to_owned(), page.to_owned());
        let folding = self.pull_head.folding.remove(&key);
        self.pull_head.low.insert(key, low);
        let folding = folding.filter(|folding| (folding.low - low).abs() > 0.5)?;
        Some((folding.path, folding.down + low - folding.low))
    }

    /// What is under the tabs, at `path`, was scrolled `down`: the header becomes short once it
    /// would be out of sight, and whole again at the top. Where that changed: how far what is read
    /// has moved up with it. `short` is the least that the short one is tall.
    pub(crate) fn fold_pull_head(
        &mut self,
        page: &str,
        tab: Tab,
        down: f32,
        path: &str,
        short: f32,
    ) -> Option<f32> {
        let (pane, page) = (self.place().to_owned(), page.to_owned());
        let key = (pane.clone(), page.clone(), tab);
        if self.pull_head.folded.contains(&key) {
            if down < 4.0 {
                self.pull_head.folded.remove(&key);
                return Some(0.0);
            }
            return None;
        }
        let place = (pane, page);
        let tall = *self.pull_head.tall.get(&place)?;
        let short = self.pull_head.low.get(&place).copied().unwrap_or(short);
        if tall <= short || down <= tall + 32.0 || self.pull_field(Part::Title).is_some() {
            return None;
        }
        self.pull_head.folded.insert(key);
        let moved = tall - short;
        let folding = Folding {
            low: short,
            path: path.to_owned(),
            down: down - moved,
        };
        self.pull_head.folding.insert(place, folding);
        Some(moved)
    }

    /// The shown pull request's address and its forge, known without having read it: from the list,
    /// else by the project's repository.
    pub(crate) fn pull_address(&self) -> Option<(String, String)> {
        if let Some((_, entry)) = self.pull_listed()
            && !entry.url.is_empty()
        {
            return Some((entry.url.clone(), entry.provider.clone()));
        }
        let shown = self.shown_pull()?;
        let project = shown.payload["projectId"].as_str()?;
        let project = { self.view.shell.projects.iter() }.find(|one| one.id == project)?;
        let identity = project.repository_identity.as_ref()?;
        let same = |named: &Value, own: &str| {
            named
                .as_str()
                .is_none_or(|named| named.eq_ignore_ascii_case(own))
        };
        // The page may be of another repository than the project's own.
        let own = same(&shown.payload["repository"], &identity.repository()?)
            && same(&shown.payload["host"], &identity.host());
        let url = identity.pull_url(shown.number).filter(|_| own)?;
        Some((url, identity.forge().to_owned()))
    }

    /// Where it stands in one sentence, and whether its checks fail.
    #[must_use]
    pub(crate) fn pull_sentence(&self) -> Option<(String, bool)> {
        let detail = self.pull_page()?.detail.as_ref()?;
        let listed = self.pull_listed().map(|(_, entry)| entry);
        let checks = pull_checks::checks_row(&detail.checks, self.pull_listed_checks().as_deref());
        // A server that says no decision with the page may have said it with the list.
        let review = { detail.review_decision.as_deref() }
            .or_else(|| listed.and_then(|entry| entry.review_decision.as_deref()));
        let login = |name: &str| name.trim().to_lowercase();
        let viewer = detail.viewer.as_deref().map(login);
        let author = detail.author.as_ref().map(|author| login(&author.login));
        let standing = Standing {
            state: &detail.state,
            is_draft: detail.is_draft,
            mergeability: &detail.mergeability,
            review,
            checks: checks.state.as_deref(),
            base: &detail.base_branch,
            own: viewer.is_some_and(|name| !name.is_empty() && author == Some(name)),
            asked: listed.is_some_and(|entry| entry.viewer_review_requested),
        };
        let failing = detail.state == "open" && standing.checks == Some("failing");
        Some((standing.sentence(), failing))
    }

    /// Asked with every read of the page: a thread may have taken it up since.
    pub(crate) fn load_pull_threads(&mut self, shown: &Shown) {
        self.pull_head.tries += 1;
        let number = self.pull_head.tries;
        let page = shown.key.clone();
        let linked = self.pull_head.linked.entry(page.clone()).or_default();
        linked.number = number;
        linked.told = false;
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

    /// Links have changed: each list is asked for again when its page is on the screen.
    pub(super) fn pull_links_told(&mut self) {
        for linked in self.pull_head.linked.values_mut() {
            linked.told = true;
        }
    }

    /// Whether links have changed since the threads of this page were asked for.
    pub(super) fn pull_links_changed(&self, page: &str) -> bool {
        { self.pull_head.linked.get(page) }.is_some_and(|linked| linked.told)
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
        let held = self.pull_head.heard.entry(page.to_owned()).or_default();
        held.read += 1;
        held.verdicts = pull_head::verdicts(activity);
        held.open = pull_head::left_open(activity);
    }

    /// What stands at the top for the shown page; none where the web app says nothing.
    pub(crate) fn pull_approval(&self) -> Option<Approval> {
        let key = self.pull_key()?;
        let page = self.pull_page()?;
        let detail = page.detail.as_ref()?;
        let heard = self.pull_head.heard.get(&key)?;
        let own = pull_head::own_review(detail, &heard.verdicts)?;
        if !self.pull_may_write() {
            return None;
        }
        if self.pull_review_started() {
            return Some(Approval::Finish);
        }
        let head = page.seen_head().unwrap_or_default();
        let sent = { self.pull_head.sent.get(&key) }
            .filter(|sent| sent.head == head && sent.read == heard.read);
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

    pub(crate) fn approval_asked(&self) -> Option<Millis> {
        self.pull_head.armed.as_ref().map(|armed| armed.at)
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
        let asked = { self.pull_head.armed.as_ref() }.is_some_and(|armed| {
            armed.page == shown.key && armed.head == head && now < armed.at + ASKS_FOR
        });
        if !asked {
            self.disarm_pulls();
            self.pull_head.armed = Some(Armed {
                page: shown.key,
                head,
                at: now,
            });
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
            let read = { main.pull_head.heard.get(&shown.key) }.map_or(0, |held| held.read);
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
        // What an item of it asked ends with it.
        if !open && self.pull_more_open() {
            self.disarm_pulls();
        }
        self.pull_head.more = self.pull_key().filter(|_| open);
        self.pull_head.checkout = None;
    }

    pub(crate) fn pull_checkout_open(&self) -> bool {
        let open = self.pull_head.checkout.as_deref();
        open.is_some() && open == self.pull_key().as_deref()
    }

    pub(crate) fn show_pull_checkout(&mut self, open: bool) {
        self.show_pull_more(false);
        self.pull_head.checkout = self.pull_key().filter(|_| open);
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

    /// Where "Fix findings" stands on the shown page; none before the page is read.
    #[must_use]
    pub(crate) fn pull_findings(&self) -> Option<Findings> {
        let key = self.pull_key()?;
        let page = self.pull_page()?;
        page.detail.as_ref()?;
        Some(match &page.said_error {
            _ if self.pull_head.heard.contains_key(&key) => Findings::Ready,
            Some(_) => Findings::Unread,
            None => Findings::Reading,
        })
    }

    /// Whether a checkout from the menu is being prepared.
    #[must_use]
    pub(crate) fn pull_preparing(&self) -> bool {
        let draft = self.pull_head.preparing.as_deref();
        draft.is_some_and(|draft| self.awaits_checkout(draft))
    }

    /// "Fix findings": into the thread beside the page, else a new thread on the pull request's
    /// own checkout, which gets the task once the code is there.
    pub(crate) fn fix_pull_findings(&mut self, page: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let Some(heard) = self.pull_head.heard.get(page) else {
            return;
        };
        let here = self.hands_off();
        let mut pull = Subject::of(detail, shown.number);
        // Where the list has newer checks than the page, the page's failures are not handed on.
        if pull_checks::checks_row(&detail.checks, self.pull_listed_checks().as_deref()).stale {
            pull.checks = &[];
        }
        let host = pull_head::host_label(&detail.url);
        let (prompt, records) = pullwork::fix_findings(&pull, &heard.open, here, host);
        if !here {
            let url = detail.url.clone();
            self.hand_to_checkout(&shown, &url, prompt, records);
        } else if let Some(thread) = self.thread_id().map(str::to_owned) {
            let title = "Added to the composer";
            self.write_for_thread(&thread, &prompt, records, title, READ_OVER);
        }
    }

    /// A task where no thread stands beside the page: a new thread on the pull request's own
    /// checkout, which gets the words once the code is there.
    pub(super) fn hand_to_checkout(
        &mut self,
        shown: &Shown,
        url: &str,
        prompt: String,
        records: Vec<Record>,
    ) {
        let then = Then::Task { prompt, records };
        self.check_out_pull(shown, url, true, then);
    }

    /// "Check out in a worktree" and "Check out in this repository": a new thread on the pull
    /// request's branch.
    pub(crate) fn check_out_pull_here(&mut self, page: &str, worktree: bool) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let Some(detail) = self.pull_page().and_then(|page| page.detail.as_ref()) else {
            return;
        };
        let url = detail.url.clone();
        let term = pull::presentation(&url, None).1.long();
        let then = if worktree {
            Then::Say {
                title: "Checked out",
                words: format!("The {term} is in its own worktree, with a thread open on it."),
            }
        } else {
            Then::Say {
                title: "Checked out here",
                words: format!(
                    "This repository is on the {term}'s branch, with a thread open on it."
                ),
            }
        };
        self.check_out_pull(&shown, &url, worktree, then);
    }

    /// The checkout, on this machine or the chosen one.
    fn check_out_pull(&mut self, shown: &Shown, url: &str, worktree: bool, then: Then) {
        let Some(project) = shown.payload["projectId"].as_str() else {
            return;
        };
        let url = url.to_owned();
        let run =
            move |main: &mut Main, project: &str| main.prepare_pull(project, &url, worktree, then);
        self.on_pull_machine(&shown.key, project, run, |_| {});
    }

    /// Opens a new thread of the project and checks the pull request out for it.
    fn prepare_pull(
        &mut self,
        project: &str,
        url: &str,
        worktree: bool,
        then: Then,
    ) -> Result<(), Refused> {
        // Without the right to it, no thread is opened for what the server would refuse.
        let may = self.pull_may_write() && (!worktree || self.pull_may_operate());
        if self.pull_preparing() {
            return Err(Refused::Preparing);
        }
        if !may {
            return Err(Refused::NotAllowed);
        }
        let folder = { self.view.shell.projects.iter() }.find(|one| one.id == project);
        let Some(folder) = folder.map(|one| one.workspace_root.clone()) else {
            return Err(Refused::Gone);
        };
        let Some(draft) = self.asked_thread(project) else {
            return Err(Refused::Said);
        };
        let term = pull::presentation(url, None).1;
        let payload = pull::prepare(&folder, url, worktree, &draft);
        let title = format!("Preparing the {} checkout...", term.long());
        let waiting = self.notify(Notice::loading(title).stays());
        let run = self.begin_checkout(&draft, Some(waiting));
        self.drop_picks();
        self.pull_head.preparing = Some(draft.clone());
        let call = Call::change("git.preparePullRequestThread", payload).within(WITHIN);
        self.call(call, move |main, answer| {
            // Another checkout was asked for, the thread went elsewhere, or the person put the
            // message away: the draft is left as it is.
            if !main.end_checkout(&draft, run) {
                return;
            }
            let failed = format!("Could not prepare the {} checkout", term.long());
            let refusal = match answer.map(|answer| Prepared::read(&answer)) {
                Ok(Some(prepared)) => {
                    main.release_held(&draft);
                    // Not on the latest commit: the warning alone says how it went.
                    let said = prepared.on_head || matches!(then, Then::Task { .. });
                    main.checked_out(&draft, prepared, term);
                    if said {
                        main.pull_checked_out(draft, then);
                    }
                    return;
                }
                Ok(None) => (failed, "The server's answer names no branch.".to_owned()),
                Err(refusal) if !refusal.never_sent() && pull_review::unsure(&refusal) => (
                    "No answer came; it may have been done".to_owned(),
                    "Look at the repository before checking out again.".to_owned(),
                ),
                Err(refusal) => (failed, refusal_words(&refusal)),
            };
            main.cancel_held(&draft);
            main.notify(Notice::error(refusal.0).text(refusal.1));
        });
        Ok(())
    }

    fn pull_checked_out(&mut self, draft: String, then: Then) {
        let (prompt, records) = match then {
            Then::Say { title, words } => {
                let mut notice = Notice::success(title).text(words);
                // The new thread has no words yet and no row: nothing else leads back to it.
                if self.thread_id() != Some(draft.as_str()) {
                    notice = notice.action("Open it", move |main| main.open_draft(&draft));
                    notice = notice.action_goes();
                    notice = notice.stays();
                }
                self.notify(notice);
                return;
            }
            Then::Task { prompt, records } => (prompt, records),
        };
        let title = "Checkout ready";
        if self.thread_id() == Some(draft.as_str()) {
            self.write_for_thread(&draft, &prompt, records, title, READ_OVER);
            return;
        }
        // Nothing moves under the hands of a person who has gone elsewhere.
        let words = "Open its thread to put the task in the composer.";
        let notice = Notice::success(title).text(words);
        let notice = notice.action("Open it", move |main| {
            main.open_draft(&draft);
            if main.thread_id() == Some(draft.as_str()) {
                main.write_for_thread(&draft, &prompt, records, title, READ_OVER);
            }
        });
        self.notify(notice.action_goes().stays());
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

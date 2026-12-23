//! The pages of the pull requests open in the panel: what was read, and merging.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::commits::pulls::{self, Detail, PullRef, Said};
use talia_native_client::commits::refusal_words;
use talia_native_client::time::Millis;
use talia_native_client::{Call, NOT_REACHED, Refusal};

use super::super::Main;
use super::super::right::Surface;

/// A merge is the host's work and can take a while.
const MERGE_WITHIN: Duration = Duration::from_secs(120);
/// How long the merge button asks to be pressed again (`useInlineActionConfirm`).
const ASKS_FOR: Millis = 3_000;
/// A second press sooner than this is the same hand still pressing.
const TOO_SOON: Millis = 400;

const REFUSED: &str = "The host refused the merge. Check that you have write access, that the \
checks it requires have passed, and that the branch is not conflicting.";

/// Whether the host has the pull request in a stack, which is then what it merges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stack {
    #[default]
    Unknown,
    Alone,
    Stacked,
    /// The host could not be asked.
    Failed,
}

/// One pull request's page.
#[derive(Debug, Default)]
pub struct Page {
    pub detail: Option<Detail>,
    pub error: Option<String>,
    pub said: Option<Vec<Said>>,
    pub said_error: Option<String>,
    /// The chosen way of merging, where one was chosen.
    pub method: Option<String>,
    /// When the merge button was first pressed, while it asks to be pressed again.
    pub armed: Option<Millis>,
    pub merging: bool,
    /// A read is under way.
    pub reading: bool,
    /// The last read succeeded and nothing has put it in doubt since: only then is a merge
    /// offered.
    pub fresh: bool,
    pub stack: Stack,
    /// The number of the last read: an answer to an earlier one is dropped.
    number: u64,
}

impl Page {
    /// Whether the merge button is there.
    #[must_use]
    pub fn offers_merge(&self) -> bool {
        self.fresh
            && self.detail.as_ref().is_some_and(|detail| {
                !detail.merge_methods().is_empty()
                    && (!detail.may_be_stacked() || self.stack == Stack::Alone)
            })
    }
}

#[derive(Default)]
pub struct State {
    /// By project and tab.
    pages: HashMap<String, Page>,
    /// The number of reads that were begun.
    reads: u64,
    /// The way of merging that was chosen last, on any page.
    last_method: Option<String>,
}

impl State {
    /// Stops asking where it has asked long enough. True when something changed.
    pub(super) fn tick(&mut self, now: Millis) -> bool {
        let mut changed = false;
        for page in self.pages.values_mut() {
            if page.armed.is_some_and(|at| at + ASKS_FOR <= now) {
                page.armed = None;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn changes_at(&self) -> Option<Millis> {
        { self.pages.values().filter_map(|page| page.armed) }
            .map(|at| at + ASKS_FOR)
            .min()
    }
}

/// The open tab's pull request.
struct Shown {
    /// Of its page.
    key: String,
    project: String,
    number: u64,
    payload: Value,
}

/// A merge that was confirmed, and what it was confirmed for.
struct Asked {
    method: String,
    head: Option<String>,
}

impl Main {
    /// The pull request the open thread's card names: the thread's own, else the branch's.
    #[must_use]
    pub fn thread_pull(&self) -> Option<PullRef> {
        let row = self.thread_row()?;
        let branch = self.git().and_then(|status| {
            let here = row.branch.is_none() || row.branch == status.ref_name;
            status.request.as_ref().filter(|_| here)
        });
        let Some(mut pull) = row.pull.clone() else {
            return branch.cloned();
        };
        // The branch's own change request says its title and state.
        if let Some(branch) = branch.filter(|branch| branch.number == pull.number) {
            pull.title = pull.title.or_else(|| branch.title.clone());
            pull.state = pull.state.or_else(|| branch.state.clone());
            pull.host = pull.host.or_else(|| branch.host.clone());
        }
        Some(pull)
    }

    /// Opens the page of the thread's pull request in the panel.
    pub fn open_pull(&mut self) {
        let Some(pull) = self.thread_pull() else {
            return;
        };
        self.open_surface(Surface::PullRequest {
            host: pull.host,
            repository: pull.repository,
            number: pull.number,
        });
    }

    fn shown_pull(&self) -> Option<Shown> {
        let Some(Surface::PullRequest {
            host,
            repository,
            number,
        }) = self.surface()
        else {
            return None;
        };
        let project = self.thread_row()?.project_id.clone();
        let host = host.as_deref();
        Some(Shown {
            key: format!(
                "{project}:{}/{repository}#{number}",
                host.unwrap_or_default()
            ),
            payload: pulls::reference(&project, repository, *number, host),
            number: *number,
            project,
        })
    }

    /// The page of the tab that is shown.
    #[must_use]
    pub fn pull_page(&self) -> Option<&Page> {
        let shown = self.shown_pull()?;
        self.commits.pulls.pages.get(&shown.key)
    }

    /// No page asks to be pressed again any more: what is in front of the user has changed.
    pub(in crate::app) fn disarm_pulls(&mut self) {
        for page in self.commits.pulls.pages.values_mut() {
            page.armed = None;
        }
    }

    /// Reads the shown pull request, unless it is read or being read.
    pub fn load_shown_pull(&mut self) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        if !self.commits.pulls.pages.contains_key(&shown.key) {
            self.commits
                .pulls
                .pages
                .entry(shown.key.clone())
                .or_default();
            self.read_pull(shown, false, None);
        }
    }

    /// Reads it again, from the host.
    pub fn refresh_pull(&mut self) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        if self.pull_page().is_some_and(|page| !page.merging) {
            self.read_pull(shown, true, None);
        }
    }

    /// `from_host`: past what the server keeps. `merge`: what to merge once it is read.
    fn read_pull(&mut self, shown: Shown, from_host: bool, merge: Option<Asked>) {
        self.commits.pulls.reads += 1;
        let number = self.commits.pulls.reads;
        let page = self
            .commits
            .pulls
            .pages
            .entry(shown.key.clone())
            .or_default();
        page.number = number;
        page.reading = true;
        page.armed = None;
        page.error = None;
        page.said_error = None;
        if !from_host {
            self.ask_pull(shown, number, merge);
            return;
        }
        let payload = json!({ "reference": shown.payload });
        self.call(Call::change(pulls::INVALIDATE, payload), move |main, _| {
            // Forgotten or not, the read says what the host has.
            if main.read_under_way(&shown.key, number) {
                main.ask_pull(shown, number, merge);
            }
        });
    }

    /// The page, while read `number` of it is still the last one.
    fn read_page(&mut self, key: &str, number: u64) -> Option<&mut Page> {
        let page = self.commits.pulls.pages.get_mut(key)?;
        (page.number == number).then_some(page)
    }

    fn read_under_way(&mut self, key: &str, number: u64) -> bool {
        self.read_page(key, number).is_some()
    }

    fn ask_pull(&mut self, shown: Shown, number: u64, merge: Option<Asked>) {
        let mut payload = shown.payload.clone();
        payload["allowStale"] = false.into();
        let activity = merge.is_none().then(|| shown.payload.clone());
        let key = shown.key.clone();
        self.call(Call::read(pulls::DETAIL, payload), move |main, answer| {
            main.read_detail(shown, number, answer, merge);
        });
        let Some(payload) = activity else { return };
        let call = Call::read(pulls::ACTIVITY, payload);
        self.call(call, move |main, answer| {
            let Some(page) = main.read_page(&key, number) else {
                return;
            };
            match answer {
                Ok(answer) => page.said = Some(pulls::conversation(&answer)),
                Err(refusal) => page.said_error = Some(refusal_words(&refusal)),
            }
        });
    }

    fn read_detail(
        &mut self,
        shown: Shown,
        number: u64,
        answer: Result<Value, Refusal>,
        merge: Option<Asked>,
    ) {
        let Some(page) = self.read_page(&shown.key, number) else {
            return;
        };
        page.reading = false;
        page.armed = None;
        let read = match answer {
            Ok(answer) => {
                serde_json::from_value::<Detail>(answer).map_err(|error| error.to_string())
            }
            Err(refusal) => Err(refusal_words(&refusal)),
        };
        let detail = match read {
            Ok(detail) => detail,
            Err(words) => {
                page.fresh = false;
                page.error = Some(words.clone());
                if merge.is_some() {
                    page.merging = false;
                    let number = shown.number;
                    self.notice = Some(format!("Could not merge pull request #{number}. {words}"));
                }
                return;
            }
        };
        let stacked = detail.may_be_stacked();
        // What is merged is what was on the screen when the question was answered.
        let still = merge.as_ref().is_none_or(|asked| {
            asked.head == detail.head_sha && detail.merge_methods().contains(&asked.method.as_str())
        });
        page.detail = Some(detail);
        page.fresh = true;
        match merge {
            Some(asked) if still => self.run_merge(shown, &asked),
            merge => {
                if merge.is_some() {
                    page.merging = false;
                    let number = shown.number;
                    self.notice = Some(format!(
                        "Pull request #{number} has changed. Look at it again before merging."
                    ));
                }
                if stacked {
                    self.ask_stack(shown, number);
                }
            }
        }
    }

    fn ask_stack(&mut self, shown: Shown, number: u64) {
        let call = Call::read(pulls::STACK, shown.payload);
        self.call(call, move |main, answer| {
            let Some(page) = main.read_page(&shown.key, number) else {
                return;
            };
            page.stack = match answer {
                Ok(Value::Null) => Stack::Alone,
                Ok(_) => Stack::Stacked,
                Err(_) => Stack::Failed,
            };
            if page.stack != Stack::Alone {
                page.armed = None;
            }
        });
    }

    /// The way the merge button merges.
    #[must_use]
    pub fn merge_method(&self) -> Option<String> {
        let shown = self.shown_pull()?;
        let page = self.commits.pulls.pages.get(&shown.key)?;
        let allowed = page.detail.as_ref()?.merge_methods();
        let config = self.settings.config().value();
        let wanted = [
            page.method.as_deref(),
            pulls::default_method(config, &shown.project),
            self.commits.pulls.last_method.as_deref(),
        ];
        pulls::preselected(&allowed, wanted).map(str::to_owned)
    }

    pub fn choose_merge_method(&mut self, method: &str) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        self.commits.pulls.last_method = Some(method.to_owned());
        if let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) {
            page.method = Some(method.to_owned());
            page.armed = None;
        }
    }

    /// The first press asks, a second one while it asks merges.
    pub fn merge_pull(&mut self, now: Millis) {
        let (Some(shown), Some(method)) = (self.shown_pull(), self.merge_method()) else {
            return;
        };
        let Some(page) = self.commits.pulls.pages.get_mut(&shown.key) else {
            return;
        };
        if page.merging || page.reading || !page.offers_merge() {
            return;
        }
        let Some(at) = page.armed.filter(|at| now < at + ASKS_FOR) else {
            page.armed = Some(now);
            return;
        };
        if now < at + TOO_SOON {
            return;
        }
        page.merging = true;
        let head = page.detail.as_ref().and_then(|d| d.head_sha.clone());
        self.notice = None;
        self.read_pull(shown, true, Some(Asked { method, head }));
    }

    fn run_merge(&mut self, shown: Shown, asked: &Asked) {
        let payload = pulls::merge_payload(shown.payload, &asked.method, asked.head.as_deref());
        let call = Call::change(pulls::RUN_ACTION, payload).within(MERGE_WITHIN);
        let (key, number) = (shown.key, shown.number);
        self.call(call, move |main, answer| {
            if let Some(page) = main.commits.pulls.pages.get_mut(&key) {
                page.merging = false;
                // Whatever was answered, what is on the page is from before it.
                page.fresh = false;
            }
            match answer {
                Ok(_) => {}
                Err(refusal) if refusal.tag == NOT_REACHED => {
                    main.notice = Some(format!(
                        "No answer came; pull request #{number} may have been merged"
                    ));
                }
                Err(refusal) => {
                    let words = refusal_words(&refusal);
                    let words = if words.is_empty() { REFUSED } else { &words };
                    main.notice = Some(format!("Could not merge pull request #{number}. {words}"));
                }
            }
            // Merged or not, the host may have something new to say.
            if main.shown_pull().is_some_and(|shown| shown.key == key) {
                main.refresh_pull();
            } else {
                main.commits.pulls.pages.remove(&key);
            }
        });
    }
}

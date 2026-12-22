//! The pages of the pull requests open in the panel: what was read, and merging.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::commits::pulls::{self, Detail, PullRef, Said};
use talia_native_client::commits::refusal_words;

use super::super::Main;
use super::super::right::Surface;

/// A merge is the host's work and can take a while.
const MERGE_WITHIN: Duration = Duration::from_secs(120);

const REFUSED: &str = "The host refused the merge. Check that you have write access, that the \
checks it requires have passed, and that the branch is not conflicting.";

/// One pull request's page.
#[derive(Debug, Default)]
pub struct Page {
    pub detail: Option<Detail>,
    pub error: Option<String>,
    pub said: Option<Vec<Said>>,
    pub said_error: Option<String>,
    /// The chosen way of merging, where one was chosen.
    pub method: Option<String>,
    /// The merge button was pressed once and asks to be pressed again.
    pub armed: bool,
    pub merging: bool,
}

#[derive(Default)]
pub struct State {
    /// By project and tab.
    pages: HashMap<String, Page>,
}

/// The open tab's pull request: the project, the repository, the number, and the page's key.
struct Shown {
    key: String,
    payload: Value,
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
        }
        Some(pull)
    }

    /// Opens the page of the thread's pull request in the panel.
    pub fn open_pull(&mut self) {
        let Some(pull) = self.thread_pull() else {
            return;
        };
        self.open_surface(Surface::PullRequest {
            repository: pull.repository,
            number: pull.number,
        });
    }

    fn shown_pull(&self) -> Option<Shown> {
        let Some(Surface::PullRequest { repository, number }) = self.surface() else {
            return None;
        };
        let row = self.thread_row()?;
        let pull = self
            .thread_pull()
            .filter(|pull| pull.number == *number && pull.repository == *repository);
        let host = pull.as_ref().and_then(|pull| pull.host.as_deref());
        Some(Shown {
            key: format!("{}:{repository}#{number}", row.project_id),
            payload: pulls::reference(&row.project_id, repository, *number, host),
        })
    }

    /// The page of the tab that is shown.
    #[must_use]
    pub fn pull_page(&self) -> Option<&Page> {
        let shown = self.shown_pull()?;
        self.commits.pulls.pages.get(&shown.key)
    }

    fn page_mut(&mut self, key: &str) -> &mut Page {
        self.commits.pulls.pages.entry(key.to_owned()).or_default()
    }

    /// Reads the shown pull request, unless it is read or being read.
    pub fn load_shown_pull(&mut self) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        if !self.commits.pulls.pages.contains_key(&shown.key) {
            self.read_pull(shown);
        }
    }

    /// Reads it again.
    pub fn refresh_pull(&mut self) {
        if let Some(shown) = self.shown_pull() {
            self.read_pull(shown);
        }
    }

    fn read_pull(&mut self, shown: Shown) {
        let page = self.page_mut(&shown.key);
        page.error = None;
        page.said_error = None;
        page.armed = false;
        let key = shown.key.clone();
        let call = Call::read(pulls::DETAIL, shown.payload.clone());
        self.call(call, move |main, answer| {
            let page = main.page_mut(&key);
            match answer {
                Ok(answer) => match serde_json::from_value(answer) {
                    Ok(detail) => page.detail = Some(detail),
                    Err(error) => page.error = Some(error.to_string()),
                },
                Err(refusal) => page.error = Some(refusal_words(&refusal)),
            }
        });
        let key = shown.key;
        let call = Call::read(pulls::ACTIVITY, shown.payload);
        self.call(call, move |main, answer| {
            let page = main.page_mut(&key);
            match answer {
                Ok(answer) => page.said = Some(pulls::conversation(&answer)),
                Err(refusal) => page.said_error = Some(refusal_words(&refusal)),
            }
        });
    }

    /// The way the merge button merges.
    #[must_use]
    pub fn merge_method(&self) -> Option<String> {
        let page = self.pull_page()?;
        let allowed = page.detail.as_ref()?.merge_methods();
        let chosen = page.method.as_deref();
        chosen
            .filter(|chosen| allowed.contains(chosen))
            .or_else(|| allowed.first().copied())
            .map(str::to_owned)
    }

    pub fn choose_merge_method(&mut self, method: &str) {
        if let Some(shown) = self.shown_pull() {
            let page = self.page_mut(&shown.key);
            page.method = Some(method.to_owned());
            page.armed = false;
        }
    }

    /// The first press asks, the second merges.
    pub fn merge_pull(&mut self) {
        let (Some(shown), Some(method)) = (self.shown_pull(), self.merge_method()) else {
            return;
        };
        let page = self.page_mut(&shown.key);
        if page.merging {
            return;
        }
        if !page.armed {
            page.armed = true;
            return;
        }
        page.armed = false;
        page.merging = true;
        let head = page.detail.as_ref().and_then(|d| d.head_sha.clone());
        let payload = pulls::merge_payload(shown.payload, &method, head.as_deref());
        let call = Call::change(pulls::RUN_ACTION, payload).within(MERGE_WITHIN);
        self.notice = None;
        let key = shown.key;
        self.call(call, move |main, answer| {
            main.page_mut(&key).merging = false;
            if let Err(refusal) = answer {
                let words = refusal_words(&refusal);
                let words = if words.is_empty() { REFUSED } else { &words };
                main.notice = Some(format!("Could not merge this pull request. {words}"));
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

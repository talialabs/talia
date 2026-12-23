//! The pages of the pull requests open in the panel: what was read.

use std::collections::HashMap;

use serde_json::{Value, json};
use talia_native_client::Call;
use talia_native_client::commits::pulls::{self, Detail, PullRef, Said};
use talia_native_client::commits::refusal_words;

use super::super::Main;
use super::super::right::Surface;

/// One pull request's page.
#[derive(Debug, Default)]
pub struct Page {
    pub detail: Option<Detail>,
    pub error: Option<String>,
    pub said: Option<Vec<Said>>,
    pub said_error: Option<String>,
    /// The number of the last read: an answer to an earlier one is dropped.
    number: u64,
}

#[derive(Default)]
pub struct State {
    /// By project and tab.
    pages: HashMap<String, Page>,
    /// The number of reads that were begun.
    reads: u64,
}

/// The open tab's pull request.
struct Shown {
    /// Of its page.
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
        })
    }

    /// The page of the tab that is shown.
    #[must_use]
    pub fn pull_page(&self) -> Option<&Page> {
        let shown = self.shown_pull()?;
        self.commits.pulls.pages.get(&shown.key)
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
            self.read_pull(shown, false);
        }
    }

    /// Reads it again, from the host.
    pub fn refresh_pull(&mut self) {
        if let Some(shown) = self.shown_pull() {
            self.read_pull(shown, true);
        }
    }

    /// `from_host`: past what the server keeps.
    fn read_pull(&mut self, shown: Shown, from_host: bool) {
        self.commits.pulls.reads += 1;
        let number = self.commits.pulls.reads;
        let page = self
            .commits
            .pulls
            .pages
            .entry(shown.key.clone())
            .or_default();
        page.number = number;
        page.error = None;
        page.said_error = None;
        if !from_host {
            self.ask_pull(shown, number);
            return;
        }
        let payload = json!({ "reference": shown.payload });
        self.call(Call::change(pulls::INVALIDATE, payload), move |main, _| {
            // Forgotten or not, the read says what the host has.
            if main.read_page(&shown.key, number).is_some() {
                main.ask_pull(shown, number);
            }
        });
    }

    /// The page, while read `number` of it is still the last one.
    fn read_page(&mut self, key: &str, number: u64) -> Option<&mut Page> {
        let page = self.commits.pulls.pages.get_mut(key)?;
        (page.number == number).then_some(page)
    }

    fn ask_pull(&mut self, shown: Shown, number: u64) {
        let mut payload = shown.payload.clone();
        payload["allowStale"] = false.into();
        let key = shown.key.clone();
        self.call(Call::read(pulls::DETAIL, payload), move |main, answer| {
            let Some(page) = main.read_page(&key, number) else {
                return;
            };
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
            let Some(page) = main.read_page(&key, number) else {
                return;
            };
            match answer {
                Ok(answer) => page.said = Some(pulls::conversation(&answer)),
                Err(refusal) => page.said_error = Some(refusal_words(&refusal)),
            }
        });
    }
}

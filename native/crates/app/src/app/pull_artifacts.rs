//! The Artifacts tab of a pull request's page: which page of them is shown, which one is open and
//! the report of that one.

use std::collections::HashMap;

use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_artifacts::{self as artifacts, Listing};

use super::Main;
use super::commits::pulls::Shown;
use super::pull_code::Tab;

#[derive(Default)]
pub struct State {
    /// By page of a pull request.
    views: HashMap<String, View>,
    /// The number of the last read.
    number: u64,
}

pub struct View {
    /// The head it is of: another one begins again.
    head: Option<String>,
    /// The page of the list, from 1.
    pub page: u64,
    /// The one that is open.
    pub open: Option<u64>,
    /// Of `page`.
    pub listing: Option<Listing>,
    /// The last read failed.
    pub error: Option<String>,
    reading: Option<u64>,
    /// The page was refreshed: it is read again once the host has been.
    stale: bool,
    /// Of the one that is open.
    pub report: Option<Report>,
}

/// The HTML report of an artifact.
pub struct Report {
    number: u64,
    updated_at: String,
    /// What came: the source, or why there is none to show.
    pub source: Option<Result<String, String>>,
    reading: Option<u64>,
}

impl View {
    fn new(head: Option<String>) -> Self {
        Self {
            head,
            page: 1,
            open: None,
            listing: None,
            error: None,
            reading: None,
            stale: false,
            report: None,
        }
    }

    #[must_use]
    pub fn reading(&self) -> bool {
        self.reading.is_some()
    }
}

impl Main {
    /// Where the host lists the artifacts of the page shown, where it has any.
    #[must_use]
    pub fn pull_artifacts_address(&self) -> Option<String> {
        let detail = self.pull_page()?.detail.as_ref()?;
        if detail.capabilities.artifacts != Some(true) {
            return None;
        }
        artifacts::address(&detail.provider, &detail.url)
    }

    #[must_use]
    pub fn pull_artifacts(&self) -> Option<&View> {
        self.pull_artifacts.views.get(&self.shown_pull()?.key)
    }

    fn artifacts_tab(&self) -> Option<Shown> {
        let shown = self.shown_pull()?;
        if self.pull_tab() != Tab::Artifacts {
            return None;
        }
        self.pull_artifacts_address()?;
        Some(shown)
    }

    /// Reads what the tab shows, unless it has it for the head the page shows. To be called
    /// whenever the view, the tab or an answer changes.
    pub(crate) fn follow_pull_artifacts(&mut self) {
        let Some(shown) = self.artifacts_tab() else {
            return;
        };
        let Some(page) = self.pull_page() else {
            return;
        };
        let reading_page = page.reading;
        let head = page
            .detail
            .as_ref()
            .and_then(|detail| detail.head_sha.clone());
        let view = self
            .pull_artifacts
            .views
            .entry(shown.key.clone())
            .or_insert_with(|| View::new(head.clone()));
        if view.head != head {
            *view = View::new(head);
        }
        // After a refresh: the server forgets what it holds before the page is read.
        let again = view.stale && !reading_page;
        let first = view.listing.is_none() && view.error.is_none() && view.reading.is_none();
        if again {
            view.stale = false;
            view.reading = None;
            if let Some(report) = &mut view.report {
                report.source = None;
                report.reading = None;
            }
        }
        if first || again {
            self.read_pull_artifacts(&shown);
        }
        self.read_pull_report(&shown);
    }

    fn read_pull_artifacts(&mut self, shown: &Shown) {
        self.pull_artifacts.number += 1;
        let number = self.pull_artifacts.number;
        let Some(view) = self.pull_artifacts.views.get_mut(&shown.key) else {
            return;
        };
        view.reading = Some(number);
        let input = artifacts::input(&shown.payload, view.page, view.head.as_deref(), None);
        let key = shown.key.clone();
        self.call(Call::read(artifacts::READ, input), move |main, answer| {
            let Some(view) = main.pull_artifacts.views.get_mut(&key) else {
                return;
            };
            if view.reading != Some(number) {
                return;
            }
            view.reading = None;
            match understood(answer) {
                Ok(listing) => {
                    view.listing = Some(listing);
                    view.error = None;
                }
                // What was read before stays.
                Err(words) => view.error = Some(words),
            }
            main.follow_pull_artifacts();
        });
    }

    /// The report of the artifact that is open, where it has one that is not here.
    fn read_pull_report(&mut self, shown: &Shown) {
        let Some(view) = self.pull_artifacts.views.get_mut(&shown.key) else {
            return;
        };
        let Some(open) = view.open else {
            view.report = None;
            return;
        };
        // While the list is read again, what was open stays.
        let Some(listing) = &view.listing else {
            return;
        };
        let updated = listing
            .items
            .iter()
            .find(|one| one.number == open)
            .and_then(|one| one.html_updated_at.clone());
        let Some(updated_at) = updated else {
            view.report = None;
            return;
        };
        let held = view
            .report
            .as_ref()
            .filter(|report| report.number == open && report.updated_at == updated_at);
        if held.is_some_and(|report| report.source.is_some() || report.reading.is_some()) {
            return;
        }
        self.pull_artifacts.number += 1;
        let number = self.pull_artifacts.number;
        let input = artifacts::input(
            &shown.payload,
            view.page,
            view.head.as_deref(),
            Some((open, &updated_at)),
        );
        view.report = Some(Report {
            number: open,
            updated_at,
            source: None,
            reading: Some(number),
        });
        let key = shown.key.clone();
        self.call(Call::read(artifacts::READ, input), move |main, answer| {
            let report = main
                .pull_artifacts
                .views
                .get_mut(&key)
                .and_then(|view| view.report.as_mut());
            let Some(report) = report.filter(|report| report.reading == Some(number)) else {
                return;
            };
            report.reading = None;
            report.source = Some(understood(answer).and_then(|listing| {
                listing
                    .html
                    .ok_or_else(|| "Preview unavailable".to_owned())
            }));
        });
    }

    /// A press on an artifact: it opens, or closes again.
    pub fn toggle_pull_artifact(&mut self, artifact: u64) {
        let Some(shown) = self.artifacts_tab() else {
            return;
        };
        let Some(view) = self.pull_artifacts.views.get_mut(&shown.key) else {
            return;
        };
        view.open = (view.open != Some(artifact)).then_some(artifact);
        view.report = None;
        self.read_pull_report(&shown);
    }

    /// "Previous" and "Next".
    pub fn turn_pull_artifacts(&mut self, to: u64) {
        let Some(shown) = self.artifacts_tab() else {
            return;
        };
        let Some(view) = self.pull_artifacts.views.get_mut(&shown.key) else {
            return;
        };
        let next = view
            .listing
            .as_ref()
            .is_some_and(|listing| listing.has_next_page);
        if to == 0 || (to > view.page && !next) || to == view.page {
            return;
        }
        *view = View {
            page: to,
            ..View::new(view.head.clone())
        };
        self.read_pull_artifacts(&shown);
    }

    /// "Retry" under what could not be read.
    pub fn retry_pull_artifacts(&mut self) {
        let Some(shown) = self.artifacts_tab() else {
            return;
        };
        let Some(view) = self.pull_artifacts.views.get_mut(&shown.key) else {
            return;
        };
        if view.reading.is_some() {
            return;
        }
        view.error = None;
        view.report = None;
        self.read_pull_artifacts(&shown);
    }

    /// The page is read again from the host, and then so are its artifacts.
    pub(crate) fn stale_pull_artifacts(&mut self) {
        let Some(shown) = self.shown_pull() else {
            return;
        };
        if let Some(view) = self.pull_artifacts.views.get_mut(&shown.key) {
            view.stale = true;
        }
    }
}

fn understood(answer: Result<Value, talia_native_client::Refusal>) -> Result<Listing, String> {
    answer
        .map_err(|refusal| refusal_words(&refusal))
        .and_then(|value| {
            serde_json::from_value(value).map_err(|_| "The server's answer cannot be read.".into())
        })
}

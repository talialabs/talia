//! The state of Settings, Reports: the reports of faults in talia that the server keeps. One is
//! sent only by the button under its open, exact text ([`Main::send_report`]); nothing else in the
//! app calls that.

use serde_json::Value;
use talia_native_client::fault_reports::{self as rules, Reports, State as Sending};

use super::Main;
use super::settings::Page;

/// Why the last press did not send a report.
pub struct Failure {
    pub id: String,
    pub why: String,
    /// GitHub's page with the text written already.
    pub page: Option<String>,
}

#[derive(Default)]
pub struct State {
    /// Which question for the list is the newest: only its answer counts, as an older one does not
    /// know of a report that was sent since. None is on its way at 0.
    asking: u64,
    last: u64,
    reports: Option<Reports>,
    problem: Option<String>,
    /// The report whose whole text is in view.
    open: Option<String>,
    /// The one on its way.
    sending: Option<String>,
    failure: Option<Failure>,
    /// Which visit of the page an answer belongs to.
    visit: u64,
}

impl Main {
    #[must_use]
    pub fn fault_reports(&self) -> Option<&Reports> {
        self.fault_reports.reports.as_ref()
    }

    #[must_use]
    pub fn fault_reports_problem(&self) -> Option<&str> {
        self.fault_reports.problem.as_deref()
    }

    #[must_use]
    pub fn open_report(&self) -> Option<&str> {
        self.fault_reports.open.as_deref()
    }

    #[must_use]
    pub fn sending_report(&self) -> Option<&str> {
        self.fault_reports.sending.as_deref()
    }

    #[must_use]
    pub fn report_failure(&self, id: &str) -> Option<&Failure> {
        let failure = self.fault_reports.failure.as_ref();
        failure.filter(|one| one.id == id)
    }

    /// Asks for the reports when the page is opened, and forgets them when it goes.
    pub(super) fn sync_fault_reports(&mut self) {
        if self.settings_page() != Some(Page::Reports) {
            self.fault_reports = State {
                visit: self.fault_reports.visit + 1,
                last: self.fault_reports.last,
                ..State::default()
            };
            return;
        }
        // Who writes one is picked there, among them the generators' models.
        if self.own_settings_page() == Some(Page::Reports) {
            self.load_task_lists();
        }
        let page = &self.fault_reports;
        if page.reports.is_none() && page.problem.is_none() && page.asking == 0 {
            self.read_reports();
        }
    }

    pub fn read_reports(&mut self) {
        let page = &mut self.fault_reports;
        page.last += 1;
        page.asking = page.last;
        let asked = page.last;
        self.call(rules::list(), move |main, answer| {
            let machine = &main.environment;
            let page = &mut main.fault_reports;
            if page.asking != asked {
                return;
            }
            page.asking = 0;
            match answer {
                Ok(answer) => main.show_reports(&answer),
                Err(refusal) => page.problem = Some(rules::refused(&refusal, machine)),
            }
        });
    }

    /// What the server has. Scenes give their own.
    pub fn show_reports(&mut self, answer: &Value) {
        let page = &mut self.fault_reports;
        page.reports = rules::read(answer);
        let none = page.reports.is_none();
        page.problem = none.then(|| "This server keeps no reports.".to_owned());
    }

    /// Shows the whole text of a report, or hides it.
    pub fn show_report(&mut self, id: &str) {
        let open = &mut self.fault_reports.open;
        *open = (open.as_deref() != Some(id)).then(|| id.to_owned());
    }

    /// Sends the report whose exact text is in view. A press of a person, and only that, gets here.
    pub fn send_report(&mut self, id: &str) {
        let page = &mut self.fault_reports;
        if page.sending.is_some() || page.open.as_deref() != Some(id) {
            return;
        }
        let reports = page.reports.iter().flat_map(|list| &list.reports);
        let Some(Sending::Ready(shown)) =
            { reports }.find(|one| one.id == id).map(|one| &one.state)
        else {
            return;
        };
        let call = rules::send(id, shown);
        page.sending = Some(id.to_owned());
        page.failure = None;
        let (id, visit) = (id.to_owned(), page.visit);
        self.call(call, move |main, answer| {
            let machine = &main.environment;
            let page = &mut main.fault_reports;
            if page.visit != visit {
                return;
            }
            page.sending = None;
            let failed = match answer {
                Ok(answer) => rules::sent(&answer).err(),
                // Whether it arrived, the list says.
                Err(refusal) => Some((rules::refused(&refusal, machine), None)),
            };
            page.failure = failed.map(|(why, page)| Failure { id, why, page });
            main.read_reports();
        });
    }
}

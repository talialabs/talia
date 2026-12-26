//! Sends one kept report of a fault in talia (`talia-reports`) to talia's
//! public issues, over GitHub's API and under the account this server is
//! signed in to there. **Only when its user presses for that one report in the
//! app, with the exact text in view**: there is no switch, no command and no
//! tool for it, and nothing is ever sent by itself.
//!
//! The text is made anew at the press, with every name this server knows then,
//! and only the very text that was shown is sent.
//!
//! The report box of the app files here too. Its text is a person's, who reads
//! and changes it: what may be private in it is named, and with what surely is
//! nothing is sent.

mod route;
mod sender;

use std::sync::Arc;

use axum::extract::Request;
use axum::http::Method;
use axum::routing::post;
use talia_app::{Feature, Registry};
use talia_pull_requests::GitHubClient;

pub use route::Reports;
use sender::OnGitHub;
pub use sender::{Sender, Shown, Tracker};

pub struct ReportSenderFeature;

impl Feature for ReportSenderFeature {
    fn name(&self) -> &'static str {
        "report-sender"
    }

    fn register(&self, app: &mut Registry) {
        let github = app.needs::<dyn GitHubClient>();
        let reports = Reports {
            sender: Arc::new(Sender {
                options: app.needs(),
                env: app.needs(),
                names: app.needs(),
                tracker: Arc::new(OnGitHub(github)),
            }),
            auth: app.needs(),
            store: app.needs(),
            model: app.wants(),
        };
        let (sends, writes) = (reports.clone(), reports.clone());
        let (looks, checks, files) = (reports.clone(), reports.clone(), reports.clone());
        app.http(
            Method::POST,
            "/api/talia/reports",
            post(move |request: Request| {
                let reports = reports.clone();
                async move { reports.list(request).await }
            }),
        );
        app.http(
            Method::POST,
            "/api/talia/reports/send",
            post(move |request: Request| {
                let reports = sends.clone();
                async move { reports.send(request).await }
            }),
        );
        app.http(
            Method::POST,
            "/api/talia/report-box/look",
            post(move |request: Request| {
                let reports = looks.clone();
                async move { reports.look(request).await }
            }),
        );
        app.http(
            Method::POST,
            "/api/talia/report-box/write",
            post(move |request: Request| {
                let reports = writes.clone();
                async move { reports.write(request).await }
            }),
        );
        app.http(
            Method::POST,
            "/api/talia/report-box/check",
            post(move |request: Request| {
                let reports = checks.clone();
                async move { reports.check(request).await }
            }),
        );
        app.http(
            Method::POST,
            "/api/talia/report-box/send",
            post(move |request: Request| {
                let reports = files.clone();
                async move { reports.send_box(request).await }
            }),
        );
    }
}

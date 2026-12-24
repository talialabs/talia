//! The reports with the text they would have in public, and sending one, at
//! most once.

use std::sync::Arc;

use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use talia_app::{Need, ServerOptions};
use talia_issues::{NewIssue, Reason, Scope, TrackerError, github_issues};
use talia_kernel::{Cause, Env, PrivateNames, cause};
use talia_prims::DateTimeUtc;
use talia_pull_requests::GitHubClient;
use talia_reports::{Folder, Issue, REPOSITORY, Refusal, SENT_PER_DAY, scrub, sent_lately};

/// Reports in the list, the newest. Older ones stay in their folder.
const LISTED: usize = 50;

/// Where an issue is made. Tests have their own.
#[async_trait]
pub trait Tracker: Send + Sync {
    /// The new issue's address.
    async fn file(&self, issue: &Issue) -> Result<String, TrackerError>;
}

/// github.com, with the sign-in the rest of the server uses.
pub(crate) struct OnGitHub(pub Need<dyn GitHubClient>);

#[async_trait]
impl Tracker for OnGitHub {
    async fn file(&self, issue: &Issue) -> Result<String, TrackerError> {
        let repository = format!("{}/{}", REPOSITORY.0, REPOSITORY.1);
        let github = github_issues(Arc::clone(self.0.get()));
        let made = github.create(NewIssue {
            at: Scope {
                cwd: "",
                host: "github.com",
                scope: &repository,
            },
            title: &issue.title,
            body: &issue.body,
            labels: &[],
            assignees: &[],
        });
        let made = made.await?;
        let address = made["url"].as_str().map(str::to_owned);
        address.ok_or_else(|| TrackerError::failed("GitHub gave no address."))
    }
}

/// What stood on the screen when somebody pressed.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    pub id: String,
    pub title: String,
    pub body: String,
}

pub struct Sender {
    pub options: Need<ServerOptions>,
    pub env: Need<Env>,
    pub names: Need<dyn PrivateNames>,
    pub tracker: Arc<dyn Tracker>,
}

impl Sender {
    fn folder(&self) -> Folder {
        Folder::of(&self.options.get().state_dir)
    }

    fn now(&self) -> DateTimeUtc {
        DateTimeUtc::now(&*self.env.get().clock)
    }

    /// `{repository, perDay, left, more, reports}`, the newest report first.
    pub async fn list(&self) -> Result<Value, Cause> {
        let names = self.names.get().names().await?;
        let (folder, now) = (self.folder(), self.now());
        let listed = tokio::task::spawn_blocking(move || {
            let mut names = names;
            names.extend(scrub::machine());
            let reports = folder.list()?.reports;
            let left = SENT_PER_DAY.saturating_sub(sent_lately(&reports, now));
            let shown = reports.iter().take(LISTED);
            Ok::<_, std::io::Error>(json!({
                "repository": format!("{}/{}", REPOSITORY.0, REPOSITORY.1),
                "perDay": SENT_PER_DAY,
                "left": left,
                "more": reports.len().saturating_sub(LISTED),
                "reports": shown.map(|report| entry(report, &names)).collect::<Vec<_>>(),
            }))
        });
        listed.await.map_err(cause)?.map_err(cause)
    }

    /// What became of it: `{sent, issue?, why?, page?}`.
    pub async fn send(&self, shown: Shown) -> Value {
        match self.sent(shown).await {
            Ok(address) => json!({ "sent": true, "issue": address }),
            Err(why) => why,
        }
    }

    async fn sent(&self, shown: Shown) -> Result<String, Value> {
        let why = |why: String| json!({ "sent": false, "why": why });
        let failed = |error: &dyn std::fmt::Display| {
            tracing::warn!(%error, "a report was not sent");
            why("The report could not be read, so nothing was sent.".to_owned())
        };
        let refused = |refusal: Refusal| match refusal {
            Refusal::Invalid(said) => why(said),
            Refusal::Io(error) => failed(&error),
        };
        let names = self.names.get().names().await;
        let mut names = names.map_err(|error| failed(&error))?;
        let (folder, now) = (self.folder(), self.now());
        let begins = folder.clone();
        let Shown { id, title, body } = shown;
        let (wanted, shown) = (id.clone(), Issue { title, body });
        let begun = tokio::task::spawn_blocking(move || {
            names.extend(scrub::machine());
            let reports = begins.list()?.reports;
            let report = reports.iter().find(|it| it["id"].as_str() == Some(&wanted));
            let no = |why: &str| Refusal::Invalid(why.to_owned());
            let report = report.ok_or_else(|| no("There is no such report."))?;
            let issue = talia_reports::issue(report, &names);
            let issue = issue.map_err(|held| Refusal::Invalid(held.to_string()))?;
            if issue != shown {
                return Err(no(
                    "The report is another one now than the one you saw, so nothing was sent. Look at it again.",
                ));
            }
            // Noted before it is sent: one that may have arrived is not sent twice.
            begins.begin_sending(&wanted, now)?;
            Ok(issue)
        });
        let begun = begun.await.map_err(|error| failed(&error))?;
        let issue = begun.map_err(refused)?;

        let made = self.tracker.file(&issue).await;
        // A failure without a reason may have come after GitHub took it.
        let surely_not = |error: &TrackerError| error.reason != Reason::Failed;
        let end = match &made {
            Ok(address) => Some(Some(address.clone())),
            Err(error) if surely_not(error) => Some(None),
            Err(_) => None,
        };
        if let Some(address) = end {
            let ended =
                tokio::task::spawn_blocking(move || folder.end_sending(&id, address.as_deref()));
            // It is on GitHub or it is not, whatever the folder says of it.
            match ended.await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "a sent report was not noted"),
                Err(error) => tracing::warn!(%error, "a sent report was not noted"),
            }
        }
        made.map_err(|error| {
            if surely_not(&error) {
                let mut answer = why(error.shown());
                // There a person can press once more, with their own sign-in.
                answer["page"] = json!(talia_reports::page(&issue));
                answer
            } else {
                why("GitHub did not say whether it took the report, so it is not sent again. Look there first.".to_owned())
            }
        })
    }
}

/// One report as a person sees it. `title` and `body` are the exact text; `why`
/// says what keeps the report here.
fn entry(report: &Map<String, Value>, names: &[String]) -> Value {
    let mut entry = Map::new();
    for key in [
        "id",
        "createdAt",
        "seen",
        "kind",
        "place",
        "issue",
        "sentAt",
    ] {
        if let Some(value) = report.get(key) {
            entry.insert(key.to_owned(), value.clone());
        }
    }
    let actual = report["actual"].as_str().unwrap_or_default();
    entry.insert("actual".to_owned(), json!(actual));
    match talia_reports::issue(report, names) {
        Ok(issue) => {
            entry.insert("title".to_owned(), json!(issue.title));
            entry.insert("body".to_owned(), json!(issue.body));
        }
        Err(held) => {
            entry.insert("why".to_owned(), json!(held.to_string()));
        }
    }
    Value::Object(entry)
}

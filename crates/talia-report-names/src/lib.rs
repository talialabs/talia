//! The names this server knows that say whose it is, for a report that may
//! hold none (`talia-reports`). A list that cannot be read, or that nobody
//! gives, is no reason to let its names through: then there is no answer.

use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use talia_app::{Environment, Feature, Need, Registry, ServerOptions, Want};
use talia_kernel::{Cause, LinkedEnvironments, PrivateNames, ProviderSnapshots, cause};
use talia_reports::{REPORT_THREAD, is_plain};
use talia_shell::ProjectShells;
use talia_store::Store;

const GIT_LIMIT: Duration = Duration::from_secs(5);
/// Threads that were deleted too: what they were about is remembered. Those
/// that write a report are named by talia itself ([`REPORT_THREAD`]).
const THREADS: &str = "
  SELECT title, json_extract(payload_json, '$.branch'),
    json_extract(payload_json, '$.worktreePath')
  FROM orchestration_v2_projection_threads
  WHERE substr(thread_id, 1, length(?1)) <> ?1";
/// Projects that were deleted too; what is known of the others' repositories
/// comes from the list of projects.
const PROJECTS: &str = "SELECT title, workspace_root FROM projection_projects";
/// Titles that threads have until somebody names them.
const UNNAMED: &[&str] = &["new thread", "untitled"];

pub struct ReportNamesFeature;

impl Feature for ReportNamesFeature {
    fn name(&self) -> &'static str {
        "report-names"
    }

    fn register(&self, app: &mut Registry) {
        let names = Names {
            options: app.needs(),
            store: app.needs(),
            environment: app.needs(),
            projects: app.wants(),
            providers: app.wants(),
            linked: app.wants(),
        };
        app.provides::<dyn PrivateNames>(Arc::new(names));
    }
}

pub struct Names {
    pub options: Need<ServerOptions>,
    pub store: Need<Store>,
    pub environment: Need<dyn Environment>,
    pub projects: Want<dyn ProjectShells>,
    pub providers: Want<dyn ProviderSnapshots>,
    pub linked: Want<dyn LinkedEnvironments>,
}

fn missing(what: &str) -> Cause {
    cause(format!("nobody lists the {what}"))
}

#[async_trait]
impl PrivateNames for Names {
    async fn names(&self) -> Result<Vec<String>, Cause> {
        let mut names = Vec::new();
        let projects = self.projects.get().ok_or_else(|| missing("projects"))?;
        for project in projects.list().await? {
            for name in talia_shell::project_names(&project).map_err(cause)? {
                // The owner of `owner/name` is said alone too.
                let owner = name.split_once('/').filter(|(_, name)| !name.contains('/'));
                names.extend(owner.map(|(owner, _)| owner.to_owned()));
                names.push(name);
            }
        }
        names.extend(self.all_projects().await.map_err(cause)?);
        let providers = self.providers.get().ok_or_else(|| missing("accounts"))?;
        for provider in providers.current() {
            let provider = serde_json::to_value(provider).map_err(cause)?;
            for value in [
                &provider["instanceId"],
                &provider["displayName"],
                &provider["badgeLabel"],
                &provider["auth"]["email"],
                &provider["auth"]["label"],
            ] {
                names.extend(value.as_str().map(str::to_owned));
            }
        }
        let linked = self.linked.get().ok_or_else(|| missing("other machines"))?;
        let links = linked.list().await;
        let links = links.map_err(|failure| cause(failure.message))?;
        names.extend(links.iter().filter_map(|link| text(link, "label")));

        let own = self.environment.get().descriptor().await.map_err(cause)?;
        names.extend(text(&own, "label"));
        names.extend(self.threads().await.map_err(cause)?);
        names.extend(self.git_user().await?);
        names.retain(|name| !name.trim().is_empty());
        Ok(names)
    }
}

impl Names {
    /// Titles and folders of all projects.
    async fn all_projects(&self) -> Result<Vec<String>, talia_store::Error> {
        let read = self.store.get().read(|conn| {
            let mut statement = conn.prepare_cached(PROJECTS)?;
            let mut rows = statement.query([])?;
            let mut found = Vec::new();
            while let Some(row) = rows.next()? {
                found.extend([row.get::<_, String>(0)?, row.get(1)?]);
            }
            Ok::<_, talia_store::Error>(found)
        });
        read.await
    }

    /// Titles, branches and folders of all threads.
    async fn threads(&self) -> Result<Vec<String>, talia_store::Error> {
        let read = self.store.get().read(|conn| {
            let mut statement = conn.prepare_cached(THREADS)?;
            let mut rows = statement.query([REPORT_THREAD])?;
            let mut found = Vec::new();
            while let Some(row) = rows.next()? {
                for column in 0..3 {
                    found.extend(row.get::<_, Option<String>>(column)?);
                }
            }
            Ok::<_, talia_store::Error>(found)
        });
        let mut names = read.await?;
        names.retain(|name| {
            // One plain word as a title says nothing, and would hold back every
            // report with it.
            let name = name.trim().to_lowercase();
            !is_plain(&name) && !UNNAMED.contains(&name.as_str())
        });
        names.sort_unstable();
        names.dedup();
        Ok(names)
    }

    /// Who git says the user is, whole and each word of it. Without a name git
    /// ends with 1, and with 128 where its settings cannot be read.
    async fn git_user(&self) -> Result<Vec<String>, Cause> {
        let mut git = tokio::process::Command::new("git");
        git.args(["config", "--get-regexp", r"^user\.(name|email)$"])
            .current_dir(&self.options.get().state_dir)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(GIT_LIMIT, git.output()).await;
        let output = output.map_err(cause)?.map_err(cause)?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(cause("git's settings cannot be read"));
        }
        let said = String::from_utf8_lossy(&output.stdout);
        let values = said.lines().filter_map(|line| line.split_once(' '));
        Ok(values
            .flat_map(|(_, value)| {
                let account = value.split('@').next();
                let words = value.split_whitespace();
                std::iter::once(value).chain(words).chain(account)
            })
            .map(str::to_owned)
            .collect())
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

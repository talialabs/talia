//! A project's own `gh` login, on its page of defaults (`ProjectSourceControlAccountRow`).

use serde_json::Value;
use talia_native_client::trackers;
use talia_native_client::trackers_rules::{self as rules, Change, Group};
use talia_native_client::{Refusal, usage};

use super::{Main, lost};
use crate::app::notices::Notice;

#[derive(Default)]
pub struct State {
    /// Whether this session may write settings; `None` until the server has said.
    may_write: Option<bool>,
    /// The logins were asked to be shown.
    revealed: bool,
}

/// What the row of a project says and offers.
pub struct ProjectAccount {
    /// `owner/name` on GitHub.
    pub repository: String,
    pub owner: String,
    /// The logins that work on the repository's host.
    pub accounts: Vec<String>,
    /// The project's own choice.
    pub rule: Option<String>,
    /// The chosen login does not work any more.
    pub stale: bool,
    /// What it reads as without a choice of its own.
    pub default: Option<String>,
    /// The variable on the server that goes before any choice.
    pub variable: Option<String>,
    /// The host is not turned off.
    pub enabled: bool,
}

impl Main {
    /// A project's page was opened: what its row needs is asked for.
    pub(in crate::app) fn look_up_project_account(&mut self, project: &str) {
        self.trackers.project = State::default();
        if self.project_repository(project).is_none() {
            return;
        }
        self.scan_tools();
        if self.trackers.unread {
            self.read_settings_again();
        }
        self.with_session(|main, session| {
            if let Some(session) = session {
                main.may_write_project_account(usage::may_write_settings(&session));
            }
        });
    }

    /// What the server said this session may do. Scenes give their own.
    pub fn may_write_project_account(&mut self, may: bool) {
        self.trackers.project.may_write = Some(may);
    }

    /// The host and `owner/name` of a project that is on GitHub.
    fn project_repository(&self, project: &str) -> Option<(String, String)> {
        let mut projects = self.view.shell.projects.iter();
        let project = projects.find(|one| one.id == project)?;
        rules::repository_on_github(project.repository_identity.as_ref()?)
    }

    /// The row of this project; none until the server has said who is signed in, and where there
    /// is nothing to choose.
    #[must_use]
    pub fn project_account(&self, project: &str) -> Option<ProjectAccount> {
        let (host, repository) = self.project_repository(project)?;
        let github = self.tools()?.iter().find(|one| one.kind == "github")?;
        // A host that is not listed any more keeps the row, so that a choice can still be cleared.
        let group = rules::groups(&github.logins)
            .into_iter()
            .find(|group| group.host == host)
            .unwrap_or_else(|| Group {
                host: host.clone(),
                ..Group::default()
            });
        let choice = self.github_hosts()[&host].clone();
        let rule = choice["repositories"][&repository]
            .as_str()
            .map(str::to_owned);
        if group.selectable.len() < 2 && rule.is_none() {
            return None;
        }
        let owner = repository.split('/').next().unwrap_or_default().to_owned();
        Some(ProjectAccount {
            stale: rule
                .as_ref()
                .is_some_and(|rule| !group.selectable.contains(rule)),
            default: rules::effective(&group, &choice, &owner),
            enabled: choice["enabled"] != Value::Bool(false),
            variable: group.variable,
            accounts: group.selectable,
            repository,
            owner,
            rule,
        })
    }

    /// Whether a choice can be saved now: the whole map of the hosts is sent, so it must be the
    /// server's newest.
    #[must_use]
    pub fn may_choose_project_account(&self) -> bool {
        self.trackers.project.may_write == Some(true)
            && self.trackers.sending.is_empty()
            && !self.trackers.unread
            && self.hosts_managed("github.hosts").is_none()
    }

    /// Why the row is off, where that is worth saying.
    #[must_use]
    pub fn project_account_locked(&self) -> Option<String> {
        self.hosts_managed("github.hosts").or_else(|| {
            let refused = self.trackers.project.may_write == Some(false);
            let why = if refused {
                "This session may not change the server's settings."
            } else if self.settings_unreadable() {
                "The settings could not be read."
            } else {
                return None;
            };
            Some(why.to_owned())
        })
    }

    #[must_use]
    pub fn project_accounts_shown(&self) -> bool {
        self.trackers.project.revealed
    }

    pub fn show_project_accounts(&mut self, shown: bool) {
        self.trackers.project.revealed = shown;
    }

    /// Chooses this project's login, or with none lets it follow the owner again.
    pub fn choose_project_account(&mut self, project: &str, account: Option<String>) {
        if !self.may_choose_project_account() {
            return;
        }
        let Some((host, repository)) = self.project_repository(project) else {
            return;
        };
        let change = Change::Rule {
            owner: false,
            name: repository,
            account,
        };
        let next = rules::next_hosts(&self.github_hosts(), &host, &change);
        let number = self.begin_change("GitHub accounts");
        self.call(rules::set_hosts(&next), move |main, answer| {
            main.trackers.sending.retain(|one| one.0 != number);
            match answer {
                Ok(settings) => main.settings_saved(settings),
                Err(refusal) => main.project_account_not_saved(&refusal),
            }
        });
    }

    fn project_account_not_saved(&mut self, refusal: &Refusal) {
        let words = if lost(refusal) && !refusal.never_sent() {
            self.read_settings_again();
            "No answer from the server: the GitHub account choice may have been saved.".to_owned()
        } else {
            let why = trackers::why(refusal, "");
            format!("The GitHub account choice was not saved: {why}")
        };
        self.notify(Notice::error(words));
    }
}

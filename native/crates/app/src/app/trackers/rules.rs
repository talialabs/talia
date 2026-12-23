//! What is done with GitHub's account rules and with the scopes a project reads from a tracker.

use serde_json::Value;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::trackers;
use talia_native_client::trackers::Account;
use talia_native_client::trackers_rules::{self as rules, Change, Group};

use super::{Main, lost};
use crate::app::notices::Notice;

impl Main {
    /// The list that is open: an account picker, an override menu or a project's scopes, by its key.
    #[must_use]
    pub fn chooser(&self) -> Option<&str> {
        self.trackers.chooser.as_deref()
    }

    pub fn toggle_chooser(&mut self, key: &str) {
        let open = self.trackers.chooser.as_deref() != Some(key);
        self.trackers.chooser = open.then(|| key.to_owned());
    }

    pub fn close_chooser(&mut self) {
        self.trackers.chooser = None;
    }

    /// GitHub's choices for each host, as the settings have them.
    #[must_use]
    pub fn github_hosts(&self) -> &Value {
        &self.server_config().settings()["sourceControlHosts"]["github"]["hosts"]
    }

    /// The hosts the rules are shown for: those `gh` holds a login on, and those with rules.
    #[must_use]
    pub fn github_groups(&self) -> Vec<Group> {
        let github = self
            .tools()
            .into_iter()
            .flatten()
            .find(|one| one.kind == "github");
        let found = github.map(|one| one.logins.as_slice()).unwrap_or_default();
        rules::with_ruled_hosts(rules::groups(found), self.github_hosts())
    }

    /// The repositories of the projects, for the rules' candidates.
    pub fn identities(&self) -> impl Iterator<Item = &Identity> {
        let projects = self.view.shell.projects.iter();
        projects.filter_map(|one| one.repository_identity.as_ref())
    }

    /// Changes one host's rules. Nothing while another change is not answered.
    pub fn change_host_rule(&mut self, host: &str, change: &Change) {
        if self.locked(false).is_some() {
            return;
        }
        let next = rules::next_hosts(self.github_hosts(), host, change);
        self.close_chooser();
        let number = self.begin_change("GitHub accounts");
        self.call(rules::set_hosts(&next), move |main, answer| {
            main.trackers.sending.retain(|one| one.0 != number);
            match answer {
                Ok(settings) => {
                    main.settings_saved(settings);
                    main.after_a_change();
                }
                Err(refusal) => {
                    if !refusal.never_sent() {
                        main.after_a_change();
                    }
                    let words = if lost(&refusal) {
                        "No answer from the server: the GitHub account choice may have been saved."
                            .to_owned()
                    } else {
                        let why = trackers::why(&refusal, "");
                        format!("The GitHub account choice was not saved: {why}")
                    };
                    main.notify(Notice::error(words));
                }
            }
        });
    }

    /// Picks or drops one scope of a project for this account, and binds what is left.
    pub fn pick_scope(&mut self, account: &str, project: &str, scope: &str) {
        if self.locked(true).is_some() {
            return;
        }
        let Some(one) = self
            .tracker_accounts()
            .and_then(|all| all.iter().find(|one| one.key() == account))
            .filter(|one| one.connected && one.account.is_some())
        else {
            return;
        };
        let current = one.bound_scopes(project);
        let mut picked = current.clone();
        match picked.iter().position(|key| key == scope) {
            Some(at) => {
                picked.remove(at);
            }
            None => picked.push(scope.to_owned()),
        }
        let call = binding_call(one, project, &current, &picked);
        let name = format!("{} {} of a project", one.name, one.scope_noun);
        let number = self.begin_change(&name);
        self.call(call, move |main, answer| {
            main.trackers.sending.retain(|one| one.0 != number);
            let Err(refusal) = answer else {
                return main.after_a_change();
            };
            if !refusal.never_sent() {
                main.after_a_change();
            }
            let words = if lost(&refusal) {
                format!("No answer from the server: the {name} may have been changed.")
            } else {
                format!(
                    "The {name} was not changed: {}",
                    trackers::why(&refusal, "")
                )
            };
            main.notify(Notice::error(words));
        });
    }
}

fn binding_call(
    one: &Account,
    project: &str,
    current: &[String],
    picked: &[String],
) -> talia_native_client::Call {
    let next = rules::binding(&one.tracker, one.id.as_deref(), current, picked);
    rules::bind(project, one.id.as_deref(), next)
}

//! The repositories the open thread changed, on the card: the status of each drawn one is
//! followed, and a Git action on a row runs in that repository's folder and nowhere else.

use std::collections::BTreeSet;

use serde_json::json;
use talia_native_client::details_card::repositories::{self, Repository, VISIBLE};
use talia_native_client::{Call, Follow, News};

use super::{Checkout, STATUS, checkout_news};
use crate::app::Main;

impl Main {
    /// Those of the open thread, none where the card does not have them.
    #[must_use]
    pub fn repositories(&self) -> Vec<Repository> {
        let Some(thread) = self.thread() else {
            return Vec::new();
        };
        if !self.card_shows("repositories") {
            return Vec::new();
        }
        let cwd = self.thread_row().map(|row| row.cwd.as_str());
        repositories::changed(&thread.rewind.scopes, &thread.rewind.marks, cwd)
    }

    /// All of them are listed, not only the first ones.
    #[must_use]
    pub fn repositories_listed(&self) -> bool {
        let open = self.commits.expanded.as_deref();
        self.thread_id().is_some() && open == self.thread_id()
    }

    pub fn toggle_repositories(&mut self) {
        self.commits.expanded = if self.repositories_listed() {
            None
        } else {
            self.thread_id().map(str::to_owned)
        };
        self.follow_repositories();
    }

    /// Those that are drawn.
    #[must_use]
    pub fn repositories_shown(&self) -> Vec<Repository> {
        let mut listed = self.repositories();
        if !self.repositories_listed() {
            listed.truncate(VISIBLE);
        }
        listed
    }

    /// The name of the listed repository in `cwd`; none for the thread's own folder.
    #[must_use]
    pub fn repository_name(&self, cwd: &str) -> Option<String> {
        if self.status_folder() == Some(cwd) {
            return None;
        }
        let mut listed = self.repositories().into_iter();
        listed.find(|one| one.cwd == cwd).map(|one| one.name)
    }

    /// Follows the status of each repository that is drawn. Called whenever the view changes.
    pub(crate) fn follow_repositories(&mut self) {
        let thread = self.thread_id().map(str::to_owned);
        if self.commits.others_thread != thread {
            self.commits.others_thread = thread;
            self.commits.row_menu = None;
            // What was asked about another thread's repository is not asked over this one.
            let own = self.status_folder().map(str::to_owned);
            let other = |cwd: &str| own.as_deref() != Some(cwd);
            self.commits.dialog.take_if(|one| other(&one.cwd));
            self.commits.question.take_if(|one| other(&one.cwd));
        }
        let wanted: BTreeSet<String> = if self.details_hidden {
            BTreeSet::new()
        } else {
            let shown = self.repositories_shown().into_iter();
            shown.map(|one| one.cwd).collect()
        };
        let others = self.commits.others.keys();
        let gone: Vec<String> = others
            .filter(|cwd| !wanted.contains(*cwd))
            .cloned()
            .collect();
        for cwd in gone {
            if let Some(old) = self.commits.others.remove(&cwd) {
                self.unfollow(old.number);
            }
            self.commits.row_menu.take_if(|open| *open == cwd);
        }
        for cwd in wanted {
            if self.commits.others.contains_key(&cwd) {
                continue;
            }
            // Only what is local: a remote read of every listed one would fetch on a timer.
            let follow = Follow::always(STATUS, json!({"cwd": cwd, "includeRemote": false}));
            let folder = cwd.clone();
            let number = self.follow(follow, move |main, news| {
                main.repository_news(&folder, news);
            });
            let checkout = Checkout {
                cwd: cwd.clone(),
                number,
                status: None,
                error: None,
            };
            self.commits.others.insert(cwd, checkout);
        }
    }

    fn repository_news(&mut self, cwd: &str, news: News) {
        if let Some(checkout) = self.commits.others.get_mut(cwd) {
            checkout_news(checkout, news);
            self.dialog_follows_branch(cwd);
        }
    }

    /// The folder of the listed repository whose actions are listed.
    #[must_use]
    pub fn repository_menu(&self) -> Option<&str> {
        self.commits.row_menu.as_deref()
    }

    /// Opens or closes the actions of a listed repository. Opening asks for what the remote has.
    pub fn toggle_repository_menu(&mut self, cwd: &str) {
        let open = self.repository_menu() == Some(cwd);
        self.close_git_menus();
        if open || !self.commits.others.contains_key(cwd) {
            return;
        }
        self.close_menu();
        self.commits.row_menu = Some(cwd.to_owned());
        let call = Call::read("vcs.refreshStatus", json!({ "cwd": cwd }));
        // What it finds arrives on the status' stream.
        self.call(call, |_, _| {});
    }
}

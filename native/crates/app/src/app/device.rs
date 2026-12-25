//! What a person chose on this device holds on every server, as the web app has one store of it
//! for every environment. The disk is that one copy; each server's screen holds what it last read
//! there, and reads again when something was written and when it is shown.

use rune::TextEdit;

use super::issues::IssueViews;
use super::pages::Page;
use super::pulls::PullViews;
use super::saved_views::ViewsPage;
use super::{App, Main};

impl App {
    /// Every screen takes up what was chosen since this was last asked. True when there was
    /// something.
    pub(super) fn share_choices(&mut self) -> bool {
        let kept = self.store.choices_kept();
        if std::mem::replace(&mut self.choices_seen, kept) == kept {
            return false;
        }
        if let Some(main) = self.main_mut() {
            main.take_up_choices();
        }
        for main in self.machines.every_parked() {
            main.take_up_choices();
        }
        self.hidden_limits = self.store.hidden_limits();
        // Another window of this app may have turned SnapShots off, or chosen another key.
        self.sync_snapshot_shortcut();
        true
    }
}

impl Main {
    /// Reads anew all of this device that this screen holds.
    pub(super) fn take_up_choices(&mut self) {
        let Some(store) = self.choices_store() else {
            return;
        };
        self.take_up_preferences(&store);
        self.take_up_voice_device(&store);
        let wraps = store.word_wrap();
        if self.code_blocks.wraps_by_default() != wraps {
            self.apply_word_wrap(wraps);
        }
        self.take_up_file_views(&store);
        let issues = self.issues.filter().clone();
        self.issues.views.take_up(&store, IssueViews::FILE, &issues);
        let pulls = self.pulls.filter().clone();
        self.pulls.views.take_up(&store, PullViews::FILE, &pulls);
        self.take_up_issue_filter(store.issue_filter());
        self.take_up_pull_filter(store.pull_filter());
    }

    /// The last filter of the list of issues.
    fn take_up_issue_filter(&mut self, mut filter: talia_native_client::issues::Filter) {
        // Which projects are shown is of the page's tab here.
        if self.page_tab(Page::Issues).is_some() {
            filter.hidden.clone_from(&self.issues.filter().hidden);
        }
        if filter == self.issues.filter().clone().bounded() {
            return;
        }
        // Words that are typed and not sent yet stay in the field.
        if filter.query != self.issues.filter().query {
            self.issues.search = TextEdit::new(&filter.query);
        }
        let open = self.shows_page(Page::Issues);
        self.narrow_issues(filter, open);
    }

    /// The last filter of the list of pull requests.
    fn take_up_pull_filter(&mut self, mut filter: talia_native_client::pull_list::Filter) {
        // A project of another server would leave this one's list empty.
        let projects = &self.view.shell.projects;
        if self.view.shell.loaded && { filter.project_id.as_ref() }
            .is_some_and(|id| !projects.iter().any(|project| project.id == *id))
        {
            filter.project_id = None;
        }
        // Which projects are shown is of the page's tab here.
        if self.page_tab(Page::Pulls).is_some() {
            filter
                .project_id
                .clone_from(&self.pulls.filter().project_id);
        }
        if filter == self.pulls.filter().normalized() {
            return;
        }
        let open = self.shows_page(Page::Pulls);
        self.narrow_pulls(filter, open);
    }
}

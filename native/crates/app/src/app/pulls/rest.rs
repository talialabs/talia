//! What the list of pull requests does besides reading: a pasted address opens its request, the
//! key copies the link of the one that stands beside, and what stops the list says what to do.

use rune::PointerPress;
use talia_native_client::outside::link::Repository;
use talia_native_client::palette_rest::{self as copy, Shown, Target};
use talia_native_client::pull_list::Entry;
use talia_native_client::pull_list_rest::pasted_address;
use talia_native_client::thread_pulls::url::{self, Parsed};
use talia_native_client::wire::Project;
use talia_native_client::workflows::Pull;

use super::{Main, Page, State, Which};

impl State {
    /// The list's last answer asked for the settings of a host that signs in there
    /// (`pullRequestAuthenticationSettingsProvider`).
    #[must_use]
    pub fn asks_to_sign_in(&self) -> bool {
        let searched = self.read(Which::Searched);
        if searched.error.is_some() {
            searched.signs_in
        } else {
            self.read(Which::Baseline).signs_in
        }
    }

    /// The host has more than a list may hold.
    #[must_use]
    pub fn at_the_most(&self) -> bool {
        let active = self.active();
        let cut = active.data.as_ref().is_some_and(|data| data.truncated);
        cut && active.answered == active.request && !self.has_more()
    }
}

/// The menu of a row (`showPullRequestLinkContextMenu`), at the pointer or under the row.
#[derive(Clone, Debug)]
pub struct RowMenu {
    pub key: String,
    pub address: String,
    pub host: String,
    pub provider: String,
    pub at: PointerPress,
}

/// The host a project's repository is on.
fn host_of(project: &Project) -> Option<&str> {
    let identity = project.repository_identity.as_ref()?;
    let key = identity.origin.as_ref().map(|one| &one.canonical_key);
    let key = key.unwrap_or(&identity.canonical_key);
    key.split_once('/').map(|(host, _)| host)
}

impl Main {
    /// Return in the search field: a pasted address opens its request, everything else is searched
    /// for.
    pub fn submit_pull_search(&mut self) {
        let typed = self.pulls.search.text.clone();
        let pasted = pasted_address(&typed).and_then(url::parse);
        let Some((found, project)) =
            pasted.and_then(|found| Some((found.clone(), self.project_for(&found)?)))
        else {
            self.send_pull_search();
            return;
        };
        let mut one = Pull {
            project,
            host: Some(found.authority.unwrap_or(found.host)),
            repository: found.repository,
            number: found.number,
        };
        // A listed request is taken as its row spells it: the address is read in lower case.
        if let Some(entry) = self.listed_pull(&one) {
            one.project.clone_from(&entry.project_id);
            one.host = Some(entry.host.clone());
            one.repository.clone_from(&entry.repository);
        }
        self.clear_pull_search();
        self.show_pull_page(one);
    }

    /// The row of this request, in any of the lists read so far.
    fn listed_pull(&self, one: &Pull) -> Option<&Entry> {
        let host = one.host.as_deref().unwrap_or_default();
        let held = super::EVERY.iter();
        held.filter_map(|&which| self.pulls.read(which).data.as_ref())
            .flat_map(|data| &data.entries)
            .find(|entry| {
                entry.number == one.number
                    && entry.host.eq_ignore_ascii_case(host)
                    && entry.repository.eq_ignore_ascii_case(&one.repository)
            })
    }

    /// The project that reads a request of this address (`resolveChangeRequestLinkTarget`): one
    /// that is a checkout of the repository, else one on its host, else the chosen project where
    /// it has no repository of its own. The chosen project goes first.
    fn project_for(&self, found: &Parsed) -> Option<String> {
        let chosen = self.pulls.filter.project_id.as_deref();
        let held = self.view.shell.projects.iter();
        let mut projects: Vec<&Project> = held.map(|one| &**one).collect();
        projects.sort_by_key(|project| Some(project.id.as_str()) != chosen);
        let repository = Repository {
            host: found.host.clone(),
            path: found.repository.clone(),
            address: String::new(),
        };
        let own = projects.iter().find(|one| repository.is_of(one));
        let hosted = || {
            let host = found.host.as_str();
            projects.iter().find(|one| host_of(one) == Some(host))
        };
        let folder = || {
            projects
                .iter()
                .find(|one| Some(one.id.as_str()) == chosen && one.repository_identity.is_none())
        };
        let found = own.or_else(hosted).or_else(folder);
        found.map(|project| project.id.clone())
    }

    /// A right press on a row, or the menu key while it has the keyboard.
    pub fn open_pull_row_menu(&mut self, entry: &Entry, at: PointerPress) {
        self.pulls.menu = None;
        self.pulls.sub = None;
        self.pulls.row_menu = Some(RowMenu {
            key: entry.key(),
            address: entry.url.clone(),
            host: entry.host.clone(),
            provider: entry.provider.clone(),
            at,
        });
    }

    pub fn close_pull_row_menu(&mut self) {
        self.pulls.row_menu = None;
    }

    /// The link of the request beside the list, where the page of pull requests is in front.
    #[must_use]
    pub(crate) fn pull_beside_reference(&self) -> Option<Target> {
        if self.page() != Some(Page::Pulls) {
            return None;
        }
        let chosen = self.pulls.chosen()?;
        let mut listed = super::EVERY.iter().filter_map(|&which| {
            let data = self.pulls.read(which).data.as_ref()?;
            data.entries.iter().find(|entry| chosen.is(entry))
        });
        let address = match listed.next() {
            Some(entry) => entry.url.clone(),
            None => self.pull_page()?.detail.as_ref()?.url.clone(),
        };
        copy::reference(Shown::Pull(&address), None, None)
    }
}

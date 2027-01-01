//! A thread's linked pull requests: the list of the panel and of the card, linking one and
//! unlinking it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{PointerPress, TextEdit};
use talia_native_client::Call;
use talia_native_client::commits::refusal_words;
use talia_native_client::pullwork;
use talia_native_client::thread_pulls::identity::Identity;
use talia_native_client::thread_pulls::input::{self, Resolved};
use talia_native_client::thread_pulls::{self, Link, Sort, url};

use super::Main;
use super::notices::Notice;
use super::quotes::{put, written};
use super::right::Surface;
use crate::thread_pulls_view::PullDrag;

#[derive(Default)]
pub struct State {
    pub sort: Sort,
    /// The threads whose card shows all their pull requests.
    expanded: HashSet<String>,
    /// The row whose menu is open.
    menu: Option<String>,
    /// Where it was right pressed open, when not by its button.
    menu_at: Option<PointerPress>,
    /// The sort menu is open.
    pub sorting: bool,
    /// "Link pull request", by the thread it was opened for.
    dialogs: HashMap<String, Dialog>,
    /// How many requests to link were sent.
    sent: u64,
}

/// "Link pull request".
#[derive(Default)]
pub struct Dialog {
    pub reference: TextEdit,
    /// It was submitted or the field was left, so that what is wrong is said.
    pub dirty: bool,
    /// The number of the request under way.
    pending: Option<u64>,
    pub error: Option<String>,
}

impl Dialog {
    #[must_use]
    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }
}

/// Which of the thread's links a row or a menu means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Which {
    pub host: String,
    pub repository: String,
    pub number: u64,
}

/// The pull request among `links` that an address names, one that was dismissed not among them.
pub(super) fn pull_of(links: &[Link], address: &str) -> Option<Which> {
    let found = url::parse(address)?;
    let key = url::key(&found.host, &found.repository, found.number, Some(address));
    let which = Which {
        host: key.host,
        repository: key.repository,
        number: key.number,
    };
    let mut links = links.iter().filter(|link| link.source != "stack-dismissed");
    links.any(|link| which.means(link)).then_some(which)
}

impl Which {
    #[must_use]
    pub fn of(link: &Link) -> Self {
        Self {
            host: link.host.clone(),
            repository: link.repository.clone(),
            number: link.number,
        }
    }

    pub(super) fn means(&self, link: &Link) -> bool {
        link.number == self.number && link.repository == self.repository && link.host == self.host
    }

    /// For element keys.
    #[must_use]
    pub fn key(&self) -> String {
        format!("{}/{}#{}", self.host, self.repository, self.number)
    }
}

impl Main {
    /// The open thread's links, the dismissed ones among them.
    #[must_use]
    pub fn linked_pulls(&self) -> Arc<Vec<Link>> {
        let row = self.thread_row();
        row.map_or_else(Arc::default, |row| Arc::clone(&row.pulls))
    }

    /// The server has the open thread, so that there is something to link to.
    #[must_use]
    pub fn links_pulls(&self) -> bool {
        let open = self.thread_id();
        open.is_some_and(|id| self.view.shell.thread(id).is_some())
    }

    /// The pull requests the card lists below the one it names.
    #[must_use]
    pub fn other_pulls<'a>(&self, links: &'a [Link]) -> Vec<&'a Link> {
        let named = self.thread_pull();
        let named = named.as_ref();
        let lines = thread_pulls::lines(links).into_iter();
        lines
            .map(|line| line.link)
            .filter(|link| {
                named.is_none_or(|named| {
                    named.number != link.number
                        || !named.repository.eq_ignore_ascii_case(&link.repository)
                })
            })
            .collect()
    }

    #[must_use]
    pub fn pulls_expanded(&self) -> bool {
        let open = self.thread_id();
        open.is_some_and(|id| self.thread_pulls.expanded.contains(id))
    }

    pub fn toggle_pulls_expanded(&mut self) {
        let Some(id) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if !self.thread_pulls.expanded.remove(&id) {
            self.thread_pulls.expanded.insert(id);
        }
    }

    pub fn open_pulls(&mut self) {
        self.open_surface(Surface::PullRequests);
    }

    #[must_use]
    pub fn linked_menu(&self) -> Option<&str> {
        self.thread_pulls.menu.as_deref()
    }

    pub fn toggle_linked_menu(&mut self, key: &str) {
        let open = self.linked_menu() == Some(key);
        self.thread_pulls.menu = (!open).then(|| key.to_owned());
        self.thread_pulls.menu_at = None;
    }

    /// A right press on a row opens its menu at the pointer.
    pub fn open_linked_menu_at(&mut self, key: &str, at: PointerPress) {
        self.thread_pulls.menu = Some(key.to_owned());
        self.thread_pulls.menu_at = Some(at);
    }

    #[must_use]
    pub fn linked_menu_at(&self) -> Option<PointerPress> {
        self.thread_pulls.menu_at
    }

    pub fn close_linked_menu(&mut self) {
        self.thread_pulls.menu = None;
    }

    pub fn sort_pulls(&mut self, sort: Sort) {
        self.thread_pulls.sorting = false;
        self.keep_preference(Sort::KEPT, sort.id().into());
    }

    /// The repository of the open thread's project.
    fn pull_project(&self) -> Option<&Identity> {
        let project = &self.thread_row()?.project_id;
        let mut projects = self.view.shell.projects.iter();
        let project = projects.find(|one| &one.id == project)?;
        project.repository_identity.as_ref()
    }

    /// Where the page of this pull request can be read: in the panel when it is on the host of the
    /// thread's project, else only in the browser.
    #[must_use]
    pub fn reads_pull_of(&self, host: &str) -> bool {
        self.pull_project()
            .is_some_and(|project| project.host() == host)
    }

    pub fn open_linked_pull(&mut self, which: &Which) {
        self.open_surface(Surface::PullRequest {
            project: None,
            host: Some(which.host.clone()).filter(|host| !host.is_empty()),
            repository: which.repository.clone(),
            number: which.number,
        });
    }

    pub fn open_link_dialog(&mut self) {
        if !self.links_pulls() {
            return;
        }
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.thread_pulls.dialogs.entry(thread).or_default();
        }
    }

    pub fn close_link_dialog(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.thread_pulls.dialogs.remove(&thread);
        }
    }

    /// "Link pull request" of the open thread. That of another one waits there, with what was
    /// typed; upstream closes it (`registerChatOverlay` in `LinkPullRequestDialog.tsx`).
    #[must_use]
    pub fn link_dialog(&self) -> Option<&Dialog> {
        self.thread_pulls.dialogs.get(self.thread_id()?)
    }

    pub fn link_dialog_mut(&mut self) -> Option<&mut Dialog> {
        let thread = self.thread_id()?.to_owned();
        self.thread_pulls.dialogs.get_mut(&thread)
    }

    /// What the field names so far.
    #[must_use]
    pub fn link_resolved(&self) -> Option<Resolved> {
        let dialog = self.link_dialog()?;
        input::resolve(&dialog.reference.text, self.pull_project())
    }

    pub fn link_reference_typed(&mut self) {
        if let Some(dialog) = self.link_dialog_mut() {
            dialog.error = None;
        }
    }

    /// Links what the field names.
    pub fn submit_link(&mut self) {
        let resolved = self.link_resolved();
        let number = self.thread_pulls.sent + 1;
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let Some(dialog) = self.thread_pulls.dialogs.get_mut(&thread) else {
            return;
        };
        if dialog.pending.is_some() {
            return;
        }
        dialog.dirty = true;
        let Some(Resolved::Link { url, .. }) = resolved else {
            return;
        };
        let Some(command) = thread_pulls::link_command(&thread, &url) else {
            return;
        };
        dialog.pending = Some(number);
        dialog.error = None;
        self.thread_pulls.sent = number;
        let named = url::parse(&url).map_or(0, |found| found.number);
        self.call(Call::command(command), move |main, answer| {
            let seen = main.is_in_sight(&thread);
            let dialog = main.thread_pulls.dialogs.get_mut(&thread);
            let dialog = dialog.filter(|dialog| dialog.pending == Some(number));
            let waits = dialog.is_some();
            match answer {
                Ok(_) if waits => {
                    main.thread_pulls.dialogs.remove(&thread);
                }
                Ok(_) => {}
                Err(refusal) => {
                    let why = refusal_words(&refusal);
                    if let Some(dialog) = dialog {
                        dialog.pending = None;
                        dialog.error = Some(why.clone());
                    }
                    // The dialog, or its thread, was left while the server was asked.
                    if !(waits && seen) {
                        main.say(None, format!("Could not link #{named}: {why}"));
                    }
                }
            }
        });
    }

    /// Links the change request at `address` to the open thread, from a link's menu.
    pub(crate) fn link_pull_at(&mut self, address: &str) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.link_pull_to(&thread, address);
        }
    }

    pub(super) fn link_pull_to(&mut self, thread: &str, address: &str) {
        let Some(command) = thread_pulls::link_command(thread, address) else {
            return;
        };
        self.call(Call::command(command), move |main, answer| {
            if let Err(refusal) = answer {
                let why = refusal_words(&refusal);
                main.notify(Notice::error("Unable to link pull request").text(why));
            }
        });
    }

    /// "Unlink from thread", and for one found in a stack "Dismiss from thread".
    pub fn unlink_pull(&mut self, which: &Which) {
        self.close_linked_menu();
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let links = self.linked_pulls();
        let Some(link) = links.iter().find(|link| which.means(link)) else {
            return;
        };
        let command = thread_pulls::unlink_command(&thread, link);
        let number = link.number;
        self.call(Call::command(command), move |main, answer| {
            if let Err(refusal) = answer {
                let why = refusal_words(&refusal);
                main.say(None, format!("Could not unlink #{number}: {why}"));
            }
        });
    }
}

impl Main {
    /// A row of the list was let go on a message field: the thread's, or that of the side chat
    /// `side`. Its chip goes to the end of what is written there.
    pub(crate) fn drop_pull(&mut self, dragged: &PullDrag, side: Option<&str>) {
        let record = dragged.record.clone();
        let Some(thread) = side.or(self.thread_id()).map(str::to_owned) else {
            return;
        };
        // Kept as the field's list keeps a pull request that is picked there.
        self.keep_records(vec![serde_json::to_value(&record).unwrap_or_default()]);
        let added = |draft: &mut TextEdit| {
            let next = pullwork::handed(&written(draft), "", Some(&record));
            put(draft, &next);
        };
        if side.is_none() {
            self.in_message_of(&thread, |main| {
                main.in_own_draft(added);
                // The field may hold something else just now: then that is what is said.
                if main.words_aside().is_some() {
                    main.say_kept_aside();
                }
            });
        } else if self.side_words_aside(&thread).is_some() {
            // An answer goes without what a chip points at: it belongs to the message. So it is with a
            // queued message that is edited.
            self.in_side_words(&thread, added);
            let after = match self.editing_queued_of(Some(&thread)) {
                Some(_) => "It is in the field again after the edit.",
                None => "It is in the field again after the question.",
            };
            self.notify(Notice::info("Added to your message").text(after));
        } else {
            self.in_side_words(&thread, added);
            self.chips_in_side(&thread, false);
        }
    }
}

//! The issues page and one issue: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use talia_native_client::issues::{
    self, Comment, CommentsPage, Detail, Entry, Filter, Link, LinkedThread, Listing, Order,
    Reference, Status, Who,
};
use talia_native_client::time::Millis;

use super::Main;
use super::right::Surface;

/// The wait after the last letter of a search (the web app's).
const SEARCH_AFTER: Millis = 300;

/// A list that drops from a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dropdown {
    Sort,
    Filters,
    Tracker,
    /// What can be done with the shown issue.
    Actions,
    /// The threads it can be linked to.
    Link,
    /// The threads it is linked to.
    Linked,
}

#[derive(Default)]
pub struct State {
    filter: Filter,
    pub search: TextEdit,
    search_due: Option<Millis>,
    listing: Option<Listing>,
    /// Which request for the first page is the newest.
    asked: u64,
    loading: bool,
    error: Option<String>,
    /// The host whose next page is being read.
    continuing: Option<String>,
    /// Why "Load more" failed, by host.
    more_failed: HashMap<String, String>,
    menu: Option<Dropdown>,
    /// The issue that stands beside the list.
    selected: Option<String>,
    /// Issues that were opened, by [`id`].
    opened: HashMap<String, Opened>,
    /// The issue a comment is being written on.
    writing: Option<String>,
    /// The field of that comment.
    pub comment: TextEdit,
    /// Comments not sent yet, by issue.
    drafts: HashMap<String, String>,
    /// Comments that go to the customer, by issue.
    public: HashSet<String>,
    /// Links of threads whose issue was asked for.
    read_links: HashSet<String>,
}

/// One issue as far as it has been read.
#[derive(Debug, Default)]
pub struct Opened {
    pub reference: Reference,
    /// The row it was opened from, shown until it is here.
    pub seed: Option<Entry>,
    /// Where it is on the tracker.
    pub url: String,
    pub detail: Option<Detail>,
    pub loading: bool,
    /// Why it could not be read, or not read again.
    pub error: Option<String>,
    /// Comments before those of `detail`.
    older: Vec<Comment>,
    /// Where they carry on, once a page of them was read.
    older_cursor: Option<Option<String>>,
    pub loading_older: bool,
    pub posting: bool,
    pub moving: bool,
    /// The threads it is linked to.
    pub threads: Option<Vec<LinkedThread>>,
    pub linking: bool,
    /// What could not be done, in the web app's words.
    pub problem: Option<String>,
    asked: u64,
}

impl Opened {
    /// Older comments first.
    pub fn comments(&self) -> impl Iterator<Item = &Comment> {
        let shown = self.detail.as_ref().map_or(&[][..], |d| &d.comments);
        { self.older.iter() }
            .filter(move |old| !shown.iter().any(|new| new.id == old.id))
            .chain(shown)
    }

    #[must_use]
    pub fn older_cursor(&self) -> Option<&str> {
        match &self.older_cursor {
            Some(cursor) => cursor.as_deref(),
            None => self.detail.as_ref()?.comments_cursor.as_deref(),
        }
    }
}

/// What an issue is known by here.
#[must_use]
pub fn id(issue: &Reference) -> String {
    format!(
        "{} {} {} {}",
        issue.tracker, issue.host, issue.scope, issue.key
    )
    .to_lowercase()
}

impl State {
    /// The unsent comments of a screen this one takes the place of.
    pub(super) fn take_over(&mut self, old: Self) {
        self.drafts = old.drafts;
        self.public = old.public;
    }

    #[must_use]
    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    #[must_use]
    pub fn listing(&self) -> Option<&Listing> {
        self.listing.as_ref()
    }

    #[must_use]
    pub fn loading(&self) -> bool {
        self.loading
    }

    #[must_use]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    #[must_use]
    pub fn continuing(&self) -> Option<&str> {
        self.continuing.as_deref()
    }

    #[must_use]
    pub fn more_failed(&self, host: &str) -> Option<&str> {
        self.more_failed.get(host).map(String::as_str)
    }

    #[must_use]
    pub fn menu(&self) -> Option<Dropdown> {
        self.menu
    }

    #[must_use]
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    #[must_use]
    pub fn opened(&self, id: &str) -> Option<&Opened> {
        self.opened.get(id)
    }

    #[must_use]
    pub fn writing(&self, id: &str) -> bool {
        self.writing.as_deref() == Some(id)
    }

    #[must_use]
    pub fn goes_public(&self, id: &str) -> bool {
        self.public.contains(id)
    }

    /// When the search is to be sent.
    #[must_use]
    pub fn search_due(&self) -> Option<Millis> {
        self.search_due
    }
}

impl Main {
    /// The page was opened: what it shows is read again.
    pub(super) fn issues_opened(&mut self) {
        self.issues.menu = None;
        self.load_issues(false);
        if let Some(id) = self.issues.selected.clone() {
            self.load_issue(&id, false);
        }
    }

    /// Reads the first page of the list. `refresh`: from the tracker, not from what was read a
    /// moment ago.
    pub fn load_issues(&mut self, refresh: bool) {
        self.issues.asked += 1;
        let asked = self.issues.asked;
        self.issues.loading = true;
        let call = issues::list(&self.issues.filter, refresh);
        self.call(call, move |main, answer| {
            let state = &mut main.issues;
            if state.asked != asked {
                return;
            }
            state.loading = false;
            state.continuing = None;
            match answer
                .map_err(|refusal| issues::said(&refusal))
                .and_then(Listing::read)
            {
                Ok(listing) => {
                    state.listing = Some(listing);
                    state.error = None;
                    state.more_failed.clear();
                }
                Err(error) => state.error = Some(error),
            }
        });
    }

    /// The list is narrowed otherwise: what was there is another list.
    fn filter_issues(&mut self, change: impl FnOnce(&mut Filter)) {
        let mut filter = self.issues.filter.clone();
        change(&mut filter);
        if filter == self.issues.filter {
            return;
        }
        self.issues.filter = filter;
        self.issues.listing = None;
        self.issues.error = None;
        self.load_issues(false);
    }

    pub fn set_issue_status(&mut self, status: Status) {
        self.filter_issues(|filter| filter.status = status);
    }

    pub fn set_issue_involvement(&mut self, who: Who) {
        self.filter_issues(|filter| filter.who = who);
    }

    pub fn set_issue_order(&mut self, order: Order) {
        self.issues.menu = None;
        self.filter_issues(|filter| filter.order = order);
    }

    pub fn set_issue_tracker(&mut self, host: Option<String>) {
        self.issues.menu = None;
        self.filter_issues(|filter| filter.host = host);
    }

    /// Hides the project's issues, or shows them again.
    pub fn toggle_issue_project(&mut self, project: &str) {
        let project = project.to_owned();
        self.filter_issues(|filter| {
            if !filter.hidden.remove(&project) {
                filter.hidden.insert(project);
            }
        });
    }

    /// Everything the menu "Filters" and the search narrow by.
    pub fn clear_issue_filters(&mut self) {
        self.issues.search = TextEdit::default();
        self.issues.search_due = None;
        self.filter_issues(|filter| {
            *filter = Filter {
                order: filter.order,
                ..Filter::default()
            };
        });
    }

    /// The search field changed, or only its caret moved. Returns when the text is to be sent.
    pub fn issue_search_typed(&mut self, now: Millis) -> Option<Millis> {
        let same = self.issues.search.text.trim() == self.issues.filter.query;
        self.issues.search_due = (!same).then_some(now + SEARCH_AFTER);
        self.issues.search_due
    }

    /// Return in the search field sends it at once.
    pub fn send_issue_search(&mut self) {
        self.issues.search_due = None;
        let query = self.issues.search.text.to_string().trim().to_owned();
        self.filter_issues(|filter| filter.query = query);
    }

    pub fn clear_issue_search(&mut self) {
        self.issues.search = TextEdit::default();
        self.send_issue_search();
    }

    /// True when the search was sent because its wait is over.
    pub(super) fn issues_tick(&mut self, now: Millis) -> bool {
        let due = self.issues.search_due.is_some_and(|due| due <= now);
        if due {
            self.send_issue_search();
        }
        due
    }

    /// The next page of one host's repositories.
    pub fn more_issues(&mut self, host: &str) {
        let Some(listing) = &self.issues.listing else {
            return;
        };
        let cursors = listing.cursors_of(host);
        if cursors.is_empty() || self.issues.continuing.is_some() || self.issues.loading {
            return;
        }
        let asked = self.issues.asked;
        let host = host.to_owned();
        self.issues.continuing = Some(host.clone());
        let call = issues::more(&self.issues.filter, &cursors);
        self.call(call, move |main, answer| {
            let state = &mut main.issues;
            // Another list has been asked for meanwhile.
            if state.asked != asked {
                return;
            }
            state.continuing = None;
            let page = answer
                .map_err(|refusal| issues::said(&refusal))
                .and_then(Listing::read);
            match (page, &mut state.listing) {
                (Ok(page), Some(listing)) => {
                    listing.add_page(page, &cursors);
                    state.more_failed.remove(&host);
                }
                (Err(error), _) => {
                    state.more_failed.insert(host, error);
                }
                (Ok(_), None) => {}
            }
        });
    }

    pub fn toggle_issue_menu(&mut self, menu: Dropdown) {
        self.issues.menu = (self.issues.menu != Some(menu)).then_some(menu);
    }

    pub fn close_issue_menu(&mut self) {
        self.issues.menu = None;
    }

    /// The issue a row of the list stands for, beside the list.
    pub fn select_issue(&mut self, entry: &Entry) {
        let reference = Reference::of(entry);
        let id = id(&reference);
        let opened = self.issues.opened.entry(id.clone()).or_default();
        opened.reference = reference;
        opened.seed = Some(entry.clone());
        opened.url.clone_from(&entry.url);
        self.issues.selected = Some(id.clone());
        self.issues.menu = None;
        self.load_issue(&id, false);
    }

    /// Takes the issue beside the list away.
    pub fn close_issue(&mut self) {
        self.stop_writing();
        self.issues.selected = None;
        self.issues.menu = None;
    }

    /// Opens the issue a thread is linked to in the panel beside the thread.
    pub fn open_linked_issue(&mut self, link: &Link) {
        let reference = link.reference();
        let id = id(&reference);
        let opened = self.issues.opened.entry(id.clone()).or_default();
        opened.reference = reference;
        opened.url.clone_from(&link.url);
        self.open_surface(Surface::Issue {
            id: id.clone(),
            key: link.display_key.clone(),
        });
        self.load_issue(&id, false);
    }

    /// Reads an issue, and the threads it is linked to.
    pub fn load_issue(&mut self, id: &str, refresh: bool) {
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        if opened.loading && !refresh {
            return;
        }
        opened.asked += 1;
        let asked = opened.asked;
        opened.loading = true;
        let reference = opened.reference.clone();
        let of = id.to_owned();
        self.call(issues::detail(&reference, refresh), move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            if opened.asked != asked {
                return;
            }
            opened.loading = false;
            match answer
                .map_err(|refusal| issues::said(&refusal))
                .and_then(Detail::read)
            {
                Ok(detail) => {
                    opened.url.clone_from(&detail.entry.url);
                    opened.detail = Some(detail);
                    opened.error = None;
                }
                Err(error) => opened.error = Some(error),
            }
        });
        self.load_linked_threads(id);
    }

    fn load_linked_threads(&mut self, id: &str) {
        let Some(opened) = self.issues.opened.get(id) else {
            return;
        };
        let of = id.to_owned();
        let call = issues::linked_threads(&opened.reference);
        self.call(call, move |main, answer| {
            if let (Some(opened), Ok(answer)) = (main.issues.opened.get_mut(&of), answer) {
                opened.threads = Some(issues::read_linked_threads(&answer));
            }
        });
    }

    pub fn older_issue_comments(&mut self, id: &str) {
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        let Some(cursor) = opened.older_cursor().map(str::to_owned) else {
            return;
        };
        if opened.loading_older {
            return;
        }
        opened.loading_older = true;
        let call = issues::comments(&opened.reference, &cursor);
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.loading_older = false;
            let page = answer
                .ok()
                .and_then(|answer| serde_json::from_value::<CommentsPage>(answer).ok());
            match page {
                Some(mut page) => {
                    page.comments.append(&mut opened.older);
                    opened.older = page.comments;
                    opened.older_cursor = Some(page.next_cursor);
                }
                None => opened.problem = Some("Older comments could not be read".to_owned()),
            }
        });
    }

    /// Opens the field for a comment on an issue, with what was written there before.
    pub fn write_comment(&mut self, id: &str) {
        self.stop_writing();
        let draft = self.issues.drafts.get(id).map_or("", String::as_str);
        self.issues.comment = TextEdit::new(draft);
        self.issues.writing = Some(id.to_owned());
        self.issues.menu = None;
    }

    /// Puts the field away. What was written stays.
    pub fn stop_writing(&mut self) {
        if let Some(id) = self.issues.writing.take() {
            let text = self.issues.comment.text.to_string();
            self.issues.drafts.insert(id, text);
        }
    }

    /// Whether the comment goes to the customer, where the tracker keeps notes apart.
    pub fn set_comment_public(&mut self, id: &str, public: bool) {
        if public {
            self.issues.public.insert(id.to_owned());
        } else {
            self.issues.public.remove(id);
        }
    }

    pub fn post_comment(&mut self) {
        let Some(of) = self.issues.writing.clone() else {
            return;
        };
        let body = self.issues.comment.text.to_string().trim().to_owned();
        let public = self.issues.public.contains(&of);
        let Some(opened) = self.issues.opened.get_mut(&of) else {
            return;
        };
        let Some(detail) = &opened.detail else {
            return;
        };
        if body.is_empty() || opened.posting || detail.comment_blocked().is_some() {
            return;
        }
        let audience = detail.comment_audiences.then_some(public);
        opened.posting = true;
        opened.problem = None;
        let call = issues::comment(&opened.reference, &body, audience);
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.posting = false;
            match answer {
                Ok(_) => {
                    main.issues.drafts.remove(&of);
                    // The field may hold another issue's comment by now.
                    if main.issues.writing(&of) {
                        main.issues.writing = None;
                        main.issues.comment = TextEdit::default();
                    }
                    main.issue_changed(&of);
                }
                Err(refusal) => {
                    opened.problem = Some(format!(
                        "The comment could not be posted: {}",
                        issues::why(&refusal)
                    ));
                }
            }
        });
    }

    /// Closes, reopens or otherwise moves an issue to the state of this name.
    pub fn move_issue(&mut self, id: &str, state: &str) {
        self.issues.menu = None;
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        if opened.moving {
            return;
        }
        opened.moving = true;
        opened.problem = None;
        let call = issues::set_state(&opened.reference, state);
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.moving = false;
            match answer {
                Ok(_) => main.issue_changed(&of),
                Err(refusal) => {
                    opened.problem = Some(format!(
                        "The state could not be changed: {}",
                        issues::why(&refusal)
                    ));
                }
            }
        });
    }

    /// Something was written to an issue: it and the list are read again.
    fn issue_changed(&mut self, id: &str) {
        self.load_issue(id, true);
        if self.issues.listing.is_some() {
            self.load_issues(false);
        }
    }

    /// Links the shown issue to a thread, or takes the link away.
    pub fn link_issue(&mut self, id: &str, thread: &str, remove: bool) {
        self.issues.menu = None;
        let Some(opened) = self.issues.opened.get_mut(id) else {
            return;
        };
        let call = match (&opened.detail, remove) {
            (_, true) => issues::unlink(thread, &opened.reference),
            (Some(detail), false) => issues::link(thread, detail),
            (None, false) => return,
        };
        if opened.linking {
            return;
        }
        opened.linking = true;
        opened.problem = None;
        let of = id.to_owned();
        self.call(call, move |main, answer| {
            let Some(opened) = main.issues.opened.get_mut(&of) else {
                return;
            };
            opened.linking = false;
            match answer {
                Ok(_) => main.load_linked_threads(&of),
                Err(refusal) => {
                    let what = if remove { "unlink" } else { "link" };
                    opened.problem = Some(format!(
                        "Could not {what} the issue: {}",
                        issues::why(&refusal)
                    ));
                }
            }
        });
    }

    /// The issues the open thread is linked to.
    #[must_use]
    pub fn linked_issues(&self) -> &[Link] {
        self.thread_row().map_or(&[], |row| &row.issues)
    }

    /// The details card shows where each linked issue stands: what is not here yet is read.
    pub(super) fn load_linked_issues(&mut self) {
        let links: Vec<Link> = { self.linked_issues().iter() }
            .filter(|link| !self.issues.read_links.contains(&id(&link.reference())))
            .cloned()
            .collect();
        for link in links {
            let reference = link.reference();
            let id = id(&reference);
            self.issues.read_links.insert(id.clone());
            let opened = self.issues.opened.entry(id.clone()).or_default();
            opened.reference = reference;
            opened.url = link.url;
            self.load_issue(&id, false);
        }
    }
}

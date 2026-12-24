//! What the person has chosen of a pull request's conversation: which way round it is read, how
//! much of it is shown, the filter, and the comment a followed link points at. By page; nothing
//! here touches what is half written.

use std::collections::HashMap;

use talia_native_client::pull_talk::{Item, Talk};
use talia_native_client::pull_talk_order::{
    self as order, Arranged, Asked, FOLD_PAGE, Filter, PAGE,
};

use super::Main;
use super::notices::Notice;
use super::pull_code::Tab;

/// A followed link to a comment.
#[derive(Clone, Debug)]
pub struct Linked {
    pub anchor: String,
    /// Each follow is a new one: it is scrolled to again.
    pub count: u64,
}

#[derive(Clone, Debug, Default)]
struct View {
    oldest_first: bool,
    /// Pages of "Show more" asked for.
    more: usize,
    folded_more: usize,
    fold_open: bool,
    linked: Option<Linked>,
    /// The follow whose comment was opened: what the person closes after that stays closed.
    settled: u64,
}

#[derive(Default)]
pub struct State {
    pub(super) filter: Filter,
    views: HashMap<String, View>,
    /// The page whose filter menu is open.
    menu: Option<String>,
    follows: u64,
}

impl Main {
    fn talk_view(&self) -> View {
        let views = &self.pull_talk.list.views;
        self.pull_key()
            .and_then(|key| views.get(&key).cloned())
            .unwrap_or_default()
    }

    fn change_talk_view(&mut self, page: &str, change: impl FnOnce(&mut View)) {
        change(
            self.pull_talk
                .list
                .views
                .entry(page.to_owned())
                .or_default(),
        );
    }

    #[must_use]
    pub fn pull_talk_filter(&self) -> Filter {
        self.pull_talk.list.filter
    }

    #[must_use]
    pub fn pull_talk_newest_first(&self) -> bool {
        !self.talk_view().oldest_first
    }

    /// Whether more than the first ten were asked for.
    #[must_use]
    pub fn pull_talk_extended(&self) -> bool {
        self.talk_view().more > 0
    }

    #[must_use]
    pub fn pull_talk_fold_open(&self) -> bool {
        self.talk_view().fold_open
    }

    #[must_use]
    pub fn pull_talk_linked(&self) -> Option<Linked> {
        self.talk_view().linked
    }

    /// The comments whose field is open: a reply's thread, and one being rewritten.
    fn pull_talk_held(&self, talk: &Talk) -> Vec<String> {
        let replying = self.pull_replying();
        let thread = talk.items.iter().find_map(|item| match item {
            Item::Thread(one) if Some(one.id.as_str()) == replying => Some(one),
            _ => None,
        });
        let mut held: Vec<String> = thread
            .into_iter()
            .flat_map(|one| one.comments.iter().map(|one| one.id.clone()))
            .collect();
        held.extend(self.pull_rewriting().map(|(id, _)| id.to_owned()));
        held
    }

    /// What of the conversation is shown now, and in which order.
    #[must_use]
    pub fn pull_talk_arranged(&self, talk: &Talk) -> Arranged {
        let view = self.talk_view();
        let linked = view
            .linked
            .as_ref()
            .map(|linked| order::resolve_anchor(talk, &linked.anchor));
        let held = self.pull_talk_held(talk);
        order::arrange(
            talk,
            &Asked {
                filter: self.pull_talk.list.filter,
                newest_first: !view.oldest_first,
                shown: PAGE * (view.more + 1),
                folded: FOLD_PAGE * (view.folded_more + 1),
                linked: linked.as_deref(),
                held: &held,
            },
        )
    }

    pub fn toggle_pull_talk_order(&mut self, page: &str) {
        self.change_talk_view(page, |view| view.oldest_first = !view.oldest_first);
    }

    pub fn more_pull_talk(&mut self, page: &str) {
        self.change_talk_view(page, |view| view.more += 1);
    }

    pub fn fewer_pull_talk(&mut self, page: &str) {
        self.change_talk_view(page, |view| view.more = 0);
    }

    pub fn more_pull_folded(&mut self, page: &str) {
        self.change_talk_view(page, |view| view.folded_more += 1);
    }

    pub fn set_pull_talk_fold(&mut self, page: &str, open: bool) {
        self.change_talk_view(page, |view| view.fold_open = open);
    }

    /// Whether the filter's list is open over this page.
    #[must_use]
    pub fn pull_talk_menu(&self) -> bool {
        self.pull_talk.list.menu.is_some() && self.pull_talk.list.menu == self.pull_key()
    }

    pub fn toggle_pull_talk_menu(&mut self) {
        let open = !self.pull_talk_menu();
        self.pull_talk.list.menu = self.pull_key().filter(|_| open);
    }

    pub fn close_pull_talk_menu(&mut self) {
        self.pull_talk.list.menu = None;
    }

    /// The filter is one for every pull request, and is kept for the next run.
    pub fn set_pull_talk_filter(&mut self, filter: Filter) {
        self.pull_talk.list.filter = filter;
        let kept = self.pull_talk.store.as_ref();
        if let Some(Err(error)) = kept.map(|store| store.keep_pull_comment_filter(filter)) {
            self.notify(Notice::error("The filter could not be saved").text(error.to_string()));
        }
    }

    /// Whether the link points at a comment of the pull request shown. Then the Summary shows it,
    /// and one that was not read yet is asked for from the host.
    pub fn reveal_pull_comment(&mut self, url: &str) -> bool {
        let Some(key) = self.pull_key() else {
            return false;
        };
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        let of_this = detail.is_some_and(|detail| {
            let rest = url.strip_prefix(detail.url.as_str());
            rest.is_some_and(|rest| rest.starts_with(['/', '?', '#']))
        });
        let Some(anchor) = order::comment_anchor(url).filter(|_| of_this) else {
            return false;
        };
        self.choose_pull_tab(Tab::Summary);
        self.pull_talk.list.follows += 1;
        let count = self.pull_talk.list.follows;
        self.change_talk_view(&key, |view| view.linked = Some(Linked { anchor, count }));
        if !self.settle_pull_link(&key) {
            self.refresh_pull();
        }
        true
    }

    /// Opens what hides the linked comment, once it is among what was read. True where it is.
    pub(crate) fn settle_pull_link(&mut self, page: &str) -> bool {
        // Of the page that is shown: the order is of it.
        if self.pull_key().as_deref() != Some(page) {
            return true;
        }
        let view = self.talk_view();
        let Some(linked) = view.linked.filter(|linked| linked.count != view.settled) else {
            return true;
        };
        let Some(talk) = self.pull_page().and_then(|page| page.talk.as_ref()) else {
            return false;
        };
        let anchor = order::resolve_anchor(talk, &linked.anchor);
        let found = talk.items.iter().position(|item| {
            order::comments(item)
                .iter()
                .any(|one| order::anchor_matches(&anchor, one.url.as_deref()))
        });
        let Some(index) = found else {
            return false;
        };
        let folded = self
            .pull_talk_arranged(talk)
            .fold
            .is_some_and(|fold| fold.shown.contains(&index));
        let resolved = match &talk.items[index] {
            Item::Thread(one) if one.resolved => Some(one.id.clone()),
            _ => None,
        };
        // The comment itself is shown opened and whole: a review is one line until then, and a
        // long one shows its start.
        let named = order::comments(&talk.items[index])
            .iter()
            .enumerate()
            .find(|(_, one)| order::anchor_matches(&anchor, one.url.as_deref()));
        let mut opened: Vec<String> = resolved.into_iter().collect();
        if let Some((at, one)) = named {
            let key = match &talk.items[index] {
                Item::Comment(_) if one.id.is_empty() => index.to_string(),
                Item::Comment(_) => one.id.clone(),
                Item::Thread(thread) => format!("{}:{at}", thread.id),
            };
            if one.kind == "review" {
                opened.push(format!("open:{key}"));
            }
            opened.push(format!("full:{key}"));
        }
        self.change_talk_view(page, |view| view.settled = linked.count);
        if folded {
            self.set_pull_talk_fold(page, true);
        }
        for one in opened {
            if !self.pull_unfolded(&one) {
                self.toggle_pull_unfolded(&one);
            }
        }
        true
    }
}

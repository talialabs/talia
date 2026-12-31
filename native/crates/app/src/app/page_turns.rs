//! Another page stands at once in its pane. Rune fades by itself what a press puts in and takes
//! out, so that two conversations would lie over each other for a third of a second. What shows
//! another page than when the window was drawn last is seen here, whichever way led to it.
//!
//! One that still loads has nothing to show: the page before it goes on fading, and what comes
//! then lands at once (`Main::show`). Without that the pane would be blank in between.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash};

use rune::{El, Transition, el};

use super::Main;
use super::beside::Shown;
use super::tabs::PaneColumn;

/// Which page it is, whatever is in it.
type Page = u64;

#[derive(Default)]
pub(crate) struct PageTurns {
    /// The pages by their panes, when the window was drawn last.
    drawn: RefCell<BTreeMap<String, Page>>,
    /// The tabs beside conversations that were drawn once: what they show is there.
    seen: RefCell<HashSet<Page>>,
    /// The panes that show another page in this drawing.
    turned: RefCell<HashSet<String>>,
    /// All of them do or stay, and none comes or goes beside another.
    whole: Cell<bool>,
    settings: Cell<Option<Page>>,
}

fn page(of: impl Hash) -> Page {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(of)
}

impl PageTurns {
    /// The window is drawn with these panes.
    pub(crate) fn drawing(&self, columns: &[PaneColumn<Shown<'_>>]) {
        let mut now = BTreeMap::new();
        let mut waits = false;
        let mut turned = HashSet::new();
        let before = self.drawn.borrow();
        for (shown, _) in columns.iter().flat_map(|column| &column.panes) {
            let (place, page, stands) = match shown {
                Shown::Open(server, main, id) => {
                    let look = |main: &Main| {
                        let (page, stands) = self.page_of(server, main);
                        (main.place().to_owned(), page, stands)
                    };
                    let Some(found) = main.with_pane(*id, look) else {
                        continue;
                    };
                    found
                }
                Shown::Closed(server, place, tab) => {
                    (place.clone(), page(("closed", server, tab)), true)
                }
            };
            if before.get(&place) != Some(&page) {
                if stands {
                    turned.insert(place.clone());
                } else {
                    waits = true;
                }
            }
            now.insert(place, page);
        }
        let same = before.keys().eq(now.keys());
        let others = !before.is_empty() && !before.keys().any(|place| now.contains_key(place));
        drop(before);
        self.whole
            .set((same || others) && !turned.is_empty() && !waits);
        self.turned.replace(turned);
        self.drawn.replace(now);
    }

    /// What the pane shows, and whether that is there already.
    fn page_of(&self, server: &str, main: &Main) -> (Page, bool) {
        if let Some(held) = main.held() {
            let page = page((server, &held.thread, held.surface.id()));
            return (page, !self.seen.borrow_mut().insert(page));
        }
        if let Some(tab) = main.tab_page() {
            let page = page((server, tab.title()));
            return (page, !self.seen.borrow_mut().insert(page));
        }
        if main.on_new_tab() {
            return (page((server, "new tab")), true);
        }
        let stands = main.thread_id().is_none()
            || main.new_draft().is_some()
            || (main.thread().is_some() || !main.rows.is_empty()) && !main.is_veiled();
        (page((server, "thread", main.thread_id())), stands)
    }

    /// What is in the pane at `place`: all of it changes at once with its page.
    pub(crate) fn pane(&self, place: &str, inside: El) -> El {
        if self.turned.borrow().contains(place) {
            inside.instant_changes()
        } else {
            inside
        }
    }

    /// The same for what belongs to all panes. One that comes beside another still slides.
    pub(crate) fn panes(&self, part: El) -> El {
        if self.whole.get() {
            part.instant_changes()
        } else {
            part
        }
    }

    /// The settings, whose pages take each other's place at once too.
    pub(crate) fn settings(&self, main: &Main, drawn: Option<[El; 2]>) -> Option<[El; 2]> {
        let now = { main.settings_page() }.map(|shown| page((shown.name(), main.settings_about())));
        let turned = self.settings.replace(now) != now;
        let drawn = in_their_place(drawn);
        if turned {
            drawn.map(|parts| parts.map(El::instant_changes))
        } else {
            drawn
        }
    }

    /// The column with a thread's details, which comes and goes with its thread at once, and in the
    /// way it has when somebody opens or closes it.
    pub(crate) fn details(&self, key: &'static str, card: Option<El>) -> Option<El> {
        if !self.whole.get() {
            return card;
        }
        // Without one its place is drawn once more, empty: what is gone would fade by itself.
        let card = card.unwrap_or_else(|| el().w(0.0).key(key));
        Some(card.transition(Transition::none()).instant_changes())
    }
}

/// The settings and the usage stand in the place of the panes: they come and go at once.
pub(crate) fn in_their_place(drawn: Option<[El; 2]>) -> Option<[El; 2]> {
    let at_once = |part: El| part.transition(Transition::none()).mount_whole();
    drawn.map(|parts| parts.map(at_once))
}

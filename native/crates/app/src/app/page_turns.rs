//! Another page stands at once in its pane. Rune fades by itself what a press puts in and takes
//! out, so that two conversations would lie over each other for a third of a second. What shows
//! another page than the window has is seen here, whichever way led to it.
//!
//! What the window has is what Rune put there last, not what was drawn last: for one press it may
//! draw several times and keep only the last drawing (when the keyboard moves into the message
//! field, or a size that was read is another one). [`PageTurns::applied`] hears which one it was.
//!
//! One that still loads has nothing to show: the page before it goes on fading, and what comes
//! then lands at once (`Main::show`). Without that the pane would be blank in between. A tab that
//! says itself that it loads is not blank.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher, Hash};
use std::rc::Rc;

use rune::{Anim, El, Transition, Tx, el};
use talia_native_client::tabs::{Layout, Pane, Tab};

use super::beside::Shown;
use super::pages::Page as Kind;
use super::right::Surface;
use super::tabs::PaneColumn;
use super::{App, Main};

/// Which page it is, whatever is in it.
type Page = u64;

/// What the window has, or has in this drawing.
#[derive(Clone, Default, Hash)]
struct Drawn {
    /// The pages by their panes.
    panes: BTreeMap<String, Page>,
    /// Where they stand, from the left.
    stand: Vec<Column>,
    /// The open tabs beside conversations that were shown once: what they show is there.
    seen: BTreeSet<Page>,
    /// The page of the settings, or the usage, that stands in the place of the panes.
    cover: Option<Page>,
}

/// A column of panes. The shares are kept as their bits, which can be compared and hashed.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Column {
    key: String,
    width: u32,
    /// From above, each with its share of the height.
    panes: Vec<(String, u32)>,
}

#[derive(Default)]
pub(crate) struct PageTurns {
    /// What is on the window.
    last: Rc<RefCell<Drawn>>,
    now: RefCell<Drawn>,
    /// The panes whose page changes at once in this drawing.
    turned: RefCell<HashSet<String>>,
    /// All of them do or stay, or one comes or goes beside another and is not to slide.
    whole: Cell<bool>,
    /// What covers the panes comes, goes or changes its page at once.
    cover: Cell<bool>,
}

fn page(of: impl Hash) -> Page {
    BuildHasherDefault::<DefaultHasher>::default().hash_one(of)
}

fn of_tab(tab: &Tab) -> Page {
    page((&tab.id, tab.content.key()))
}

impl PageTurns {
    /// The window is drawn with these panes.
    pub(crate) fn drawing(&self, app: &App, front: &Main, columns: &[PaneColumn<Shown<'_>>]) {
        let last = self.last.borrow();
        let mut now = Drawn {
            cover: cover(app, front),
            ..Drawn::default()
        };
        // One that was closed is read again when it is opened again.
        let open = front.layout().into_iter().flat_map(Layout::tabs);
        now.seen
            .extend(open.map(of_tab).filter(|tab| last.seen.contains(tab)));
        // Nobody sees the page before under the settings: it is not to come through them as they go.
        let covered = last.cover.is_some() || now.cover.is_some();
        let (mut waits, mut kept_waits, mut talk_waits) = (false, false, false);
        let mut row_waits = false;
        let (mut turned, mut kept_turned) = (HashSet::new(), HashSet::new());
        for column in columns {
            let mut stand = Column {
                key: column.key.clone(),
                width: column.width.to_bits(),
                panes: Vec::new(),
            };
            for (shown, height) in &column.panes {
                let (place, page, has) = match shown {
                    Shown::Open(server, main, id) => {
                        let look = |main: &Main| {
                            let (page, has) = page_of(server, main, &last.seen, &mut now.seen);
                            (main.place().to_owned(), page, has)
                        };
                        let Some(found) = main.with_pane(*id, look) else {
                            continue;
                        };
                        found
                    }
                    Shown::Closed(server, place, tab) => {
                        let page = page(("closed", server, tab));
                        (place.clone(), page, Has::Something)
                    }
                };
                if last.panes.get(&place) != Some(&page) {
                    let stands = matches!(has, Has::Something | Has::Words);
                    let kept = last.panes.contains_key(&place);
                    waits |= !stands;
                    // Who chose a time for a pane sees it come, whatever it says first.
                    row_waits |= !stands || has == Has::Words && !front.panels_stand();
                    kept_waits |= !stands && kept;
                    talk_waits |= has == Has::NoConversation;
                    if stands || covered {
                        turned.insert(place.clone());
                        if kept {
                            kept_turned.insert(place.clone());
                        }
                    }
                }
                stand.panes.push((place.clone(), height.to_bits()));
                now.panes.insert(place, page);
            }
            now.stand.push(stand);
        }
        let (was, is) = (&last.panes, &now.panes);
        let same = was.keys().eq(is.keys());
        let others = !was.is_empty() && !was.keys().any(|place| is.contains_key(place));
        let whole = covered || (same || others) && !row_waits;
        // A conversation that loads in a new pane leaves nothing blank that was there, unless another
        // pane made room for it: one that fills the window, or the only one in a narrow window. It
        // goes, or stays beside it with a page of the other thread. Its old page then goes on fading.
        let went = was.keys().any(|place| !is.contains_key(place));
        let makes_room = talk_waits && !kept_waits && (went || !kept_turned.is_empty());
        if makes_room && !covered {
            turned.retain(|place| !kept_turned.contains(place));
        }
        let blank = kept_waits || makes_room;
        // One that opens, closes, moves or gets another size: all of them stand in the next picture
        // as they are to stand.
        let stands = front.panels_stand() && last.stand != now.stand && !blank;
        self.whole.set(whole && !turned.is_empty() || stands);
        // Over a thread that still loads they fade, as a page before it would.
        let leaves_blank = now.cover.is_none() && waits;
        self.cover.set(last.cover != now.cover && !leaves_blank);
        self.turned.replace(turned);
        drop(last);
        self.now.replace(now);
    }

    /// It is new in the window with every drawing that has other pages, and Rune tells it only of
    /// the one that it keeps.
    fn applied(&self) -> El {
        let now = self.now.borrow().clone();
        let last = Rc::clone(&self.last);
        el().key(format!("pages-{:x}", page(&now)))
            .absolute(0.0, 0.0)
            .transition(Transition::none())
            .on_mount_any(move |tx: &mut Tx| {
                last.replace(now.clone());
                tx.live_only();
            })
    }

    /// What is in the pane at `place`: all of it changes at once with its page.
    pub(crate) fn pane(&self, place: &str, inside: El) -> El {
        at_once(self.turned.borrow().contains(place), inside)
    }

    /// The same for what belongs to all panes. One that comes, goes, moves or gets another size
    /// slides only where "Panel animations" says so.
    pub(crate) fn panes(&self, part: El) -> El {
        at_once(self.whole.get(), part)
    }

    /// The place of the settings and the usage, which is there without them too: what it gains and
    /// loses can land at once only while it stays. Empty it has no size, from the first drawing on.
    pub(crate) fn covers(&self, shown: Option<[El; 2]>) -> El {
        let place = el().key("covers").absolute(0.0, 0.0);
        let place = match shown {
            Some(shown) => place.w_full().h_full().children(shown),
            None => place.size(0.0, 0.0),
        };
        let place = place.frame_motion(Anim::INSTANT).child(self.applied());
        at_once(self.cover.get(), place)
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

fn at_once(is: bool, part: El) -> El {
    if is { part.instant_changes() } else { part }
}

/// What a page has to show in its first picture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Has {
    /// All of it.
    Something,
    /// Its own words that it loads.
    Words,
    /// Maybe nothing yet.
    Unknown,
    /// Nothing, and it is a conversation.
    NoConversation,
}

/// What the pane shows, and what is there of it already.
fn page_of(
    server: &str,
    main: &Main,
    before: &BTreeSet<Page>,
    seen: &mut BTreeSet<Page>,
) -> (Page, Has) {
    let held = main.held();
    if held.is_some() || main.tab_page().is_some() {
        let Some(tab) = main.tab_pane().and_then(Pane::shown).map(of_tab) else {
            return (page((server, "tab")), Has::Unknown);
        };
        seen.insert(tab);
        let has = match held.map(|held| &held.surface) {
            _ if before.contains(&tab) => Has::Something,
            Some(surface) if says_that_it_loads(surface) => Has::Words,
            Some(Surface::Side(_)) => Has::NoConversation,
            _ => Has::Unknown,
        };
        return (page((server, tab)), has);
    }
    if main.on_new_tab() {
        return (page((server, "new tab")), Has::Something);
    }
    let stands = main.thread_id().is_none()
        || main.new_draft().is_some()
        || (main.thread().is_some() || !main.rows.is_empty()) && !main.is_veiled();
    let has = if stands {
        Has::Something
    } else {
        Has::NoConversation
    };
    (page((server, "thread", main.thread_id())), has)
}

/// "Loading changes..." and the like, in the place of what is still to come.
fn says_that_it_loads(surface: &Surface) -> bool {
    match surface {
        Surface::Diff
        | Surface::File(_)
        | Surface::Files
        | Surface::Attachment { .. }
        | Surface::PullRequest { .. }
        | Surface::Browser(_)
        | Surface::Device(_)
        | Surface::Linked { .. } => true,
        Surface::Side(_)
        | Surface::Terminal(_)
        | Surface::Issue { .. }
        | Surface::PullRequests
        | Surface::Subagents => false,
    }
}

fn cover(app: &App, main: &Main) -> Option<Page> {
    if let Some(shown) = main.settings_page() {
        let about = main.settings_about();
        // One provider stands in the place of the list of them.
        let subject = about.map_or(Some(main), |about| app.screen_of(about));
        let provider = subject.and_then(Main::shown_provider);
        return Some(page((shown.name(), about, provider)));
    }
    (main.page() == Some(Kind::Usage)).then(|| page("usage"))
}

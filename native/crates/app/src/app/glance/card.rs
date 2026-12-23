//! The hover card of a row and of its badges: what the pointer rests on, and when the card comes
//! and goes (the web app's shared tooltip). One card for the whole list, kept by the screen that is
//! shown, whichever server the row is of.

use std::sync::Arc;

use rune::WakeKey;
use talia_native_client::issues::{self, IssueState};
use talia_native_client::time::Millis;

use crate::app::right::Surface;
use crate::app::{App, Main};

pub const WAKE: WakeKey = WakeKey::new(163);

/// `OPEN_DELAY_MS`, `REOPEN_WINDOW_MS` and `CLOSE_GRACE_MS` of the shared tooltip.
const OPEN_AFTER: Millis = 600;
/// The `delay` of a subagent's row in the details card.
const AGENT_OPEN_AFTER: Millis = 200;
const REOPEN_WITHIN: Millis = 400;
const CLOSE_AFTER: Millis = 100;

/// What of a row the pointer rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Row,
    Pulls,
    Issues,
    /// A subagent's row in the details card, keyed by its thread's pane and its row.
    Agent,
}

impl Part {
    /// The name of the element the card of it hangs on.
    #[must_use]
    pub fn anchor(self, server: &str, thread: &str) -> String {
        let part = match self {
            Self::Row => "row",
            Self::Pulls => "pulls",
            Self::Issues => "issues",
            Self::Agent => "agent",
        };
        format!("thread-anchor:{part}:{server}:{thread}")
    }
}

#[derive(Default)]
pub(super) struct Card {
    /// The row under the pointer, or under its card: its server and its thread.
    row: Option<(Arc<str>, String)>,
    /// The badge of that row under the pointer, which has a card of its own.
    badge: Option<Part>,
    /// What the open card shows.
    part: Option<Part>,
    /// When it opens, or closes where it is open.
    due: Option<Millis>,
    closed: Option<Millis>,
    /// Whether the pointer is on the row, and on the card. Which of the two is told first where
    /// it goes from one to the other is not promised, so the wait's end looks at both.
    over_row: bool,
    over_card: bool,
}

impl Card {
    fn is_row(&self, server: &str, thread: &str) -> bool {
        { self.row.as_ref() }.is_some_and(|(of, id)| &**of == server && id == thread)
    }

    /// The pointer is on a part of the row: its card is to be up.
    fn aim(&mut self, now: Millis) -> Option<Millis> {
        let want = self.badge.unwrap_or(Part::Row);
        let recent = self.closed.is_some_and(|at| now - at < REOPEN_WITHIN);
        if self.part.is_some() || recent {
            self.part = Some(want);
            self.due = None;
        } else if self.due.is_none() {
            let wait = match want {
                Part::Agent => AGENT_OPEN_AFTER,
                _ => OPEN_AFTER,
            };
            self.due = Some(now + wait);
        }
        self.due
    }

    fn close(&mut self, now: Millis) {
        if self.part.take().is_some() {
            self.closed = Some(now);
        }
        self.row = None;
        self.badge = None;
        self.due = None;
        self.over_row = false;
        self.over_card = false;
    }
}

impl Main {
    /// The row, the part of it and the server whose card is up.
    #[must_use]
    pub fn thread_card(&self) -> Option<(&Arc<str>, &str, Part)> {
        let card = &self.glance.card;
        let (server, thread) = card.row.as_ref()?;
        Some((server, thread.as_str(), card.part?))
    }

    /// The pointer came onto a row or left it. Returns when to look again.
    pub fn point_row(
        &mut self,
        server: &Arc<str>,
        thread: &str,
        on: bool,
        now: Millis,
    ) -> Option<Millis> {
        let card = &mut self.glance.card;
        if on {
            if !card.is_row(server, thread) {
                // Sliding from an open card to another row's takes no wait.
                if card.part.is_some() {
                    card.closed = Some(now);
                    card.part = None;
                }
                card.row = Some((Arc::clone(server), thread.to_owned()));
                card.badge = None;
                card.due = None;
                card.over_card = false;
            } else if card.part.is_some() {
                card.due = None;
            }
            card.over_row = true;
            return card.aim(now);
        }
        if !card.is_row(server, thread) {
            return None;
        }
        card.over_row = false;
        if card.part.is_some() {
            card.due = Some(now + CLOSE_AFTER);
        } else {
            card.row = None;
            card.badge = None;
            card.due = None;
        }
        card.due
    }

    /// The pointer came onto a badge of a row or left it for the rest of the row.
    pub fn point_badge(
        &mut self,
        server: &Arc<str>,
        thread: &str,
        part: Part,
        on: bool,
        now: Millis,
    ) -> Option<Millis> {
        let card = &mut self.glance.card;
        if on {
            if !card.is_row(server, thread) {
                card.row = Some((Arc::clone(server), thread.to_owned()));
                card.due = None;
            }
            card.badge = Some(part);
            return card.aim(now);
        }
        if card.badge != Some(part) || !card.is_row(server, thread) {
            return None;
        }
        card.badge = None;
        // The badge's card stays for the wait, so that the pointer can go into it.
        if card.part.is_some() {
            card.due = Some(now + CLOSE_AFTER);
        }
        card.due
    }

    /// The pointer came onto a subagent's row of the details card, or left it. `of` is the thread
    /// whose card that is.
    pub fn point_agent(
        &mut self,
        of: &Arc<str>,
        row: &str,
        on: bool,
        now: Millis,
    ) -> Option<Millis> {
        if on {
            let due = self.point_badge(of, row, Part::Agent, true, now);
            self.glance.card.over_row = true;
            return due;
        }
        self.point_row(of, row, false, now)
    }

    /// The pointer came into the open card, which stays, or left it.
    pub fn point_thread_card(&mut self, on: bool, now: Millis) -> Option<Millis> {
        let card = &mut self.glance.card;
        card.part?;
        card.over_card = on;
        card.due = (!on).then_some(now + CLOSE_AFTER);
        card.due
    }

    pub fn close_thread_card(&mut self, now: Millis) {
        self.glance.card.close(now);
    }

    /// It goes as if none had been up.
    pub(in crate::app) fn drop_thread_card(&mut self) {
        self.glance.card = Card::default();
    }

    /// Opens or closes the card whose wait is over. Returns whether it did, and when to look again.
    pub fn thread_card_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let card = &mut self.glance.card;
        match card.due {
            Some(due) if due > now => (false, Some(due)),
            Some(_) if card.part.is_some() => {
                card.due = None;
                if card.over_card {
                    (false, None)
                } else if card.over_row {
                    let want = card.badge.unwrap_or(Part::Row);
                    (card.part.replace(want) != Some(want), None)
                } else {
                    card.close(now);
                    (true, None)
                }
            }
            Some(_) => {
                card.part = Some(card.badge.unwrap_or(Part::Row));
                card.due = None;
                (true, None)
            }
            None => (false, None),
        }
    }

    /// A press on a pull request of a row's card: the thread, with its page beside it.
    pub fn open_card_pull(&mut self, thread: &str, host: &str, repository: &str, number: u64) {
        if self.view.shell.thread(thread).is_none() {
            return;
        }
        self.open_thread(thread);
        let surface = Surface::PullRequest {
            project: None,
            host: Some(host.to_owned()).filter(|host| !host.is_empty()),
            repository: repository.to_owned(),
            number,
        };
        self.open_surface_of(thread, &surface, None);
    }

    /// A press on "more in Linked items" of a row's card.
    pub fn open_card_list(&mut self, thread: &str) {
        self.open_row_issue(thread);
    }
}

impl Main {
    /// Where an issue of a row stands, once somebody has said.
    #[must_use]
    pub fn row_issue_state(&self, link: &issues::Link) -> Option<&IssueState> {
        self.glance.issues.get(&super::issue_key(link))?.as_ref()
    }

    /// A press on an issue of a row's card: the thread, with the issue beside it.
    pub fn open_card_issue(&mut self, thread: &str, link: &issues::Link) {
        if self.view.shell.thread(thread).is_none() {
            return;
        }
        self.open_thread(thread);
        self.open_linked_issue(link);
    }
}

impl App {
    /// A press or a drag on a row puts its card away.
    pub(crate) fn close_thread_card(&mut self) {
        let now = self.time();
        if let Some(main) = self.main_mut() {
            main.close_thread_card(now);
        }
    }
}

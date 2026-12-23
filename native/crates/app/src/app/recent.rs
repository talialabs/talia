//! The switcher of recent threads (`components/recentThreads/RecentThreadSwitcher.tsx`): with
//! Ctrl held, the key of `thread.recent.next` or `thread.recent.previous` opens a list after a
//! moment, more presses go down it, and letting Ctrl go opens the highlighted thread. Without
//! Ctrl the key switches at once.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Key, KeyEvent, Mods, Tx, WakeKey};
use talia_native_client::palette::recent_use;
use talia_native_client::recent_threads::{self, Event, Switcher};
use talia_native_client::shell::ThreadRow;
use talia_native_client::shell::across::merged;
use talia_native_client::time::Millis;

use super::{App, Main, Screen};
use crate::{composer, recent_view};

pub(crate) const WAKE: WakeKey = WakeKey::new(97);
/// How long Ctrl is held before the list is drawn (`SHOW_DELAY_MS`).
const SHOW_DELAY: Millis = 200;

/// A thread of a server.
pub(crate) type Stop = (Arc<str>, String);

#[derive(Default)]
pub struct Recent {
    /// The threads that were on screen, the newest first (`recentThreadVisitsStore`).
    visits: Vec<Stop>,
    open: Option<Open>,
}

struct Open {
    switcher: Switcher<Stop>,
    show_at: Millis,
}

impl Recent {
    pub(crate) fn drop_list(&mut self) {
        self.open = None;
    }

    /// The list, while it is drawn.
    pub(crate) fn drawn(&self) -> Option<&Switcher<Stop>> {
        let switcher = self.open.as_ref().map(|open| &open.switcher);
        switcher.filter(|switcher| switcher.shown)
    }
}

/// Off macOS Rune reports Control as `cmd` too.
fn ctrl(mods: Mods) -> bool {
    mods.ctrl || !cfg!(target_os = "macos") && mods.cmd
}

impl App {
    /// The thread on screen: not a draft, and not under a page or the settings.
    pub(crate) fn thread_on_screen(&self) -> Option<Stop> {
        let Screen::Main(main) = &self.screen else {
            return None;
        };
        if main.page().is_some() || main.settings_page().is_some() {
            return None;
        }
        let id = main.thread_id()?;
        main.view.shell.thread(id)?;
        Some((Arc::from(self.shown_server()), id.to_owned()))
    }

    pub(crate) fn note_visit(&mut self) {
        let Some(stop) = self.thread_on_screen() else {
            return;
        };
        if self.recent.visits.first() != Some(&stop) {
            self.recent.visits.retain(|one| *one != stop);
            self.recent.visits.insert(0, stop);
        }
    }

    /// The threads that can be switched to, of every server, without the copy a thread left
    /// behind when it moved.
    pub(crate) fn openable<'a>(&'a self, main: &'a Main) -> HashMap<Stop, &'a Arc<ThreadRow>> {
        let lists = self
            .every_screen(main)
            .map(|(server, main)| (server, &main.view.shell.threads[..]));
        merged(lists, |_, row| row.listed)
            .into_iter()
            .map(|it| ((Arc::from(it.server), it.row.id.clone()), it.row))
            .collect()
    }

    /// `thread.recent.next`, or with `back` `thread.recent.previous`, while the list is closed.
    pub(crate) fn recent_threads(&mut self, back: bool, event: &KeyEvent, tx: &mut Tx) {
        let Some(switcher) = self.new_switcher(back) else {
            return;
        };
        // Only Ctrl is held for the list; any other binding switches at once.
        if ctrl(event.mods) {
            let show_at = self.time() + SHOW_DELAY;
            self.recent.open = Some(Open { switcher, show_at });
            tx.wake_at_unix_key(WAKE, show_at);
        } else {
            let (_, to) = switcher.update(Event::Commit);
            self.switch_to(to, tx);
        }
    }

    /// The list as a scene's picture has it, drawn from the start.
    pub(crate) fn draw_recent_threads(&mut self) {
        let switcher = self.new_switcher(false);
        self.recent.open = switcher.map(|mut switcher| {
            switcher.shown = true;
            Open {
                switcher,
                show_at: 0,
            }
        });
    }

    fn new_switcher(&mut self, back: bool) -> Option<Switcher<Stop>> {
        self.note_visit();
        let Screen::Main(main) = &self.screen else {
            return None;
        };
        let all = self.openable(main);
        let visible: HashSet<Stop> = all.keys().cloned().collect();
        let (order, own) = recent_threads::list(&self.recent.visits, &visible, || {
            let mut fill: Vec<(Stop, f64)> = { all.iter() }
                .map(|(stop, row)| (stop.clone(), recent_use(row)))
                .collect();
            fill.sort_by(|a, b| a.0.cmp(&b.0));
            fill
        });
        let covered = order.first() != self.thread_on_screen().as_ref();
        recent_threads::open(order, back, covered, own)
    }

    pub(crate) fn switcher_open(&self) -> bool {
        self.recent.open.is_some()
    }

    /// A key pressed while the list is open: all of them are the list's.
    pub(crate) fn recent_key(&mut self, event: &KeyEvent, tx: &mut Tx) {
        let command = self
            .main_mut()
            .and_then(|main| main.shortcut(event, tx))
            .filter(|command| command.starts_with("thread.recent."));
        let key = match event.key {
            Key::Escape => "Escape",
            Key::Tab => "Tab",
            Key::Enter => "Enter",
            _ => "",
        };
        let shift = event.mods.shift;
        let said = recent_threads::key_event(key, ctrl(event.mods), shift, command.as_deref());
        if let Some(said) = said {
            self.recent_event(said, tx);
        }
    }

    pub(crate) fn recent_event(&mut self, event: Event, tx: &mut Tx) {
        let Some(Open { switcher, show_at }) = self.recent.open.take() else {
            return;
        };
        let (switcher, to) = switcher.update(event);
        if let Some(switcher) = &switcher {
            let lit = &switcher.order[switcher.highlight];
            tx.scroll_into_view(recent_view::row_key(lit));
        }
        self.recent.open = switcher.map(|switcher| Open { switcher, show_at });
        self.switch_to(to, tx);
    }

    /// Ctrl was let go.
    pub(crate) fn recent_modifiers(&mut self, mods: Mods, tx: &mut Tx) {
        if self.recent.open.is_some() && !ctrl(mods) {
            self.recent_event(Event::Commit, tx);
        }
    }

    /// Draws the list once Ctrl has been held for a moment.
    pub(crate) fn recent_tick(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let Some(open) = &self.recent.open else {
            return false;
        };
        if open.switcher.shown {
            return false;
        }
        if now < open.show_at {
            tx.wake_at_unix_key(WAKE, open.show_at);
            return false;
        }
        self.recent_event(Event::Show, tx);
        true
    }

    fn switch_to(&mut self, to: Option<Stop>, tx: &mut Tx) {
        let Some(stop) = to else {
            return;
        };
        // It may have been archived or deleted while the list was open.
        let Screen::Main(main) = &self.screen else {
            return;
        };
        if !self.openable(main).contains_key(&stop) {
            return;
        }
        let (server, thread) = stop;
        self.open_there(&server, tx, |main| {
            if main.settings_page().is_some() {
                main.close_settings();
            }
            main.open_thread(&thread);
        });
        composer::focus_shown(self, tx);
        self.note_visit();
    }
}

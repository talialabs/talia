//! The switcher of recent threads, the part of it that is no window: which threads it lists and
//! what a key does to the list (`recentThreadVisits.logic.ts`, `recentThreadSwitcher.logic.ts`).

use std::collections::HashSet;
use std::hash::Hash;

/// What the list is filled up to. Visits are never cut.
pub const LIMIT: usize = 10;

/// The visits that can still be opened, the newest first, topped up with the threads used last;
/// and how many of them are visits.
pub fn list<K: Clone + Eq + Hash>(
    visits: &[K],
    visible: &HashSet<K>,
    fill: impl FnOnce() -> Vec<(K, f64)>,
) -> (Vec<K>, usize) {
    let mut keys: Vec<K> = (visits.iter().filter(|key| visible.contains(*key)))
        .cloned()
        .collect();
    let own = keys.len();
    if own >= LIMIT {
        return (keys, own);
    }
    let mut seen: HashSet<K> = keys.iter().cloned().collect();
    let mut candidates = fill();
    // Stable, so that threads of one time keep their order.
    candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (key, _) in candidates {
        if keys.len() >= LIMIT {
            break;
        }
        if visible.contains(&key) && seen.insert(key.clone()) {
            keys.push(key);
        }
    }
    (keys, own)
}

/// The list while it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Switcher<K> {
    pub order: Vec<K>,
    pub highlight: usize,
    /// It is drawn: Ctrl has been held for a moment, or the key was pressed again.
    pub shown: bool,
    /// The window is not on the first thread of the list, so that it too can be switched to.
    pub covered: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Tab { back: bool },
    Show,
    Commit,
    Choose(usize),
    Cancel,
}

/// The list as the key opens it, unless there is nowhere to switch to (`openSwitcher`).
pub fn open<K>(order: Vec<K>, back: bool, covered: bool, own: usize) -> Option<Switcher<K>> {
    if order.is_empty() || order.len() == 1 && !covered {
        return None;
    }
    let highlight = match (covered, back) {
        (true, _) => 0,
        (false, false) => 1,
        (false, true) if own >= 2 => own - 1,
        (false, true) => order.len() - 1,
    };
    Some(Switcher {
        order,
        highlight,
        shown: false,
        covered,
    })
}

impl<K: Clone> Switcher<K> {
    /// The list as it then is, if it stays, and the thread to switch to (`updateSwitcher`).
    #[must_use]
    pub fn update(mut self, event: Event) -> (Option<Self>, Option<K>) {
        match event {
            Event::Tab { back } => {
                let count = self.order.len();
                let step = if back { count - 1 } else { 1 };
                self.highlight = (self.highlight + step) % count;
                self.shown = true;
                (Some(self), None)
            }
            Event::Show => {
                self.shown = true;
                (Some(self), None)
            }
            Event::Commit => {
                let at = self.highlight;
                (None, self.choose(at))
            }
            Event::Choose(at) => (None, self.choose(at)),
            Event::Cancel => (None, None),
        }
    }

    /// The thread on screen is not switched to.
    fn choose(&self, at: usize) -> Option<K> {
        let key = self.order.get(at).filter(|_| at > 0 || self.covered);
        key.cloned()
    }
}

/// What a key pressed while the list is open does (`switcherKeyEvent`). `key` is the key as a
/// browser names it, `command` what the bindings make of it.
#[must_use]
pub fn key_event(key: &str, ctrl: bool, shift: bool, command: Option<&str>) -> Option<Event> {
    if key == "Escape" {
        return Some(Event::Cancel);
    }
    // Ctrl was let go where the window could not hear it.
    if !ctrl {
        return Some(Event::Commit);
    }
    match (command, key) {
        (Some("thread.recent.next"), _) => Some(Event::Tab { back: false }),
        (Some("thread.recent.previous"), _) => Some(Event::Tab { back: true }),
        (_, "Tab") => Some(Event::Tab { back: shift }),
        (_, "Enter") => Some(Event::Commit),
        _ => None,
    }
}

#[cfg(test)]
#[expect(clippy::unwrap_used, reason = "a test")]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize)]
    struct Expected {
        lists: Vec<Listed>,
        opens: Vec<Opened>,
        updates: Vec<Updated>,
        keys: Vec<Pressed>,
    }

    #[derive(Deserialize)]
    struct Listed {
        visits: Vec<String>,
        visible: Vec<String>,
        fill: Vec<(String, f64)>,
        keys: Vec<String>,
        own: usize,
    }

    #[derive(Deserialize)]
    struct Opened {
        order: Vec<String>,
        backwards: bool,
        covered: bool,
        own: usize,
        highlight: Option<usize>,
    }

    #[derive(Deserialize)]
    struct Updated {
        covered: bool,
        highlight: usize,
        event: String,
        back: Option<bool>,
        index: Option<usize>,
        next: Option<Next>,
        to: Option<String>,
    }

    #[derive(Deserialize)]
    struct Next {
        highlight: usize,
        shown: bool,
    }

    #[derive(Deserialize)]
    struct Pressed {
        key: String,
        ctrl: bool,
        shift: bool,
        command: Option<String>,
        event: Option<String>,
        back: Option<bool>,
    }

    fn event(name: &str, back: Option<bool>, index: Option<usize>) -> Event {
        match name {
            "tab" => Event::Tab {
                back: back.unwrap(),
            },
            "show" => Event::Show,
            "commit" => Event::Commit,
            "choose" => Event::Choose(index.unwrap()),
            "cancel" => Event::Cancel,
            other => panic!("{other}"),
        }
    }

    #[test]
    fn the_switcher_is_the_web_apps() {
        let expected: Expected = serde_json::from_str(include_str!(
            "../tests/upstream/expected/recent_threads.json"
        ))
        .unwrap();
        for case in expected.lists {
            let visible = case.visible.iter().cloned().collect();
            let made = list(&case.visits, &visible, || case.fill.clone());
            assert_eq!(made, (case.keys, case.own), "{:?}", case.visits);
        }
        for case in expected.opens {
            let made = open(case.order.clone(), case.backwards, case.covered, case.own);
            assert_eq!(
                made.map(|made| made.highlight),
                case.highlight,
                "{:?} {} {} {}",
                case.order,
                case.backwards,
                case.covered,
                case.own
            );
        }
        for case in expected.updates {
            let state = Switcher {
                order: vec!["t1".to_owned(), "t2".into(), "t3".into()],
                highlight: case.highlight,
                shown: false,
                covered: case.covered,
            };
            let (next, to) = state.update(event(&case.event, case.back, case.index));
            let said = next.map(|next| (next.highlight, next.shown));
            let wanted = case.next.map(|next| (next.highlight, next.shown));
            assert_eq!((said, to), (wanted, case.to), "{}", case.event);
        }
        for case in expected.keys {
            let made = key_event(&case.key, case.ctrl, case.shift, case.command.as_deref());
            let wanted = case.event.map(|name| event(&name, case.back, None));
            assert_eq!(made, wanted, "{} {} {}", case.key, case.ctrl, case.shift);
        }
    }
}

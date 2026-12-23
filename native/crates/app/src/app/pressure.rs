//! The warning of a machine that is short of something, over every paired server: which of them
//! warn, what was hidden on this device, and when a timed hide ends. What it says is
//! `talia_native_client::pressure`.

use talia_native_client::connection::State as Connection;
use talia_native_client::pressure::{self, Dismissal, Hide, Strained};
use talia_native_client::store::Store;
use talia_native_client::time::Millis;

use super::{App, Main};

#[derive(Default)]
pub(crate) struct State {
    /// What was hidden, read at the start.
    hidden: Vec<Dismissal>,
    /// The list of the sign is open.
    pub open: bool,
    /// A hide that ended before this is drawn as ended.
    looked: Millis,
}

impl State {
    pub(super) fn load(store: &Store) -> Self {
        Self {
            hidden: store.hidden_pressure(),
            ..Self::default()
        }
    }
}

impl App {
    /// The machines that warn, as their sign shows them: the connected ones, in the order they
    /// were paired.
    pub(crate) fn strained(&self, main: &Main) -> Vec<Strained> {
        let mut strained: Vec<Strained> = (self.every_screen(main))
            .filter(|(_, screen)| matches!(screen.view.connection, Connection::Connected { .. }))
            .filter_map(|(server, screen)| {
                let config = screen.server_config().value();
                let pressure = &config["hostPressure"];
                let kinds =
                    pressure::shown_kinds(&self.pressure.hidden, server, pressure, self.now);
                if kinds.is_empty() {
                    return None;
                }
                let label = config["environment"]["label"].as_str().unwrap_or_default();
                Some(Strained {
                    environment: server.to_owned(),
                    label: label.to_owned(),
                    pressure: pressure.clone(),
                    kinds,
                })
            })
            .collect();
        let paired = |environment: &str| {
            let mut known = self.machines.known.iter();
            known.position(|one| one.environment_id == environment)
        };
        strained.sort_by_key(|one| paired(&one.environment));
        strained
    }

    /// "Dismiss notice": hides what the list shows now.
    pub(crate) fn hide_pressure(&mut self, how: Hide) {
        let Some(main) = self.main() else {
            return;
        };
        let shown = self.strained(main);
        let now = self.time();
        let hidden = pressure::hide_here(&self.pressure.hidden, &shown, how, now);
        let saved = self.store.keep_hidden_pressure(&hidden);
        self.pressure.hidden = hidden;
        self.pressure.looked = now;
        self.pressure.open = false;
        if let (Err(error), Some(main)) = (saved, self.main_mut()) {
            let notice = super::notices::Notice::error("The dismissal is not saved");
            main.notify(notice.text(error.to_string()));
        }
    }

    /// Whether there is something new to draw, since a timed hide has ended or the list has to
    /// close, and when the next hide ends.
    pub(super) fn pressure_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let looked = self.pressure.looked;
        let ends = || {
            let ends = self.pressure.hidden.iter().filter_map(|one| one.until);
            ends.filter(move |&until| until > looked)
        };
        let over = ends().any(|until| until <= now);
        let next = ends().filter(|&until| until > now).min();
        if over {
            self.pressure.looked = now;
        }
        // The list does not come back by itself when the trouble does, or the sidebar.
        let gone = self.pressure.open
            && (self.main())
                .is_none_or(|main| main.sidebar_hidden || self.strained(main).is_empty());
        if gone {
            self.pressure.open = false;
        }
        (over || gone, next)
    }
}

//! Leaving with something typed that is not on the disk: every write is started, the quit waits a
//! few seconds for them, and what is still unsaved then is named and asked about. The web app
//! has the browser's "Leave site?" for this.

use rune::{QuitResponse, Tx, WakeKey};
use talia_native_client::time::Millis;

use super::super::{App, Main, Screen};

/// How long a quit waits for the writes before it asks.
const PATIENCE: Millis = 4_000;
/// A server that is not shown has a write due.
const WAKE_PARKED: WakeKey = WakeKey::new(49);
/// The quit has waited long enough.
const WAKE_QUIT: WakeKey = WakeKey::new(50);

/// A quit that is put off.
pub struct Quitting {
    until: Millis,
    /// The writes did not do it: the person is asked.
    asks: bool,
}

/// A file with something that is not on the disk.
pub struct Unsaved {
    pub path: String,
    /// The server it is on, when that one is not shown.
    pub elsewhere: Option<String>,
}

impl App {
    fn screens(&self) -> impl Iterator<Item = (&Main, bool)> {
        let shown = match &self.screen {
            Screen::Main(main) => Some((&**main, true)),
            Screen::Pairing(_) => None,
        };
        let parked = self.machines.parked_screens().map(|main| (main, false));
        shown.into_iter().chain(parked)
    }

    /// The unsaved files of every server.
    #[must_use]
    pub fn unsaved_files(&self) -> Vec<Unsaved> {
        let screens = self.screens();
        screens
            .flat_map(|(main, shown)| {
                let elsewhere = (!shown).then(|| main.environment.clone());
                main.unsaved_files().into_iter().map(move |path| Unsaved {
                    path,
                    elsewhere: elsewhere.clone(),
                })
            })
            .collect()
    }

    /// The unsaved files of one server, by its id.
    #[must_use]
    pub fn unsaved_files_of(&self, environment_id: &str) -> Vec<String> {
        let shown = self.machines.current.as_deref() == Some(environment_id);
        let main = if shown {
            self.main()
        } else {
            self.machines.parked(environment_id)
        };
        main.map(Main::unsaved_files).unwrap_or_default()
    }

    /// The files the question of a quit names, while it stands.
    #[must_use]
    pub fn quit_question(&self) -> Option<Vec<Unsaved>> {
        self.quitting.as_ref().filter(|quit| quit.asks)?;
        Some(self.unsaved_files())
    }

    /// The window system asks whether the app may quit.
    pub fn quit_asked(&mut self, tx: &mut Tx) -> QuitResponse {
        if self.unsaved_files().is_empty() {
            return QuitResponse::Quit;
        }
        if self.quitting.is_none() {
            if let Screen::Main(main) = &mut self.screen {
                main.write_all_files();
            }
            for main in self.machines.every_parked() {
                main.write_all_files();
            }
            let now = self.time();
            let until = now + PATIENCE;
            self.quitting = Some(Quitting { until, asks: false });
            tx.wake_at_unix_key(WAKE_QUIT, until);
            self.weigh_quit(now, tx);
        }
        QuitResponse::Defer
    }

    /// Quits when everything is on the disk, or asks when nothing more will bring it there.
    fn weigh_quit(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let Some(quit) = &self.quitting else {
            return false;
        };
        if self.unsaved_files().is_empty() {
            self.quitting = None;
            tx.quit();
            return true;
        }
        let pending = self.screens().any(|(main, _)| main.files_pending());
        if quit.asks || (pending && now < quit.until) {
            return false;
        }
        if let Some(quit) = &mut self.quitting {
            quit.asks = true;
        }
        true
    }

    /// What is due in the files of every server. True when the window shows something else.
    pub(crate) fn files_tick_all(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let parked = self.machines.every_parked();
        if let Some(due) = parked.filter_map(|main| main.files_due(now)).min() {
            tx.wake_at_unix_key(WAKE_PARKED, due);
        }
        if let Screen::Main(main) = &mut self.screen {
            main.files_tick(now, tx);
        }
        self.weigh_quit(now, tx)
    }

    /// The question of a quit is answered: not now.
    pub fn stay(&mut self) {
        self.quitting = None;
    }

    /// The question of a quit is answered: what is unsaved is given up.
    pub fn quit_anyway(&mut self, tx: &mut Tx) {
        self.quitting = None;
        tx.quit();
    }
}

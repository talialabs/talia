//! Leaving with something typed that is not on the disk, by quitting or by closing the window:
//! every write is started, the leaving waits a few seconds for them, and what is still unsaved
//! then is named and asked about. The web app has the browser's "Leave site?" for this.
//! A secret typed into a provider's card is waited for in the same way.

use rune::{QuitResponse, Tx, WakeKey};
use talia_native_client::time::Millis;

use super::super::{App, Main, Parting, Screen};

/// How long a quit waits for the writes before it asks.
const PATIENCE: Millis = 4_000;
/// How long it waits for the servers to take the secrets typed, all of them together.
const SECRET_PATIENCE: Millis = 2_000;
/// A server that is not shown has a write due.
const WAKE_PARKED: WakeKey = WakeKey::new(49);
/// The quit has waited long enough.
const WAKE_QUIT: WakeKey = WakeKey::new(50);

/// A quit, or a close of the window, that is put off.
pub struct Quitting {
    parting: Parting,
    until: Millis,
    secrets_until: Millis,
    /// The writes did not do it: the person is asked.
    asks: bool,
}

/// Does what was put off.
fn part(parting: Parting, tx: &mut Tx) {
    match parting {
        Parting::Quit => tx.quit(),
        // Nobody is asked a second time.
        Parting::Close => tx.close_window(),
    }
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

    /// The typed secrets no server has taken, of every server.
    fn unkept_secrets(&self) -> Vec<Unsaved> {
        let screens = self.screens();
        screens
            .flat_map(|(main, shown)| {
                let elsewhere = (!shown).then(|| main.environment.clone());
                main.unkept_secrets().into_iter().map(move |name| Unsaved {
                    path: format!("the typed secret of {name}"),
                    elsewhere: elsewhere.clone(),
                })
            })
            .collect()
    }

    /// What stands typed in a secret field goes now, on every server: a quit waits for it.
    fn send_typed_secrets(&mut self) {
        if let Screen::Main(main) = &mut self.screen {
            main.send_typed_secrets();
        }
        for main in self.machines.every_parked() {
            main.send_typed_secrets();
        }
    }

    /// What is put off until the files are written or given up.
    #[must_use]
    pub fn leaving(&self) -> Option<Parting> {
        self.quitting.as_ref().map(|quit| quit.parting)
    }

    /// The files the question of a quit names, while it stands.
    #[must_use]
    pub fn quit_question(&self) -> Option<Vec<Unsaved>> {
        self.quitting.as_ref().filter(|quit| quit.asks)?;
        let mut all = self.unsaved_files();
        all.extend(self.unkept_secrets());
        Some(all)
    }

    /// The window system asks whether the app may quit.
    pub fn quit_asked(&mut self, tx: &mut Tx) -> QuitResponse {
        if self.files_allow(Parting::Quit, tx) {
            QuitResponse::Quit
        } else {
            QuitResponse::Defer
        }
    }

    /// True when nothing typed would be lost. Else it is written, and the app quits or closes
    /// the window afterwards, or asks. A quit takes the place of a close that waits.
    pub(crate) fn files_allow(&mut self, parting: Parting, tx: &mut Tx) -> bool {
        if self.quitting.is_none() {
            self.send_typed_secrets();
        }
        if self.unsaved_files().is_empty() && self.unkept_secrets().is_empty() {
            return true;
        }
        if let Some(quit) = &mut self.quitting {
            if parting == Parting::Quit {
                quit.parting = parting;
            }
        } else {
            if let Screen::Main(main) = &mut self.screen {
                main.write_all_files();
            }
            for main in self.machines.every_parked() {
                main.write_all_files();
            }
            let now = self.time();
            let until = now + PATIENCE;
            self.quitting = Some(Quitting {
                parting,
                until,
                secrets_until: now + SECRET_PATIENCE,
                asks: false,
            });
            self.weigh_quit(now, tx);
        }
        false
    }

    /// Quits when everything is on the disk, or asks when nothing more will bring it there.
    fn weigh_quit(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let Some(quit) = &self.quitting else {
            return false;
        };
        if self.unsaved_files().is_empty() && self.unkept_secrets().is_empty() {
            let parting = quit.parting;
            self.quitting = None;
            if parting == Parting::Close || !self.stays_for_agents(tx) {
                part(parting, tx);
            }
            return true;
        }
        if quit.asks {
            return false;
        }
        let files = self.screens().any(|(main, _)| main.files_pending());
        let secrets = self.screens().any(|(main, _)| main.secrets_on_their_way());
        let waits = [(files, quit.until), (secrets, quit.secrets_until)];
        let waits = waits.iter().filter(|(one, until)| *one && now < *until);
        if let Some(next) = waits.map(|(_, until)| *until).min() {
            tx.wake_at_unix_key(WAKE_QUIT, next);
            return false;
        }
        if let Some(quit) = &mut self.quitting {
            quit.asks = true;
        }
        if self.is_window_going() {
            self.come_forward(tx);
        }
        true
    }

    /// What is due in the files of every server. True when the window shows something else.
    pub(crate) fn files_tick_all(&mut self, now: Millis, tx: &mut Tx) -> bool {
        let parked = self.machines.every_parked();
        let parked = parked.filter(|main| main.aside);
        if let Some(due) = parked.filter_map(|main| main.files_due(now)).min() {
            tx.wake_at_unix_key(WAKE_PARKED, due);
        }
        self.each_on_window(|app| {
            if let Screen::Main(main) = &mut app.screen {
                main.files_tick(now, tx);
            }
            false
        });
        self.weigh_quit(now, tx)
    }

    /// The question of a quit is answered: not now.
    pub fn stay(&mut self, tx: &mut Tx) {
        if self.leaving() == Some(Parting::Quit) {
            self.updater.stays();
            tx.cancel_quit();
        }
        self.quitting = None;
    }

    /// The question of a quit is answered: what is unsaved is given up.
    pub fn quit_anyway(&mut self, tx: &mut Tx) {
        if let Some(quit) = self.quitting.take()
            && (quit.parting == Parting::Close || !self.stays_for_agents(tx))
        {
            part(quit.parting, tx);
        }
    }
}

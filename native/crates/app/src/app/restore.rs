//! "Restore device defaults": what is listed now, the question, and the putting back.

use serde_json::Value;
use talia_native_client::alerts;
use talia_native_client::everywhere::Change;
use talia_native_client::preferences;
use talia_native_client::restore::{self, Now, Put};
use talia_native_client::settings::Appearance;
use talia_native_client::window_frame::Confirm;

use super::row_layout::Edit;
use super::{App, Main};

/// The question while it is up.
pub struct Asked {
    /// What was listed when it was asked.
    pub lines: Vec<&'static str>,
    /// The names of the servers, where it is not the shown one alone.
    pub on: Vec<String>,
    /// The servers it was asked about: one that comes later is left as it is.
    servers: Vec<String>,
    shown: Option<f64>,
}

/// As a button of a question of the web app: none answers until a double click would be over.
const DOUBLE_CLICK: f64 = 0.5;

impl Main {
    #[must_use]
    pub fn restore_asked(&self) -> Option<&Asked> {
        self.appearance.restore.as_ref()
    }

    pub fn keep_settings(&mut self) {
        self.appearance.restore = None;
    }

    pub(crate) fn restore_shown(&mut self, clock: f64) {
        if let Some(asked) = &mut self.appearance.restore {
            asked.shown = Some(clock);
        }
    }

    #[must_use]
    pub(crate) fn restore_takes_an_answer(&self, clock: f64, double_click: f64) -> bool {
        let shown = self
            .appearance
            .restore
            .as_ref()
            .and_then(|asked| asked.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(DOUBLE_CLICK))
    }
}

impl App {
    /// What is not as it starts, on this device and on the servers the settings are about.
    #[must_use]
    pub fn restore_lines(&self, main: &Main) -> Vec<(&'static str, Put)> {
        let servers = self.restored_servers(main);
        let settings: Vec<Value> = { servers.iter() }
            .filter_map(|id| self.settings_to_restore(id, main))
            .collect();
        self.not_as_it_starts(main, &settings)
    }

    fn not_as_it_starts(&self, main: &Main, servers: &[Value]) -> Vec<(&'static str, Put)> {
        restore::changed(&Now {
            device: main.device(),
            servers,
            follows_system: self.appearance() == Appearance::System,
            word_wrap: self.word_wrap(),
            alerts: self.alerts_shown(),
            confirm_quit: self.window_frame.confirm_quit(),
        })
    }

    /// The picked server, or all that are there; the shown one where none is.
    fn restored_servers(&self, main: &Main) -> Vec<String> {
        let front = self.shown_server().to_owned();
        if main.everywhere.alone {
            return vec![main.everywhere.remembered.server.clone().unwrap_or(front)];
        }
        let there = |id: &String| self.server_screen(id).is_some_and(Main::takes_settings);
        let mut servers: Vec<String> = self.all_servers().into_iter().filter(there).collect();
        if servers.is_empty() {
            servers.push(front);
        }
        servers
    }

    fn settings_to_restore(&self, id: &str, main: &Main) -> Option<Value> {
        let of = if id == self.shown_server() {
            main
        } else {
            self.server_screen(id)?
        };
        Some(preferences::effective(&of.held_settings(), None))
    }

    pub fn ask_to_restore(&mut self) {
        let Some(main) = self.main() else { return };
        let lines = self.restore_lines(main);
        if lines.is_empty() {
            return;
        }
        let servers = self.restored_servers(main);
        let of_servers = lines.iter().any(|(_, put)| matches!(put, Put::Server(..)));
        let named = of_servers && servers != [self.shown_server()];
        let on = { servers.iter() }
            .filter(|_| named)
            .filter_map(|id| Some(self.server_screen(id)?.environment.clone()))
            .collect();
        let lines = lines.into_iter().map(|(label, _)| label).collect();
        if let Some(main) = self.main_mut() {
            main.appearance.restore = Some(Asked {
                lines,
                on,
                servers,
                shown: None,
            });
        }
    }

    /// Puts back what the question listed, on the servers it was about.
    pub fn restore_defaults(&mut self) {
        let asked = self
            .main_mut()
            .and_then(|main| main.appearance.restore.take());
        let (Some(asked), Some(main)) = (asked, self.main()) else {
            return;
        };
        let listed = |lines: Vec<(&'static str, Put)>| {
            let lines = lines.into_iter();
            lines.filter(|(label, _)| asked.lines.contains(label))
        };
        let lines: Vec<_> = listed(self.not_as_it_starts(main, &[])).collect();
        let mut of_servers = Vec::new();
        for id in &asked.servers {
            let Some(settings) = self.settings_to_restore(id, main) else {
                continue;
            };
            for (_, put) in listed(self.not_as_it_starts(main, &[settings])) {
                if let Put::Server(key, default) = put {
                    of_servers.push((id.clone(), Change::value(key, default)));
                }
            }
        }
        if let Some(main) = self.main_mut() {
            for key in restore::UNNAMED {
                main.keep_preference(key, Value::Null);
            }
        }
        for (id, change) in of_servers {
            let shown = id == self.shown_server();
            if let Some(main) = self.server_mut(&id) {
                if shown {
                    let payload = change.payload(&main.held_settings(), None);
                    main.change_settings(payload);
                } else {
                    main.make_shared(&change, None);
                }
            }
        }
        for (_, put) in lines {
            match put {
                Put::Forget(keys) => {
                    if let Some(main) = self.main_mut() {
                        for key in keys {
                            main.keep_preference(key, Value::Null);
                        }
                    }
                }
                // Those of the servers were put back above.
                Put::Server(..) => {}
                Put::FollowSystem => self.set_appearance(Appearance::System),
                Put::WordWrap => self.set_word_wrap(true),
                Put::Alerts => self.choose_alerts(alerts::Preferences::default()),
                Put::QuitShortcut => self.set_confirm_quit(Confirm::default()),
                Put::SidebarRows => self.edit_rows(&Edit::Reset),
            }
        }
        if let Some(device) = self.main().map(|main| main.device().clone()) {
            self.restyle(&device);
        }
    }
}

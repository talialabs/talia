//! "Restore device defaults": what is listed now, the question, and the putting back.

use serde_json::Value;
use talia_native_client::alerts;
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
    /// What is not as it starts, on this device and on the shown server.
    #[must_use]
    pub fn restore_lines(&self, main: &Main) -> Vec<(&'static str, Put)> {
        let server = preferences::effective(&main.held_settings(), main.settings_scope());
        restore::changed(&Now {
            device: main.device(),
            server: &server,
            follows_system: self.appearance() == Appearance::System,
            word_wrap: self.word_wrap(),
            alerts: self.alerts_shown(),
            confirm_quit: self.window_frame.confirm_quit(),
        })
    }

    pub fn ask_to_restore(&mut self) {
        let Some(main) = self.main() else { return };
        let lines = self.restore_lines(main);
        if lines.is_empty() {
            return;
        }
        let lines = lines.into_iter().map(|(label, _)| label).collect();
        if let Some(main) = self.main_mut() {
            main.appearance.restore = Some(Asked { lines, shown: None });
        }
    }

    pub fn restore_defaults(&mut self) {
        let Some(main) = self.main() else { return };
        let lines = self.restore_lines(main);
        if let Some(main) = self.main_mut() {
            main.keep_settings();
            for key in restore::UNNAMED {
                main.keep_preference(key, Value::Null);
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
                Put::Server(key, default) => {
                    if let Some(main) = self.main_mut() {
                        main.change_scoped(key, default);
                    }
                }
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

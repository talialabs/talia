//! The themes of this computer's server, and its default theme and mode (`useEnvironmentTheme.ts`,
//! `useDefaultTheme.ts`).
//!
//! As the web app, only one server speaks for the themes: the one on this computer, whichever
//! server is shown. What it last published is kept with the device's settings, so the chosen theme
//! is still worn while it is not there. Its default is applied once for each time it was set, and
//! what the person chooses afterwards stays.

use serde_json::{Value, json};
use talia_native_client::first_run::loopback;
use talia_native_client::settings::Appearance;
use talia_native_client::themes::{self, Defaults, Mode, PUBLISHED};

use crate::app::{App, Main};

/// The generations of the defaults that were applied, by server.
const THEME_APPLIED: &str = "defaultThemeApplied";
const APPEARANCE_APPLIED: &str = "defaultAppearanceApplied";

impl Main {
    /// Takes what the configuration's stream says of themes. None until the server says: what
    /// was kept of an earlier time holds until then.
    pub(crate) fn heard_themes(&mut self, event: &Value) {
        let said = match event["type"].as_str() {
            Some("environmentThemesUpdated") => event["payload"]["themes"].as_array(),
            Some("snapshot") => {
                let capable = &event["config"]["environment"]["capabilities"]["environmentThemes"];
                // One that cannot publish has none.
                if *capable == true {
                    return;
                }
                self.appearance.server_themes = Some(Value::Null);
                return;
            }
            _ => return,
        };
        self.appearance.server_themes = Some(themes::to_keep(said.map_or(&[], Vec::as_slice)));
    }

    /// Whether this server is asked for its themes: one on this computer (`saved` is where it is
    /// saved as, which for one over SSH is not the door it is reached through).
    pub(crate) fn publishes_themes(&self) -> bool {
        self.sharing.saved.as_deref().is_none_or(loopback)
    }

    fn applied(&self, key: &str, server: &str) -> String {
        let held = self.device().kept(key);
        let held = held.and_then(|held| held[server].as_str());
        held.unwrap_or_default().to_owned()
    }

    fn keep_applied(&mut self, key: &str, server: &str, generation: String) {
        self.change_preference(key, |held| {
            let mut held = if held.is_object() { held } else { json!({}) };
            held[server] = Value::from(generation);
            held
        });
    }
}

impl App {
    /// The server whose themes these are: the one the app looks after on this computer, else one
    /// that is on this computer all the same.
    fn theme_server(&self) -> Option<&str> {
        let here = self.here.environment_id();
        let mut local = (self.machines.known.iter())
            .filter(|one| loopback(&one.origin))
            .map(|one| one.environment_id.as_str());
        let first = local.clone().next();
        local.find(|one| Some(*one) == here).or(first)
    }

    /// After the servers were heard: keeps what this computer's one publishes, and applies its
    /// default theme and mode where they are new. True when the app looks different.
    #[doc(hidden)]
    pub fn tend_server_themes(&mut self) -> bool {
        let Some(server) = self.theme_server().map(str::to_owned) else {
            return false;
        };
        let source = if self.machines.current.as_deref() == Some(&server) {
            self.main()
        } else {
            self.machines.parked(&server)
        };
        let Some(source) = source else {
            return false;
        };
        let kept = |main: &Main, said: &Value| {
            *main.device().kept(PUBLISHED).unwrap_or(&Value::Null) == *said
        };
        // Copied only where it is news: this runs with every look at the servers.
        let said = source.appearance.server_themes.as_ref();
        let said = said.filter(|said| !self.main().is_some_and(|main| kept(main, said)));
        let said = said.cloned();
        let config = source.server_config();
        let defaults = config.loaded().then(|| Defaults::read(config.settings()));
        let Some(main) = self.main_mut() else {
            return false;
        };
        let mut changed = false;
        if let Some(said) = said {
            main.keep_preference(PUBLISHED, said);
            changed = true;
        }
        if let Some(defaults) = defaults {
            // The mode first: a newer theme of one appearance can still set its own.
            changed |= self.adopt_appearance(&server, &defaults);
            changed |= self.adopt_theme(&server, &defaults);
        }
        if changed && let Some(device) = self.main().map(|main| main.device().clone()) {
            self.restyle(&device);
        }
        changed
    }

    fn adopt_appearance(&mut self, server: &str, defaults: &Defaults) -> bool {
        let Some(main) = self.main() else {
            return false;
        };
        let applied = main.applied(APPEARANCE_APPLIED, server);
        let Some(generation) = defaults.appearance_due(&applied) else {
            return false;
        };
        let appearance = match defaults.appearance.as_str() {
            "light" => Appearance::Light,
            "dark" => Appearance::Dark,
            "system" => Appearance::System,
            _ => return false,
        };
        self.set_appearance(appearance);
        if let Some(main) = self.main_mut() {
            main.keep_applied(APPEARANCE_APPLIED, server, generation);
        }
        true
    }

    fn adopt_theme(&mut self, server: &str, defaults: &Defaults) -> bool {
        let Some(main) = self.main_mut() else {
            return false;
        };
        let applied = main.applied(THEME_APPLIED, server);
        let Some(generation) = defaults.theme_due(&applied) else {
            return false;
        };
        let theme = themes::find(main.device(), &defaults.theme);
        // The setting and the theme it names arrive on their own: one that is not there yet is
        // applied when it is.
        if theme.is_none() && !defaults.theme.is_empty() {
            return false;
        }
        for mode in Mode::BOTH {
            let worn = theme.as_ref().filter(|theme| theme.colors(mode).is_some());
            let value = worn.map_or(Value::Null, |theme| Value::from(theme.id.as_str()));
            main.keep_preference(themes::half(mode), value);
        }
        main.keep_applied(THEME_APPLIED, server, generation);
        let only = theme.and_then(|theme| {
            let mut modes = Mode::BOTH
                .into_iter()
                .filter(|mode| theme.colors(*mode).is_some());
            modes.next().filter(|_| modes.next().is_none())
        });
        if let Some(only) = only
            && defaults.theme_sets_own_mode()
        {
            self.set_appearance(match only {
                Mode::Light => Appearance::Light,
                Mode::Dark => Appearance::Dark,
            });
        }
        true
    }
}

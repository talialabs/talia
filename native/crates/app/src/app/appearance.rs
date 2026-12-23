//! Fonts, sizes, themes, contrast, the width of the conversation: the state, and what changes it.
//! What was chosen is kept with the other settings of this device; what it comes to is put into
//! the [`Look`](crate::look::Look), which is made anew.

use serde_json::Value;
use talia_native_client::appearance::{Face, kept};
use talia_native_client::preferences::HIDE_WINDOW_CONTROLS;

use super::{App, Main};

mod server_themes;
mod theme_search;
mod themes;

pub use theme_search::Search;
pub(crate) use themes::own_look;
pub use themes::{Adding, Answer, Editor, GROUPS, Imports, SIMPLE};

/// A list of the page that can be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Open {
    Width,
    Family(Face),
    Size(Face),
    /// The menu of the card "Light".
    LightChrome,
}

#[derive(Default)]
pub struct State {
    open: Option<Open>,
    /// "Advanced" of Typography is unfolded.
    advanced: bool,
    pub imports: Imports,
    /// The own look's card was turned to the classic colours.
    pub(super) classic: bool,
    /// What the server last published, as it is kept; none until it says.
    server_themes: Option<Value>,
    /// "Restore device defaults" was pressed and is asked about.
    pub(super) restore: Option<super::restore::Asked>,
}

impl Main {
    #[must_use]
    pub fn theme_imports(&self) -> &Imports {
        &self.appearance.imports
    }

    /// Asks before a theme is removed; none takes the question back.
    pub fn ask_to_remove_theme(&mut self, id: Option<&str>) {
        self.appearance.imports.removing = id.map(str::to_owned);
    }

    #[must_use]
    pub fn appearance_open(&self) -> Option<Open> {
        self.appearance.open
    }

    pub fn toggle_appearance_list(&mut self, list: Open) {
        self.appearance.open = (self.appearance.open != Some(list)).then_some(list);
    }

    pub fn close_appearance_list(&mut self) {
        self.appearance.open = None;
    }

    #[must_use]
    pub fn typography_unfolded(&self) -> bool {
        self.appearance.advanced
    }

    pub fn unfold_typography(&mut self) {
        self.appearance.advanced = !self.appearance.advanced;
    }
}

impl App {
    /// Chooses how the app looks: `key` is the web app's client setting. Null takes it back.
    pub fn set_look(&mut self, key: &str, value: Value) {
        self.set_looks([(key, value)]);
    }

    /// Several choices that are one, as a font's reset is its family and its size.
    pub fn set_looks<'a>(&mut self, chosen: impl IntoIterator<Item = (&'a str, Value)>) {
        let Some(main) = self.main_mut() else {
            return;
        };
        for (key, value) in chosen {
            main.keep_preference(key, kept(key, value));
        }
        main.close_appearance_list();
        let device = main.device().clone();
        self.restyle(&device);
    }
}

impl Main {
    /// Whether the window's own buttons are put away: the sidebar is collapsed, and the setting
    /// says they go with it.
    #[must_use]
    pub fn window_controls_hidden(&self) -> bool {
        self.sidebar_hidden && self.device().on(HIDE_WINDOW_CONTROLS)
    }
}

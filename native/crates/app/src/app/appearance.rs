//! Fonts, sizes, themes, contrast, the width of the conversation: the state, and what changes it.
//! What was chosen is kept with the other settings of this device; what it comes to is put into
//! the [`Look`](crate::look::Look), which is made anew.

use std::collections::BTreeSet;

use serde_json::Value;
use talia_native_client::appearance::{Face, kept};

use super::{App, Main};

mod server_themes;
mod theme_search;
mod themes;

pub use theme_search::Search;
pub(crate) use themes::own_look;
pub use themes::{Adding, Answer, Bulk, Editor, GROUPS, Imports, SIMPLE, Uses};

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

    /// Asks before a theme is removed; none takes the question back. One of a package with
    /// more than it installed asks which of them go.
    pub fn ask_to_remove_theme(&mut self, id: Option<&str>) {
        let bulk = id.and_then(|id| self.package_of(id));
        let removing = id.filter(|_| bulk.is_none()).map(str::to_owned);
        self.appearance.imports.bulk = bulk;
        self.appearance.imports.removing = removing;
    }

    fn package_of(&self, id: &str) -> Option<themes::Bulk> {
        let installed = talia_native_client::themes::installed(self.device());
        let found = installed.iter().find(|one| one.id == id);
        let (package, label) = found.and_then(|one| one.collection.clone())?;
        let held: Vec<(String, String)> = installed
            .into_iter()
            .filter(|one| one.collection.as_ref().is_some_and(|of| of.0 == package))
            .map(|one| (one.id, one.label))
            .collect();
        (held.len() > 1).then(|| themes::Bulk {
            package: label,
            themes: held,
            ticked: BTreeSet::new(),
        })
    }

    pub fn tick_theme_to_remove(&mut self, id: &str) {
        if let Some(bulk) = self.appearance.imports.bulk.as_mut()
            && !bulk.ticked.remove(id)
        {
            bulk.ticked.insert(id.to_owned());
        }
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

//! What a card of the list of themes does beside choosing its theme whole: one of its circles
//! chooses one appearance, and the own look's card turns to the classic colours and back.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use talia_native_client::themes::{self, Mode};

use super::{App, Main};

/// The built-in theme the own look's card turns to.
pub(crate) const CLASSIC: &str = "t3-code-classic";

impl Main {
    /// Whether the own look's card shows the classic colours: they are worn, or they were turned
    /// to while neither of the two is.
    #[must_use]
    pub(crate) fn classic_shown(&self) -> bool {
        let worn = |mode| themes::chosen(self.device(), mode).map(|theme| theme.id);
        let worn = Mode::BOTH.map(worn);
        worn.iter().any(|one| one.as_deref() == Some(CLASSIC))
            || (!worn.contains(&None) && self.appearance.classic)
    }
}

impl App {
    /// Wears a theme in one appearance; "" is the app's own look.
    pub fn choose_theme_half(&mut self, id: &str, mode: Mode) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let value = if id.is_empty() {
            Value::Null
        } else if themes::find(main.device(), id).is_some_and(|one| one.colors(mode).is_some()) {
            json!(id)
        } else {
            return;
        };
        main.keep_preference(themes::half(mode), value);
        let device = main.device().clone();
        self.restyle(&device);
    }

    /// The history button of the own look's card: every appearance that wears one of the two
    /// gets the other (`setThemeVariant`).
    pub fn toggle_classic_theme(&mut self) {
        let Some(main) = self.main_mut() else {
            return;
        };
        let classic = !main.classic_shown();
        main.appearance.classic = classic;
        let next = if classic { json!(CLASSIC) } else { Value::Null };
        for mode in Mode::BOTH {
            let held = themes::chosen(main.device(), mode).map(|theme| theme.id);
            if held.as_deref().is_none_or(|id| id == CLASSIC) {
                main.keep_preference(themes::half(mode), next.clone());
            }
        }
        let device = main.device().clone();
        self.restyle(&device);
    }
}

/// What the cards of themes' packages hold.
#[derive(Default)]
pub struct Packages {
    /// The theme each card stands for, by the package's id.
    shown: BTreeMap<String, String>,
    /// Whose fan of variants is open, and for which appearance.
    fan: Option<(String, Mode)>,
    /// The keyboard is on its way back to a fan's circle, which stays closed.
    returning: bool,
    /// Whose themes "Remove" asks about, and which are checked.
    pub(super) leaving: Option<(String, BTreeSet<String>)>,
}

impl Main {
    #[must_use]
    pub(crate) fn shown_variant(&self, package: &str) -> Option<&str> {
        self.appearance
            .packages
            .shown
            .get(package)
            .map(String::as_str)
    }

    #[must_use]
    pub(crate) fn fan(&self) -> Option<(&str, Mode)> {
        let fan = self.appearance.packages.fan.as_ref();
        fan.map(|(package, mode)| (package.as_str(), *mode))
    }

    pub(crate) fn open_fan(&mut self, package: &str, mode: Mode) {
        self.appearance.packages.fan = Some((package.to_owned(), mode));
    }

    /// The circle was reached by the keyboard, which opens its fan, unless Escape put it there.
    pub(crate) fn open_fan_of_focus(&mut self, package: &str, mode: Mode) {
        if !std::mem::take(&mut self.appearance.packages.returning) {
            self.open_fan(package, mode);
        }
    }

    /// Escape in a fan takes the keyboard back to the appearance's circle.
    pub(crate) fn return_to_circle(&mut self) {
        self.appearance.packages.returning = true;
    }

    pub(crate) fn close_fan(&mut self) {
        self.appearance.packages.fan = None;
    }

    #[must_use]
    pub(crate) fn leaving_collection(&self) -> Option<(&str, &BTreeSet<String>)> {
        let leaving = self.appearance.packages.leaving.as_ref();
        leaving.map(|(package, checked)| (package.as_str(), checked))
    }
}

impl App {
    /// A circle of a package's card: the card stands for that theme, and it is worn.
    pub fn choose_variant(&mut self, package: &str, id: &str, mode: Mode) {
        if let Some(main) = self.main_mut() {
            let shown = &mut main.appearance.packages.shown;
            shown.insert(package.to_owned(), id.to_owned());
        }
        self.choose_theme_half(id, mode);
    }

    /// A package's card pressed whole: its first light theme and its first dark one.
    pub fn use_theme_collection(&mut self, package: &str) {
        let Some(main) = self.main_mut() else {
            return;
        };
        main.appearance.packages.shown.remove(package);
        let installed = themes::installed(main.device());
        let of_it = |one: &&themes::Theme| {
            one.collection
                .as_ref()
                .is_some_and(|held| held.0 == package)
        };
        let firsts = Mode::BOTH.map(|mode| {
            let mut all = installed.iter().filter(of_it);
            let first = all.find(|one| one.colors(mode).is_some());
            first.map(|one| (one.id.clone(), mode))
        });
        for (id, mode) in firsts.into_iter().flatten() {
            self.choose_theme_half(&id, mode);
        }
    }

    pub fn ask_to_remove_collection(&mut self, package: &str) {
        if let Some(main) = self.main_mut() {
            main.appearance.packages.leaving = Some((package.to_owned(), BTreeSet::new()));
        }
    }

    pub fn keep_the_collection(&mut self) {
        if let Some(main) = self.main_mut() {
            main.appearance.packages.leaving = None;
        }
    }

    pub fn check_leaving_theme(&mut self, id: &str) {
        let held = self
            .main_mut()
            .and_then(|main| main.appearance.packages.leaving.as_mut());
        if let Some((_, checked)) = held
            && !checked.remove(id)
        {
            checked.insert(id.to_owned());
        }
    }

    /// "Remove selected".
    pub fn remove_checked_themes(&mut self) {
        let leaving = self
            .main_mut()
            .and_then(|main| main.appearance.packages.leaving.take());
        for id in leaving.into_iter().flat_map(|(_, checked)| checked) {
            self.remove_theme(&id);
        }
    }
}

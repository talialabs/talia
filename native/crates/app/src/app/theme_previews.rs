//! What a card of the list of themes does beside choosing its theme whole: one of its circles
//! chooses one appearance, and the own look's card turns to the classic colours and back.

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

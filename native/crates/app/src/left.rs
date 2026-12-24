//! A list or a card over the page goes away when Tab takes the keyboard out of it, as the web
//! app's do (Base UI's `closeOnFocusOut`): what the keyboard reaches behind it could otherwise
//! be pressed under a list that is still open.

use rune::{El, ElementInfo, Key, KeyEvent, Tx};

use crate::app::{App, Main};
use crate::keys::LAYERS;
use crate::pane_view;

pub(crate) trait Left {
    /// `close` runs when Tab takes the keyboard from this to the page behind, and not when it goes
    /// to something that opened over this. A press elsewhere closes by itself. To be called after
    /// the key is set.
    fn closes_when_left(self, close: impl Fn(&mut App) + Clone + 'static) -> Self;

    /// The same, and Escape closes too.
    fn closes(self, close: impl Fn(&mut App) + Clone + 'static) -> Self;
}

impl Left for El {
    fn closes_when_left(self, close: impl Fn(&mut App) + Clone + 'static) -> Self {
        let own = self.key_ref().map(str::to_owned);
        self.chain_on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            app.tabbed = event.key == Key::Tab;
            false
        })
        .on_focus_within_change(move |app: &mut App, within: bool, tx: &mut Tx| {
            // A row that is chosen or a shortcut may have opened another list in this one's place.
            if within || !app.tabbed || !tx.focus_visible() {
                return;
            }
            let (own, close) = (own.clone(), close.clone());
            let pane = app.main().map(Main::pane);
            tx.read_elements(move |app: &mut App, shown, _: &mut Tx| {
                if own.is_some_and(|own| is_over(shown, &own)) {
                    return;
                }
                match pane {
                    Some(pane) => pane_view::act_in(app, pane, close),
                    None => close(app),
                }
            });
        })
    }

    fn closes(self, close: impl Fn(&mut App) + Clone + 'static) -> Self {
        let escape = close.clone();
        self.closes_when_left(close)
            .on_escape(move |app: &mut App, _: &mut Tx| escape(app))
    }
}

/// Whether the keyboard is in a layer that is drawn after `own` and does not hold it.
fn is_over(shown: &[ElementInfo], own: &str) -> bool {
    let Some(held) = shown.iter().find(|one| one.focused) else {
        return false;
    };
    let from = shown.iter().position(|one| one.key.as_deref() == Some(own));
    let after = &shown[from.map_or(0, |at| at + 1)..];
    after.iter().any(|one| {
        !one.exiting
            && LAYERS.contains(&one.role)
            && (held.path == one.path || held.path.starts_with(&format!("{}/", one.path)))
    })
}

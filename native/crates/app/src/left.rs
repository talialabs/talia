//! A list or a card over the page goes away when Tab takes the keyboard out of it, as the web
//! app's do (Base UI's `closeOnFocusOut`): what the keyboard reaches behind it could otherwise
//! be pressed under a list that is still open.

use rune::{El, ElementInfo, Key, KeyEvent, Tx};

use crate::app::{App, Main};
use crate::keys::LAYERS;
use crate::panel::FLOATING;
use crate::{composer, corner_view, pane_view};

/// The key of the button that opened a menu, and where it stands.
#[derive(Clone, Copy)]
pub(crate) enum Opener {
    /// In the pane in front.
    Pane(&'static str),
    /// Over the window, as the settings.
    Window(&'static str),
}

pub(crate) trait Left {
    /// `close` runs when Tab takes the keyboard from this to the page behind, and not when it goes
    /// to something that opened over this. A press elsewhere closes by itself. To be called after
    /// the key is set.
    fn closes_when_left(self, close: impl Fn(&mut App) + Clone + 'static) -> Self;

    /// `closes_when_left` for a list that floats. Tab has it after all else in the window, so the
    /// keyboard goes back to the button with the key `opener`, which opened it, or to the message
    /// field where the list has no button.
    fn returns_when_left(
        self,
        close: impl Fn(&mut App) + Clone + 'static,
        opener: Option<String>,
    ) -> Self;

    /// The same, and Escape closes too.
    fn closes(self, close: impl Fn(&mut App) + Clone + 'static) -> Self;

    /// The same for a menu, whose Escape gives the keyboard back to the button that opened it, as
    /// the web app's does (Base UI's `returnFocus`). A keyboard that is elsewhere stays there.
    fn closes_to(self, close: impl Fn(&mut App) + Clone + 'static, opener: Opener) -> Self;

    /// This opens the list with the key `list`, which is now `open`. A press leaves the keyboard
    /// here: Tab and Down then go into the list, and Shift+Tab goes on and closes it. After the
    /// key too.
    fn opens_list(
        self,
        open: bool,
        list: &'static str,
        close: impl Fn(&mut App) + Clone + 'static,
    ) -> Self;
}

impl Left for El {
    fn closes_when_left(self, close: impl Fn(&mut App) + Clone + 'static) -> Self {
        let own = self.key_ref().map(str::to_owned);
        self.on_focus_within_change(move |app: &mut App, within: bool, tx: &mut Tx| {
            if !within {
                let close = close.clone();
                left(app, tx, own.clone(), move |app, _| close(app));
            }
        })
    }

    fn returns_when_left(
        self,
        close: impl Fn(&mut App) + Clone + 'static,
        opener: Option<String>,
    ) -> Self {
        let own = self.key_ref().map(str::to_owned);
        self.on_focus_within_change(move |app: &mut App, within: bool, tx: &mut Tx| {
            if !within {
                let (close, opener) = (close.clone(), opener.clone());
                left(app, tx, own.clone(), move |app, tx| {
                    close(app);
                    let Some(main) = app.main() else {
                        return;
                    };
                    // The field of the list's own pane, which need not be the one in front.
                    let key = opener.as_deref().unwrap_or(composer::FIELD);
                    // The rows of the thread's card have such keys; it may float beside the panes.
                    if key.starts_with("card-") {
                        pane_view::focus_card_now(main, tx, key, true);
                    } else {
                        pane_view::focus_now(main, tx, key, true);
                    }
                });
            }
        })
    }

    fn closes(self, close: impl Fn(&mut App) + Clone + 'static) -> Self {
        let escape = close.clone();
        self.closes_when_left(close)
            .on_escape(move |app: &mut App, _: &mut Tx| escape(app))
    }

    fn closes_to(self, close: impl Fn(&mut App) + Clone + 'static, opener: Opener) -> Self {
        let own = self.key_ref().map(str::to_owned);
        let escape = close.clone();
        self.closes_when_left(close)
            .on_escape(move |app: &mut App, tx: &mut Tx| {
                let held = own.as_deref().is_some_and(|own| tx.focus_within(own));
                let back = held || tx.focused().is_none();
                escape(app);
                if !back {
                    return;
                }
                match opener {
                    Opener::Pane(key) => {
                        if let Some(main) = app.main() {
                            pane_view::focus_now(main, tx, key, true);
                        }
                    }
                    Opener::Window(key) => tx.focus(key, true),
                }
            })
    }

    fn opens_list(
        self,
        open: bool,
        list: &'static str,
        close: impl Fn(&mut App) + Clone + 'static,
    ) -> Self {
        let this = self.expanded(open);
        if !open {
            return this;
        }
        let own = this.key_ref().map(str::to_owned);
        this.chain_on_key_preview(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let into = is_plain(event) && matches!(event.key, Key::Tab | Key::Down);
            if into {
                tx.focus(list, true);
            }
            into
        })
        .on_focus_change(move |app: &mut App, focused: bool, tx: &mut Tx| {
            if !focused {
                let close = close.clone();
                left(app, tx, own.clone(), move |app, _| close(app));
            }
        })
    }
}

fn is_plain(event: &KeyEvent) -> bool {
    let mods = event.mods;
    !(mods.shift || mods.cmd || mods.ctrl || mods.alt || mods.logo)
}

/// `into_card` for a text field, before the field has the key. The list of what is typed takes Tab
/// first.
pub(crate) fn field_into_card(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let of_field = |path: &str| {
        let key = path.rsplit('/').next();
        key.is_some_and(|key| tx.input_visual_line(key).is_some())
    };
    event.key == Key::Tab
        && tx.focused_path().is_some_and(of_field)
        && !app
            .main()
            .is_some_and(|main| main.field_takes_tab(event.mods.shift))
        && into_card(app, event, tx)
}

/// The card that floats over the window does not take the keyboard as it opens. Tab from what is
/// under it goes into the card. It comes after what has the keyboard: a terminal, a page or a
/// device takes Tab itself, and the button of an open list gives it to the list.
pub(crate) fn into_card(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if event.key != Key::Tab || mods.cmd || mods.ctrl || mods.alt || mods.logo {
        return false;
    }
    let floats = app.main().is_some_and(|main| {
        let pane = main.card_pane();
        pane.and_then(|pane| main.with_pane(pane, Main::card_floats)) == Some(true)
    });
    // Not from a list or a dialog over the card: a floated list has the path of what draws it.
    let under = tx.focused_path().is_none_or(|path| {
        let part = path.split('/').nth(1);
        matches!(part, Some("main-column" | "sidebar" | corner_view::KEY))
            && !path.split('/').any(|part| part == "menu-over")
    });
    if floats && under {
        tx.focus(FLOATING, true);
    }
    floats && under
}

fn left(
    app: &mut App,
    tx: &mut Tx,
    own: Option<String>,
    close: impl Fn(&mut App, &mut Tx) + 'static,
) {
    // A row that is chosen or a shortcut may have opened another list in this one's place.
    if !app.tabbed || !tx.focus_visible() {
        return;
    }
    let pane = app.main().map(Main::pane);
    tx.read_elements(move |app: &mut App, shown, tx: &mut Tx| {
        if own.is_some_and(|own| is_over(shown, &own)) {
            return;
        }
        match pane {
            Some(pane) => pane_view::act_in(app, pane, |app| close(app, tx)),
            None => close(app, tx),
        }
    });
}

/// Whether the keyboard is in a list, this one's own or the one this opened from, or in what is
/// drawn after `own` over the window and does not hold it.
fn is_over(shown: &[ElementInfo], own: &str) -> bool {
    let Some(held) = shown.iter().find(|one| one.focused) else {
        return false;
    };
    let from = shown.iter().position(|one| one.key.as_deref() == Some(own));
    let own = from.map_or("", |at| shown[at].path.as_str());
    let holds = |one: &ElementInfo, path: &str| {
        path == one.path || path.starts_with(&format!("{}/", one.path))
    };
    shown.iter().enumerate().any(|(at, one)| {
        let list = matches!(one.role, "menu" | "listbox");
        // The thread's card over the window is a region, as beside the conversation.
        let layer = LAYERS.contains(&one.role) || one.key.as_deref() == Some(FLOATING);
        (list || layer && from < Some(at))
            && !one.exiting
            && holds(one, &held.path)
            && !holds(one, own)
    })
}

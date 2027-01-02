//! A list or a card over the page goes away when Tab takes the keyboard out of it, as the web
//! app's do (Base UI's `closeOnFocusOut`): what the keyboard reaches behind it could otherwise
//! be pressed under a list that is still open.

use rune::{El, ElementInfo, Key, KeyEvent, Tx};

use talia_native_parts::searched::goes_on;

use crate::app::{App, Main};
use crate::keys::LAYERS;
use crate::opened::menu_opened;
use crate::panel::FLOATING;
use crate::{composer, corner_view, pane_view};

/// The key of the button that opened a menu, and where it stands.
#[derive(Clone)]
pub(crate) enum Opener {
    /// In the pane in front.
    Pane(String),
    /// On the thread's card, which may float beside the panes.
    Card(String),
    /// Over the window, as the settings.
    Window(String),
}

impl Opener {
    pub(crate) fn pane(key: impl Into<String>) -> Self {
        Self::Pane(key.into())
    }

    pub(crate) fn card(key: impl Into<String>) -> Self {
        Self::Card(key.into())
    }

    pub(crate) fn window(key: impl Into<String>) -> Self {
        Self::Window(key.into())
    }

    /// Gives it the keyboard after a choice, as in the web app: the row that had it is gone, and
    /// what stands next to it would get it. Its mark is seen after the keys alone. A text that is
    /// being typed keeps it from a pointer.
    pub(crate) fn after_choice(&self, app: &App, tx: &mut Tx) {
        let ring = tx.by_keys();
        if ring || !tx.text_focused() {
            self.focus(app, tx, ring);
        }
    }

    /// Gives it the keyboard.
    fn back(&self, app: &App, tx: &mut Tx) {
        self.focus(app, tx, true);
    }

    /// `ring` is whether the keys asked.
    fn focus(&self, app: &App, tx: &mut Tx, ring: bool) {
        match self {
            Self::Pane(key) => {
                if let Some(main) = app.main() {
                    pane_view::focus_now(main, tx, key, ring);
                }
            }
            Self::Card(key) => {
                if let Some(main) = app.main() {
                    pane_view::focus_card_now(main, tx, key, ring);
                }
            }
            // A setting that a server keeps is off until that has answered.
            Self::Window(key) if ring => tx.focus_when_shown(key.as_str(), true),
            // The pointer may have pressed something else by then.
            Self::Window(key) => tx.focus(key.as_str(), false),
        }
    }
}

/// What a row does that closes its menu. A choice gives the keyboard back to the button, as in the
/// web app, and a dialog that it opens takes it from there and gives it back there. Not for a row
/// that opens a field in the page or another list.
pub(crate) fn and_back(
    opener: Opener,
    act: impl Fn(&mut App) + 'static,
) -> impl Fn(&mut App, &mut Tx) + 'static {
    move |app, tx| {
        act(app);
        opener.after_choice(app, tx);
    }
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
    /// the web app's does (Base UI's `returnFocus`). A keyboard that is elsewhere stays there. Tab
    /// out of a menu over the window goes on from that button ([`goes_on`]).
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

    /// The button of a menu of the shared parts, which `toggle` opens and closes and `close`
    /// closes. As in the web app, Down and Up open it too, and a menu that the keys open has the
    /// keyboard at once ([`menu_opened`]). The pointer leaves it on the button, unless `toggle`
    /// moves it: Tab, Down and Up then go into the menu. After the key too.
    fn opens_menu(
        self,
        open: bool,
        list: &'static str,
        toggle: impl Fn(&mut App, &mut Tx) + Clone + 'static,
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
                let close = close.clone();
                let opener = match &opener {
                    // The rows of the thread's card have such keys.
                    Some(key) if key.starts_with("card-") => Opener::Card(key.clone()),
                    Some(key) => Opener::Pane(key.clone()),
                    // The field of the list's own pane, which need not be the one in front.
                    None => Opener::pane(composer::FIELD),
                };
                left(app, tx, own.clone(), move |app, tx| {
                    close(app);
                    opener.back(app, tx);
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
        let list = match &opener {
            Opener::Window(button) => {
                let (close, button) = (close.clone(), button.clone());
                self.chain_on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
                    let tab = goes_on(event, &button, tx);
                    if tab {
                        close(app);
                    }
                    tab
                })
            }
            // What lies in a pane comes after its button there, and Tab goes on by itself.
            Opener::Pane(_) | Opener::Card(_) => self,
        };
        list.closes_when_left(close)
            .on_escape(move |app: &mut App, tx: &mut Tx| {
                let held = own.as_deref().is_some_and(|own| tx.focus_within(own));
                let back = held || tx.focused().is_none();
                escape(app);
                if back {
                    opener.back(app, tx);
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

    fn opens_menu(
        self,
        open: bool,
        list: &'static str,
        toggle: impl Fn(&mut App, &mut Tx) + Clone + 'static,
        close: impl Fn(&mut App) + Clone + 'static,
    ) -> Self {
        let by_arrow = toggle.clone();
        self.opens_list(open, list, close)
            .chain_on_key_preview(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
                let up = event.key == Key::Up;
                let ours = up || event.key == Key::Down || open && event.key == Key::Tab;
                if !ours || !is_plain(event) {
                    return false;
                }
                // A key that is held down opens it once.
                if open || !tx.key_repeat() {
                    if !open {
                        by_arrow(app, tx);
                    }
                    menu_opened(tx, list, up);
                }
                true
            })
            .on_press(move |app: &mut App, tx: &mut Tx| {
                toggle(app, tx);
                if !open && tx.by_keys() {
                    menu_opened(tx, list, false);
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
        // What lies over the panes lies over the card too.
        let pane = main.card_pane().filter(|_| !main.covers_panes());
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

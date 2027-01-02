//! The buttons in the window's top right corner (`PanelLayoutControls.tsx`, `WorkspaceTitlebarControls`):
//! the details of the thread, its terminals and its side pane, and what makes the side pane fill the
//! window. The window places them and not a pane, so each stays where it is when a pane comes or
//! goes, and the one that comes with the side pane joins on the free side.

use rune::{El, Icon, Tx, row};
use talia_native_parts::button::IconButton;

use crate::app::{App, Main};
use crate::look::Look;
use crate::palette_view::keys_of;
use crate::{icons, left, surfaces, tabs_view};

/// They stand in this, outside of the panes.
pub(crate) const KEY: &str = "corner-buttons";

const SIZE: f32 = 28.0;
const GAP: f32 = 4.0;
/// From the window's edge.
const EDGE: f32 = 16.0;

/// Signs of the `refurnish` fork (`classicIcons.tsx`, MIT, Copyright (c) 2026 T3 Tools Inc. and
/// Copyright (c) 2026 maria-rcks). It has them from `@pierre/icons` 2.0.0-beta.6
/// (Apache-2.0, Pierre Computer Company). The terminals have the app's own sign: they can stand
/// anywhere, and the fork's shows a strip at the bottom.
macro_rules! signs {
    ($($name:ident $body:literal)*) => {$(
        static $name: Icon = Icon {
            name: concat!("corner-", stringify!($name)),
            view: 16.0,
            body: $body,
        };
    )*};
}

signs! {
    DETAILS r#"<path fill="currentColor" d="M14.25 11.375a.625.625 0 0 1 0 1.25H1.75a.625.625 0 0 1 0-1.25zM14.25 7.375a.625.625 0 0 1 0 1.25H1.75a.625.625 0 0 1 0-1.25zM14.25 3.375a.625.625 0 0 1 0 1.25H1.75a.625.625 0 0 1 0-1.25z"/>"#
    PANEL r#"<path fill="currentColor" d="M0.125 12.25V3.75C0.125 2.30025 1.30025 1.125 2.75 1.125H8.25V2.375H2.75C1.99061 2.375 1.375 2.99061 1.375 3.75V12.25C1.375 13.0094 1.99061 13.625 2.75 13.625H8.25V14.875H2.75C1.30025 14.875 0.125 13.6997 0.125 12.25ZM14.625 3.75C14.625 2.99061 14.0094 2.375 13.25 2.375H10.875V13.625H13.25C14.0094 13.625 14.625 13.0094 14.625 12.25V3.75ZM15.875 12.25C15.875 13.6997 14.6997 14.875 13.25 14.875H9.625V1.125H13.25C14.6997 1.125 15.875 2.30025 15.875 3.75V12.25Z"/>"#
    MAXIMIZE r#"<path fill="currentColor" d="M14.625 6.5C14.625 6.84518 14.3451 7.125 14 7.125C13.6548 7.125 13.375 6.84518 13.375 6.5V3.50977L9.44234 7.44238C9.19826 7.68646 8.80165 7.68646 8.55757 7.44238C8.31349 7.19831 8.31349 6.80169 8.55757 6.55762L12.4902 2.625H9.49995C9.15477 2.625 8.87495 2.34518 8.87495 2C8.87495 1.65482 9.15477 1.375 9.49995 1.375H14C14.3451 1.375 14.625 1.65482 14.625 2V6.5Z"/><path fill="currentColor" d="M1.37505 9.5C1.37505 9.15482 1.65487 8.875 2.00005 8.875C2.34523 8.875 2.62505 9.15482 2.62505 9.5V12.4902L6.55766 8.55762C6.80174 8.31354 7.19835 8.31354 7.44243 8.55762C7.68651 8.80169 7.68651 9.19831 7.44243 9.44238L3.50981 13.375H6.50005C6.84523 13.375 7.12505 13.6548 7.12505 14C7.12505 14.3452 6.84523 14.625 6.50005 14.625H2.00005C1.65487 14.625 1.37505 14.3452 1.37505 14V9.5Z"/>"#
    MINIMIZE r#"<path fill="currentColor" d="M8.37505 2.5C8.37505 2.15482 8.65487 1.875 9.00005 1.875C9.34523 1.875 9.62505 2.15482 9.62505 2.5V5.49023L13.5577 1.55762C13.8017 1.31354 14.1984 1.31354 14.4424 1.55762C14.6865 1.80169 14.6865 2.19831 14.4424 2.44238L10.5098 6.375H13.5C13.8452 6.375 14.125 6.65482 14.125 7C14.125 7.34518 13.8452 7.625 13.5 7.625H9.00005C8.65487 7.625 8.37505 7.34518 8.37505 7V2.5Z"/><path fill="currentColor" d="M7.62495 13.5C7.62495 13.8452 7.34513 14.125 6.99995 14.125C6.65477 14.125 6.37495 13.8452 6.37495 13.5V10.5098L2.44234 14.4424C2.19826 14.6865 1.80165 14.6865 1.55757 14.4424C1.31349 14.1983 1.31349 13.8017 1.55757 13.5576L5.49019 9.625H2.49995C2.15477 9.625 1.87495 9.34518 1.87495 9C1.87495 8.65482 2.15477 8.375 2.49995 8.375H6.99995C7.34513 8.375 7.62495 8.65482 7.62495 9V13.5Z"/>"#
}

/// Which of them there are now: the details, the fill.
fn shown(main: &Main) -> Option<(bool, bool)> {
    let pane = main.panel_pane()?;
    main.with_pane(pane, |main| main.pane_page().is_none())
        .filter(|there| *there)?;
    let fills = !main.is_narrow() && (main.side_pane_shown() || main.is_filled());
    Some((main.card_pane().is_some(), fills))
}

fn wide(details: bool, fills: bool) -> f32 {
    let count = 2 + u8::from(details) + u8::from(fills);
    f32::from(count) * (SIZE + GAP) - GAP
}

/// What they take of the row of tabs under them.
pub(crate) fn room(main: &Main) -> f32 {
    // The row ends short of the window's edge.
    shown(main).map_or(0.0, |(details, fills)| wide(details, fills) + 2.0 * GAP)
}

/// In a window `width` wide. `details`: those of the thread are open.
pub(crate) fn buttons(look: &Look, main: &Main, width: f32, details: bool) -> Option<El> {
    let (has_details, fills) = shown(main)?;
    let words = |name: &str, command: &str| match keys_of(main, command) {
        Some(keys) => format!("{name} ({keys})"),
        None => name.to_owned(),
    };
    let fill = fills.then(|| {
        let filled = main.is_filled();
        let (sign, name) = if filled {
            (&MINIMIZE, "Restore panel size")
        } else {
            (&MAXIMIZE, "Maximize panel")
        };
        button(look, "panel-fill", sign, name, filled)
            .help(words(name, "rightPanel.toggleMaximized"))
            .on_press(|app: &mut App, tx: &mut Tx| {
                tabs_view::act_there(app, tx, Main::toggle_panel_fill);
            })
    });
    let card = has_details.then(|| {
        let name = "Toggle thread details panel";
        button(look, "details-toggle", &DETAILS, name, details)
            .help(words("Toggle thread details", "threadPanel.toggle"))
            .on_press(|app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.toggle_card();
                    main.move_panels(tx);
                }
            })
    });
    let pane = main.panel_pane()?;
    let (place, open) = main.with_pane(pane, |main| {
        (main.terminal_place().is_some(), main.drawer_shown())
    })?;
    let name = "Toggle terminal drawer";
    let terminal = of(
        look,
        "terminal-toggle",
        &icons::TERMINAL,
        name,
        (open, place),
    );
    let terminal = if place {
        terminal
            .help(words(name, "terminal.toggle"))
            .on_press(|app: &mut App, tx: &mut Tx| {
                let server = app.shown_server().to_owned();
                app.there(&server, |main| surfaces::toggle_terminal(main, tx));
            })
    } else {
        terminal.help("Terminal drawer is unavailable")
    };
    let name = "Toggle right panel";
    let panel = button(look, "panel-toggle", &PANEL, name, main.side_pane_shown())
        .help(words(name, "rightPanel.toggle"))
        .on_press(|app: &mut App, tx: &mut Tx| {
            let server = app.shown_server().to_owned();
            app.there(&server, |main| surfaces::toggle(main, tx));
        });
    let wide = wide(has_details, fills);
    let row = row()
        .key(KEY)
        .absolute(width - EDGE - wide, 12.0)
        .size(wide, SIZE)
        .gap(GAP)
        .on_key(left::into_card)
        .children(fill)
        .children(card)
        .child(terminal)
        .child(panel);
    Some(row)
}

fn button(look: &Look, key: &'static str, sign: &'static Icon, name: &'static str, on: bool) -> El {
    of(look, key, sign, name, (on, true))
}

/// `there`: it does something here; if not, it says why.
fn of(
    look: &Look,
    key: &'static str,
    sign: &'static Icon,
    name: &'static str,
    (on, there): (bool, bool),
) -> El {
    IconButton::new(sign, name)
        .icon_size(16.0)
        .icon_color(if on { look.text } else { look.muted })
        .on(on)
        .unavailable(!there)
        .build(look.paint())
        .key(key)
        // Which sign it is, for the tests.
        .test_id(sign.name)
        .preserve_focus_on_press(true)
        .press_on_return()
        .expanded(on)
}

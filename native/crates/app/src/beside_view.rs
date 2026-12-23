//! Several servers side by side on the window: whose panes these are, and what stands where a
//! server is not there. The state is in `app/beside.rs`.

use rune::{El, Tx, col, el, icon, row, text};

use crate::app::beside::Ask;
use crate::app::{App, Main};
use crate::look::{SMALL_MEDIUM, TINY_MEDIUM};
use crate::{icons, sidebar};

/// The name of a server over the first of its panes, with a cloud while it is away, and a cross
/// that takes it off the window. None while it has the window to itself.
pub fn name(app: &App, main: &Main, dark: bool) -> Option<El> {
    if !app.side_by_side() || main.edge_pane(false) != Some(main.pane()) {
        return None;
    }
    let look = app.look(dark);
    let away = main.connection_banner();
    let name = main.environment.clone();
    let ink = if main.beside.behind {
        look.faint
    } else {
        look.muted
    };
    let cross = el()
        .key("take-off")
        .role("button")
        .focusable(true)
        .label(format!("Close the panes of {name}"))
        .help(format!("Close the panes of {name}"))
        .size(20.0, 20.0)
        .radius(6.0)
        .center()
        .hover_fill(look.hover)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_window(Ask::Off);
            }
        })
        .child(icon(&icons::CLOSE, 12.0).color(look.muted));
    let words = { away.as_ref() }.map_or_else(|| name.clone(), |away| away.title.clone());
    Some(
        row()
            .key("server-name")
            .role("note")
            .label(format!("Server {words}"))
            .help(words)
            .h(36.0)
            .pl(8.0)
            .pr(6.0)
            .gap(6.0)
            .items_center()
            .children(away.map(|_| icon(&icons::CLOUD, 14.0).color(look.waiting)))
            .child(
                // The message field says what is wrong; the tabs need the room.
                text(name)
                    .font(TINY_MEDIUM)
                    .color(ink)
                    .max_w(120.0)
                    .truncate(),
            )
            .child(cross),
    )
}

/// Where the panes of a server would be that could not be opened.
pub fn closed(app: &App, server: &str, dark: bool) -> El {
    let look = app.look(dark);
    let known = { app.machines.known.iter() }.find(|one| one.environment_id == server);
    let name = known.map_or("This server", |one| one.label.as_str());
    let (again, off) = (server.to_owned(), server.to_owned());
    col().grow(1.0).min_h(0.0).w_full().pt(44.0).child(
        col()
            .grow(1.0)
            .w_full()
            .radius(10.0)
            .fill(look.panel)
            .center()
            .gap(12.0)
            .child(icon(&icons::CLOUD, 20.0).color(look.muted))
            .child(
                text(format!("{name} is not connected"))
                    .font(SMALL_MEDIUM)
                    .color(look.muted)
                    .wrap_anywhere(),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        sidebar::button(look, "try-again", "Try again", |_, _| {}).on_press(
                            move |app: &mut App, _: &mut Tx| app.open_beside_again(&again),
                        ),
                    )
                    .child(
                        sidebar::button(look, "take-off", "Close", |_, _| {})
                            .on_press(move |app: &mut App, tx: &mut Tx| app.take_off(&off, tx)),
                    ),
            ),
    )
}

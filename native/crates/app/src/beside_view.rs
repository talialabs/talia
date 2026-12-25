//! What stands where a server is not there whose tab is shown.

use rune::{El, Tx, col, icon, row, text};

use crate::app::App;
use crate::look::SMALL_MEDIUM;
use crate::{icons, sidebar};

/// In the place of a pane whose server could not be opened, or is not yet.
pub fn closed(app: &App, server: &str, tab: &str, dark: bool) -> El {
    let look = app.look(dark);
    let known = { app.machines.known.iter() }.find(|one| one.environment_id == server);
    let name = known.map_or("This server", |one| one.label.as_str());
    let (again, off) = (server.to_owned(), vec![tab.to_owned()]);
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
                        sidebar::button(look, "close-tab", "Close", |_, _| {}).on_press(
                            move |app: &mut App, _: &mut Tx| {
                                if let Some(main) = app.main_mut() {
                                    main.drop_tabs(&off);
                                }
                            },
                        ),
                    ),
            ),
    )
}

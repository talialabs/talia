//! The list of the ways to a saved server, in its row and in its details on the map
//! (`EnvironmentRoutesList.tsx`).

use rune::{Cursor, Drag, El, Phase, Tx, col, el, icon, row, text};
use talia_native_client::Machine;

use crate::app::App;
use crate::app::ways_list::Listed;
use crate::environments_page::of_row;
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::opened::opened;
use crate::queue_view::sign;
use crate::{icons, keys, sidebar};

/// How high a way is that has nothing more to say: a drag counts in these.
const ROW: f32 = 44.0;

/// "2 routes", which shows and hides them.
pub(crate) fn toggle(look: &Look, app: &App, machine: &Machine) -> El {
    let id = machine.environment_id.clone();
    let count = app.ways_of(machine).len();
    let words = if count > 1 {
        format!("{count} routes")
    } else {
        "Routes".to_owned()
    };
    let open = app.lists_ways(&id);
    let drawn = if open {
        &icons::CHEVRON_UP
    } else {
        &icons::CHEVRON_DOWN
    };
    row()
        .key(format!("machine-routes:{id}"))
        .role("button")
        .label(format!("{words} to {}", machine.label))
        .expanded(open)
        .focusable(true)
        .press_on_return()
        .gap(2.0)
        .items_center()
        .child(text(words).font(TINY_MEDIUM).color(look.muted))
        .child(icon(drawn, 12.0).color(look.muted))
        .on_press(move |app: &mut App| app.toggle_ways(&id))
}

/// All ways to a server, the preferred one first.
pub(crate) fn list(look: &Look, app: &App, machine: &Machine, label: &str) -> El {
    let ways = app.listed_ways(machine);
    let count = ways.len();
    let asked = app.asks_to_remove_way(&machine.environment_id);
    let rows = ways.into_iter().enumerate().map(|(at, way)| {
        let asks = asked == Some(&*way.saved) && count > 1;
        one(look, &machine.environment_id, way, (at, count), asks)
    });
    col()
        .key(format!("routes:{}", machine.environment_id))
        .role("list")
        .label(format!("Routes to {label}, preferred first"))
        .children(rows)
}

fn badge(words: &str, ink: rune::Color) -> El {
    text(words.to_owned()).font(TINY_MEDIUM).color(ink)
}

fn one(look: &Look, id: &str, way: Listed, (at, count): (usize, usize), asks: bool) -> El {
    let Listed {
        saved,
        label,
        address,
        in_use,
        refused,
        unused,
    } = way;
    let several = count > 1;
    let name = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(
                    text(label.clone())
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .children(in_use.then(|| badge("In use", look.done)))
                .children(refused.then(|| badge("Sign-in refused", look.failed))),
        )
        .children({ address.as_ref() }.map(|address| {
            text(address.clone())
                .font(TINY)
                .color(look.muted)
                .truncate()
        }));
    let button = |key: &str, words: String, drawn, on: bool| {
        sign(look, drawn, on)
            .key(format!("route-{key}:{saved}"))
            .label(words.clone())
            .help(words)
            .help_above()
            .press_on_return()
    };
    let moves = |down: bool| {
        let on = if down { at + 1 < count } else { at > 0 };
        let (key, words, drawn) = match down {
            true => ("down", "down", &icons::ARROW_DOWN),
            false => ("up", "up", &icons::SEND),
        };
        let button = button(key, format!("Move {label} {words}"), drawn, on);
        let (id, saved) = (id.to_owned(), saved.clone());
        match on {
            true => button.on_press(move |app: &mut App| app.move_way(&id, &saved, down)),
            false => button.disabled(true),
        }
    };
    let removes = || {
        let (id, saved) = (id.to_owned(), saved.clone());
        button(
            "remove",
            format!("Remove {label} route"),
            &icons::CLOSE,
            true,
        )
        .on_press(move |app: &mut App| app.ask_to_remove_way(Some((&id, &saved))))
    };
    let line = row()
        .min_h(ROW)
        .gap(8.0)
        .items_center()
        .children(several.then(|| grip(look, id, &saved, &label, at)))
        .child(name)
        .children(several.then(|| moves(false)))
        .children(several.then(|| moves(true)))
        .children(several.then(removes));
    col()
        .key(format!("route:{saved}"))
        .role("listitem")
        .child(line)
        .children(help(
            look,
            id,
            &saved,
            &label,
            address.is_some(),
            refused,
            unused,
        ))
        .children(asks.then(|| question(look, id, &saved, &label, address.as_deref())))
}

/// Why a way is not used, and what helps.
fn help(
    look: &Look,
    id: &str,
    saved: &str,
    label: &str,
    has_address: bool,
    refused: bool,
    unused: Option<crate::app::server_ways::Unused>,
) -> Option<El> {
    let (words, pair) = match unused {
        Some(unused) => (unused.words, unused.pair),
        None if refused && has_address => {
            let words = "The host refused this device's sign-in. Pair this address again.";
            (words.to_owned(), true)
        }
        None => return None,
    };
    let (id, way) = (id.to_owned(), saved.to_owned());
    let button = if pair {
        of_row(
            look,
            format!("route-pair:{saved}"),
            "Pair again",
            format!("Pair {label} again"),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| app.pair_way_again(&id, Some(&way), tx))
    } else {
        of_row(
            look,
            format!("route-again:{saved}"),
            "Try again",
            format!("Try {label} again"),
        )
        .on_press(move |app: &mut App| app.begin_own_ways(&id))
    };
    let help = col()
        .pb(8.0)
        .gap(4.0)
        .items_start()
        .child(text(words).font(TINY).color(look.muted).wrap())
        .child(button);
    Some(help)
}

/// Takes a way to another of the `count` places. Escape puts it back.
fn grip(look: &Look, id: &str, saved: &str, label: &str, at: usize) -> El {
    let (id, way) = (id.to_owned(), saved.to_owned());
    el().key(format!("route-grip:{saved}"))
        .size(13.0, 26.0)
        .center()
        .role("button")
        .label(format!("Reorder {label}, position {}", at + 1))
        .help("Drag to reorder")
        .cursor(Cursor::Grab)
        .child(icon(&icons::GRIP, 13.0).color(look.muted))
        .on_drag(
            move |app: &mut App, drag: &mut Drag, _: &mut Tx| match drag.phase {
                Phase::Down => drag.data = at as f32,
                Phase::Move => {
                    let to = (drag.data + (drag.dy / ROW).round()).max(0.0);
                    app.drag_way(&id, &way, to as usize);
                }
                Phase::Up => app.let_way_go(!drag.cancelled()),
            },
        )
}

fn question(look: &Look, id: &str, saved: &str, label: &str, address: Option<&str>) -> El {
    let (id, way) = (id.to_owned(), saved.to_owned());
    col()
        .key("remove-route-question")
        .role("alertdialog")
        .label("Remove route")
        .on_escape(|app: &mut App, _: &mut Tx| app.ask_to_remove_way(None))
        .mb(8.0)
        .padding(10.0)
        .gap(6.0)
        .radius(8.0)
        .fill(look.raised)
        .child(
            text(format!("Remove {label} route?"))
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap(),
        )
        .children(address.map(|address| {
            text(address.to_owned())
                .font(TINY)
                .color(look.muted)
                .wrap_anywhere()
        }))
        .child(
            row()
                .gap(6.0)
                .child(opened(
                    sidebar::button(look, "remove-route-cancel", "Cancel", |app, _| {
                        app.ask_to_remove_way(None);
                    })
                    .role("button")
                    .label("Cancel")
                    .focusable(true)
                    .press_on_return(),
                    "remove-route-cancel",
                ))
                .child(
                    of_row(
                        look,
                        "remove-route-confirm".to_owned(),
                        "Remove",
                        format!("Remove {label} route"),
                    )
                    .on_press(keys::meant(move |app, tx| app.remove_way(&id, &way, tx))),
                ),
        )
}

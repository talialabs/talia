//! The list of the ways to a saved server, in its row and in its details on the map
//! (`EnvironmentRoutesList.tsx`).
//!
//! What acts at once takes no second of two quick presses at one place: a route that goes, or one that
//! is moved, brings the next to where the pointer is.

use rune::{Cursor, Drag, El, Icon, Phase, Tx, col, el, icon, row, text};
use talia_native_client::Machine;
use talia_native_client::http::WITHOUT_CONNECT;
use talia_native_client::routes::RISK;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::dialog::Question;

use crate::app::App;
use crate::app::ways_list::{Direct, Listed, NotEncrypted, own_of};
use crate::environments::address_line;
use crate::environments_page::of_row;
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::{icons, keys};

/// How high a way is that has nothing more to say: a drag counts in these.
const ROW: f32 = 44.0;

/// Where the words of a way begin, behind its grip.
/// It is where the machine's name begins.
const INSIDE: f32 = 28.0;

/// "2 routes", which shows and hides them.
pub(crate) fn toggle(look: &Look, app: &App, machine: &Machine) -> El {
    let id = machine.environment_id.clone();
    let count = app.count_ways(machine);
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
    let label = format!("{words} to {}", machine.label);
    Button::new(words)
        .variant(Variant::GhostMuted)
        .size(Size::Micro)
        .trailing(drawn)
        .build(look.paint())
        .key(format!("machine-routes:{id}"))
        .label(label)
        .expanded(open)
        .on_press(move |app: &mut App| app.toggle_ways(&id))
        .press_on_return()
}

fn sign(look: &Look, drawn: &'static Icon, name: String, on: bool) -> El {
    IconButton::new(drawn, name)
        .variant(Variant::GhostMuted)
        .size(Square::Xs)
        .icon_size(13.0)
        .disabled(!on)
        .build(look.paint())
}

/// The room of a button, so that those of all ways stand below each other.
fn no_button() -> El {
    let side = Square::Xs.bounds().high;
    el().size(side, side)
}

/// All ways to a server, the preferred one first.
pub(crate) fn list(look: &Look, app: &App, machine: &Machine, label: &str) -> El {
    let ways = app.listed_ways(machine);
    let count = ways.len();
    let own = own_of(&ways);
    let rows = ways.into_iter().enumerate().map(|(at, way)| {
        let goes = way.goes(own);
        one(look, &machine.environment_id, way, (at, count), goes)
    });
    let list = col()
        .key(format!("routes:{}", machine.environment_id))
        .role("list")
        .label(format!("Routes to {label}, preferred first"))
        .children(rows);
    col()
        .key(format!("ways:{}", machine.environment_id))
        .gap(4.0)
        .items_start()
        .child(list.w_full())
        .children({ taken_away(look, app, machine).into_iter() }.map(|one| one.pl(INSIDE)))
        .child(
            row()
                .key("ways-add")
                .pl(INSIDE)
                .child(add(look, &machine.environment_id, label)),
        )
}

/// The addresses that the machine tells over SSH and that the person took away: what gives each back.
fn taken_away(look: &Look, app: &App, machine: &Machine) -> Vec<El> {
    let id = &machine.environment_id;
    let one = |(address, label): (String, String)| {
        let to = (id.clone(), address.clone());
        let button = behind_words("Use again")
            .build(look.paint())
            .key(format!("route-again:{address}"))
            .label(format!("Use {label} again"))
            .on_press(keys::meant(move |app, _| app.use_way_again(&to.0, &to.1)))
            .press_on_return();
        said_with(look, format!("{label} was removed."), Some(button))
            .key(format!("route-removed:{address}"))
    };
    app.removed_ways(machine).into_iter().map(one).collect()
}

/// "Add route": the pairing page, for one more way to this machine.
fn add(look: &Look, id: &str, label: &str) -> El {
    let to = id.to_owned();
    Button::new("Add route")
        .variant(Variant::GhostMuted)
        .size(Size::Xs)
        .icon(&icons::PLUS)
        .build(look.paint())
        .key(format!("add-route:{id}"))
        .label(format!("Add a route to {label}"))
        .on_press(move |app: &mut App| app.add_route(&to))
        .press_on_return()
}

/// The button at the end of what is said below a way ([`said_with`]).
fn behind_words(words: &str) -> Button {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Micro)
}

fn badge(words: &str, ink: rune::Color) -> El {
    text(words.to_owned()).font(TINY_MEDIUM).color(ink)
}

/// `at`: its place among so many. `goes`: it can be taken away.
fn one(look: &Look, id: &str, way: Listed, (at, count): (usize, usize), goes: bool) -> El {
    let Listed {
        saved,
        label,
        address,
        in_use,
        refused,
        unused,
        own,
        paired,
        direct,
        given: _,
        takes_along: _,
        note: hint,
        unencrypted,
    } = way;
    let several = count > 1;
    let came = if paired {
        "paired directly"
    } else {
        "found automatically"
    };
    let note = match &unencrypted {
        _ if own => None,
        // The question below says so.
        Some(one) if one.asks && !one.allowed => None,
        Some(_) => Some(format!("{came}, not encrypted")),
        None => Some(came.to_owned()),
    };
    let question_of_use = { unencrypted.as_ref() }
        .filter(|one| one.asks)
        .map(|one| use_or_not(look, id, &saved, &label, one));
    let said = match unused {
        Some(unused) => Some((unused.words, Some(unused.pair))),
        None if refused && own && address.is_some() => {
            let words = "The host refused this device's sign-in. Pair this address again.";
            Some((words.to_owned(), Some(true)))
        }
        // While it can be paired once more, the button for that is beside it.
        None if refused && paired && direct == Direct::No => {
            let words = "The host refused this device's sign-in. Remove this route, or connect \
                         through Talia Connect and pair it again.";
            Some((words.to_owned(), None))
        }
        None => hint.map(|hint| (hint.to_owned(), None)),
    };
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
        .children(address.map(|address| {
            let whole = match &note {
                Some(note) => format!("{address} · {note}"),
                None => address.clone(),
            };
            let key = format!("route-address:{saved}");
            let shown = address_line(look, key, address, note.as_deref());
            if paired {
                let until = "Removed when you sign out of Talia Connect or switch accounts.";
                shown.help(whole).help_row(until)
            } else {
                shown
            }
        }));
    let button = |key: &str, words: String, drawn, on: bool| {
        sign(look, drawn, words.clone(), on)
            .key(format!("route-{key}:{saved}"))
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
            true => button.on_press(keys::meant(move |app, _| app.move_way(&id, &saved, down))),
            false => button,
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
        // One way alone has no grip before it.
        .pl(if several { 0.0 } else { INSIDE })
        .gap(8.0)
        .items_center()
        .children(several.then(|| grip(look, id, &saved, at)))
        .child(name)
        .children(pair_directly(look, id, &saved, &label, direct))
        .children(several.then(|| moves(false)))
        .children(several.then(|| moves(true)))
        // What the server tells itself would be told again, but for what it gave over SSH. The room
        // stays.
        .children(several.then(|| if goes { removes() } else { no_button() }));
    col()
        .key(format!("route:{saved}"))
        .role("listitem")
        .child(line)
        .children(said.map(|(words, pair)| {
            let said = match pair {
                Some(pair) => help(look, id, &saved, &label, words, pair),
                None => said_with(look, words, None),
            };
            said.pl(INSIDE)
        }))
        .children(question_of_use.map(|one| one.pl(INSIDE)))
}

/// "Pair directly", at an address that the server told itself.
fn pair_directly(look: &Look, id: &str, saved: &str, label: &str, direct: Direct) -> Option<El> {
    let words = match direct {
        Direct::No => return None,
        Direct::Can | Direct::Waits | Direct::Out => "Pair directly",
        Direct::Now => "Pairing…",
    };
    let (id, way) = (id.to_owned(), saved.to_owned());
    let button = Button::new(words)
        .variant(Variant::GhostMuted)
        .size(Size::Micro)
        .disabled(direct != Direct::Can)
        .help(match direct {
            Direct::Out => WITHOUT_CONNECT,
            _ => {
                "Pair this address so it keeps working without Talia Connect. The host lists this \
                 device under Sharing & access."
            }
        })
        .build(look.paint())
        .key(format!("route-direct:{saved}"))
        .label(format!("Pair {label} directly"))
        .help_above()
        .press_on_return();
    Some(match direct {
        Direct::Can => button.on_press(keys::meant(move |app, _| app.pair_directly(&id, &way))),
        _ => button,
    })
}

/// The question whether the addresses of a server at home are used that nothing encrypts, or how the
/// yes is taken back.
fn use_or_not(look: &Look, id: &str, saved: &str, label: &str, one: &NotEncrypted) -> El {
    let yes = !one.allowed;
    let words = match yes {
        true => format!("Found at home, not encrypted. {RISK}"),
        false => RISK.to_owned(),
    };
    let (press, name) = if yes {
        ("Use it", format!("Use {label} without encryption"))
    } else {
        (
            "Stop using it",
            format!("Stop using {label} without encryption"),
        )
    };
    let id = id.to_owned();
    let button = behind_words(press)
        .build(look.paint())
        .key(format!("route-unencrypted:{saved}"))
        .label(name)
        .on_press(keys::meant(move |app, _| app.use_unencrypted(&id, yes)))
        .press_on_return();
    said_with(look, words, Some(button))
}

fn said_with(look: &Look, words: String, button: Option<El>) -> El {
    col()
        .pb(8.0)
        .gap(4.0)
        .items_start()
        .child(text(words).font(TINY).color(look.muted).wrap())
        .children(button)
}

/// Why a way is not used, and what helps.
fn help(look: &Look, id: &str, saved: &str, label: &str, words: String, pair: bool) -> El {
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
    said_with(look, words, Some(button))
}

/// Takes a way to another of the places. Escape puts it back. It is for the pointer alone: with the
/// keys and for what reads the screen aloud there are "Move up" and "Move down".
fn grip(look: &Look, id: &str, saved: &str, at: usize) -> El {
    let (id, way) = (id.to_owned(), saved.to_owned());
    el().key(format!("route-grip:{saved}"))
        .size(INSIDE - 8.0, 24.0)
        .center()
        .child(icon(&icons::GRIP, 13.0).color(look.muted))
        .help("Drag to reorder")
        .cursor(Cursor::Grab)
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

/// The question that is open before a way is taken away.
pub(crate) fn removing(app: &App, look: &Look) -> Option<El> {
    let (machine, way) = app.way_to_remove()?;
    let id = machine.environment_id.clone();
    // A screen hears of a new name before the list is read again.
    let to = { app.screen_of(&id) }.map_or(&machine.label, |one| &one.environment);
    // The web app names no machine here, and its dialog lies over the list as ours does.
    let words = match (way.takes_along, way.address) {
        (Some(others), _) => format!("A route to {to}. {others}"),
        (None, Some(address)) => format!("A route to {to}: {address}"),
        (None, None) => format!("A route to {to}."),
    };
    let saved = way.saved;
    let title = format!("Remove {} route?", way.label);
    let keep = |app: &mut App| app.ask_to_remove_way(None);
    let remove = keys::act("remove-route-confirm", "Remove", move |app, tx| {
        app.remove_way(&id, &saved, tx);
    });
    let no = ("remove-route-cancel", "Cancel");
    let over = "remove-route-over";
    Some(
        Question::new(over, "remove-route-question", title, keep, no)
            .words(words)
            .act(remove.variant(Variant::DestructiveOutline))
            .build(look.paint()),
    )
}

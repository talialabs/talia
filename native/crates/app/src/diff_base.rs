//! The list behind "vs main": what the branch's changes are counted against.

use rune::{El, Key, KeyEvent, Tx, el, icon};
use talia_native_client::changes::base::Choice as Base;
use talia_native_parts::menu::Row;
use talia_native_parts::searched::{Choice, Fits, Searched};
use talia_native_parts::switch::{Size, Switch};

use crate::app::changes::Menu;
use crate::app::{App, Main};
use crate::icons;
use crate::left::Left as _;
use crate::look::Look;
use crate::pane_view;

/// The key of the list. What is in it has keys that begin with this.
const LIST: &str = "diff-against";

/// The button that opens it.
pub(crate) const BUTTON: &str = "diff-base";

/// The line that leaves the choice to the server.
const AUTOMATIC: &str = "auto";

/// How wide the list is (`w-72`).
const WIDE: f32 = 288.0;

fn id_of(base: &Base) -> String {
    format!("ref:{}", base.label)
}

/// What stands in the column "Remote": a switch where there is a branch of each kind.
fn remote(look: &Look, base: &Base, chosen: Option<&str>) -> Option<El> {
    let other = base.remote.as_ref()?;
    let Some(local) = &base.local else {
        let only = el().help("Remote only");
        return Some(only.child(icon(&icons::CHECK, 12.0).color(look.muted)));
    };
    let on = chosen == Some(other.as_str());
    let next = if on { local.clone() } else { other.clone() };
    let turn = Switch::new(on)
        .size(Size::Tiny)
        .build(look.paint())
        .key("remote")
        .preserve_focus_on_press(true)
        .label(format!("Use remote version of {}", base.label))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            // So that the changes before it dim only after a moment.
            tx.animated();
            if let Some(main) = app.main_mut() {
                main.set_diff_base(Some(next.clone()));
            }
        });
    Some(turn)
}

fn line(look: &Look, base: &Base, chosen: Option<&str>) -> Choice {
    let on = chosen == Some(base.value(chosen));
    let row = Row::check(base.label.clone(), on);
    let row = match remote(look, base, chosen) {
        Some(end) if base.local.is_none() => row.heard("Remote only").end(end),
        Some(end) => row.end(end),
        None => row,
    };
    let row = Choice::new(id_of(base), row).begins(on);
    // The web app finds a branch by the name of its remote one, too.
    row.also(base.remote.clone().unwrap_or_default())
}

fn close(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.close_bases();
    }
}

/// Down and Up on the button open the list, as a press does.
pub(crate) fn opens(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let plain = !(mods.shift || mods.cmd || mods.ctrl || mods.alt || mods.logo);
    let ours = plain && matches!(event.key, Key::Down | Key::Up);
    let main = app.main_mut();
    let main = main.filter(|main| main.diff().menu != Some(Menu::Base));
    // A key that is held down opens it once.
    if let Some(main) = main.filter(|_| ours && !tx.key_repeat()) {
        main.open_diff_menu(Menu::Base);
    }
    ours
}

/// The list, under the button, and what closes it on a press beside it.
pub(crate) fn list(look: &Look, main: &Main) -> Vec<El> {
    let chosen = main.chosen_diff_base();
    let bases = main.base_choices();
    let none = if bases.is_none() {
        "Loading refs..."
    } else {
        "No matching refs."
    };
    let automatic = Row::check("Automatic", chosen.is_none());
    let automatic = Choice::new(AUTOMATIC, automatic).begins(chosen.is_none());
    let bases = bases.unwrap_or_default();
    let choices = [automatic.unsearched()]
        .into_iter()
        .chain(bases.iter().map(|base| line(look, base, chosen)))
        .collect();
    let pane = main.pane();
    let thread = main.thread_id().unwrap_or_default().to_owned();
    // The row round the button, which names the pane too: another one can have such a button.
    let button = pane_view::way_back(main, BUTTON);
    let list = Searched::new(LIST, "Comparison target", choices, move |app: &mut App| {
        app.bases_of(pane, &thread)
    })
    .hint("Search refs...")
    .named("Search refs")
    .none(none)
    .columns("Branch", "Remote")
    // Each of its names by itself (`filterBaseRefChoices`).
    .fits(Fits {
        apart: true,
        ..Fits::default()
    })
    .wide(WIDE)
    .tab_inside()
    .owned(move |row| pane_view::own(pane, row))
    .on_typed(|app: &mut App, _| {
        if let Some(main) = app.main_mut() {
            main.search_bases();
        }
    })
    .on_close(|app: &mut App, tx| {
        close(app);
        let ring = tx.by_keys();
        if let Some(main) = app.main() {
            pane_view::focus_now(main, tx, BUTTON, ring);
        }
    })
    .on_take(|app, id, tx| {
        // As at the switch.
        tx.animated();
        let Some(main) = app.main_mut() else { return };
        if id == AUTOMATIC {
            main.set_diff_base(None);
            return;
        }
        let bases = main.base_choices().unwrap_or_default();
        if let Some(base) = bases.iter().find(|base| id_of(base) == id) {
            let base = base.value(main.chosen_diff_base()).to_owned();
            main.set_diff_base(Some(base));
        }
    });
    let search = &main.diff().bases;
    // "Automatic" stands alone over it. Once something is typed it is said in place of the rows.
    let list = if bases.is_empty() && search.query().is_empty() {
        list.said(none)
    } else {
        list
    };
    let [beside, list] = list.build(look.paint(), search, &button);
    vec![beside, list.closes_when_left(close)]
}

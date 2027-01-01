//! A model that a setting has: the model's button and the one of its options beside it, which open
//! the same two lists as the message field's.

use std::rc::Rc;

use rune::{Align, El, HasPopup, Side, Tx, icon};
use rune_kit::{Select, SelectOption};
use talia_native_client::catalog::{self, Catalog};
use talia_native_client::wire::ModelSelection;
use talia_native_parts::popover;

use crate::app::model_picker::{Part, Place, Take, Whose};
use crate::app::{App, Main};
use crate::choose::{EFFORT, WIDE, scrolled, tag};
use crate::look::Look;
use crate::model_picker_view::{self, SEARCH, may_close};
use crate::settings_page::outlined;
use crate::{agent_sign, icons, model_options_view};

/// What a place does that keeps its model in the setting `key`, for the project the page is about.
pub(crate) fn saves(key: &'static str) -> Take {
    Box::new(move |main, model| main.change_scoped(key, catalog::selection(&model)))
}

/// The buttons of a place, and into `layer` the list that one of them has open. `catalog` and
/// `chosen` are what [`Place::read`] answers now.
pub(crate) fn controls(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    place: Place,
    catalog: &Catalog,
    chosen: Option<&ModelSelection>,
) -> Vec<El> {
    let place = Rc::new(place);
    let mut controls = vec![model(look, main, &place, catalog, chosen)];
    controls.extend(chosen.and_then(|one| options(look, main, &place, catalog, one)));
    let open = main.picking().filter(|one| main.picks_in(&place, one.part));
    // The options can go while their list is open: another window chose another model.
    if let Some(picking) = open.filter(|one| one.part == Part::Model || controls.len() > 1) {
        layer.push(list(look, main, &place, picking.part));
    }
    controls
}

/// A button without its words, which opens a list or closes it.
fn button(main: &Main, place: &Rc<Place>, part: Part) -> Select {
    let open = main.picks_in(place, part);
    let place = Rc::clone(place);
    Select::options(place.key(part).to_owned(), Vec::<SelectOption>::new())
        .label(name(&place, part))
        .open(open)
        .on_toggle_tx(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut()
                && main.toggle_place(&place, part)
            {
                begin(main, tx);
            }
        })
}

fn name(place: &Place, part: Part) -> &'static str {
    match part {
        Part::Model => place.name,
        Part::Options => "Effort",
    }
}

/// `drawn` with what it opens, and with all it says where its words say less.
fn told(drawn: El, key: &str, words: &str, said: String) -> El {
    let drawn = drawn
        .has_popup(HasPopup::Menu)
        .controls(format!("{key}-content"));
    if said == words {
        drawn
    } else {
        drawn.help(said.clone()).a11y_value(said)
    }
}

/// The model by the name it has in a thread, with the sign of its account.
fn model(
    look: &Look,
    main: &Main,
    place: &Rc<Place>,
    catalog: &Catalog,
    chosen: Option<&ModelSelection>,
) -> El {
    let button = button(main, place, Part::Model);
    let Some(one) = chosen else {
        let button = button.current_label(Some(place.unset));
        let drawn = outlined(look, button.trigger(&look.kit));
        return told(drawn, &place.model, place.unset, place.unset.to_owned());
    };
    // One whose provider is not there is still said by its name.
    let entry = catalog.list.provider(&one.instance_id);
    let shown = entry.map(|_| catalog.shown(one));
    let unavailable = shown.as_ref().is_some_and(|shown| shown.unavailable);
    let words = shown.map_or_else(
        || main.model_name(one).to_owned(),
        |shown| shown.words.into_owned(),
    );
    let mut said = words.clone();
    if unavailable {
        said.push_str(" (Unavailable)");
    }
    let (sign, account) = match entry {
        Some(entry) => agent_sign::of_entry(look, main, entry, 14.0),
        None => (
            agent_sign::of_agent(
                look,
                main,
                Some(&one.instance_id),
                agent_sign::driver(main, &one.instance_id),
                14.0,
            ),
            agent_sign::account(main, &one.instance_id),
        ),
    };
    if let Some(account) = &account {
        said = format!("{said}, {}", account.name);
    }
    let button = button
        .current_label(Some(words.clone()))
        .leading(agent_sign::beside(look, sign, account, look.window));
    let button = if unavailable {
        button.trailing(tag(look, "Unavailable"))
    } else {
        button
    };
    let drawn = outlined(look, button.trigger(&look.kit));
    told(drawn, &place.model, &words, said)
}

/// The options of the model, in words. None where it has none.
fn options(
    look: &Look,
    main: &Main,
    place: &Rc<Place>,
    catalog: &Catalog,
    one: &ModelSelection,
) -> Option<El> {
    let key = place.options?;
    let said = model_options_view::said(catalog, one, "", false)?;
    let words = said.words.join(" ");
    let sign = |of| icon(of, 13.0).color(look.muted);
    let button = button(main, place, Part::Options)
        .current_label(Some(words.clone()))
        .leading(sign(&icons::GAUGE));
    let button = if said.ultracode {
        button.trailing(sign(&icons::WORKFLOW))
    } else {
        button
    };
    let drawn = outlined(look, button.trigger(&look.kit));
    Some(told(drawn, key, &words, said.detail))
}

/// Gives the keyboard to the list that opened: to its search, or to the chosen option.
fn begin(main: &Main, tx: &mut Tx) {
    let key = main.picking().and_then(|picking| match picking.part {
        Part::Model => Some(SEARCH.to_owned()),
        Part::Options => {
            let open = main.open_models(Whose::Place)?;
            model_options_view::first_line(&open.catalog, open.chosen.as_deref()?, "")
        }
    });
    if let Some(key) = key {
        tx.focus_when_shown(key, false);
    }
}

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        may_close(main, Whose::Place, tx, Main::close_choice);
    }
}

fn list(look: &Look, main: &Main, place: &Place, part: Part) -> El {
    let key = place.key(part);
    let at = popover::At {
        anchor: format!("{key}-trigger").into(),
        side: Side::Bottom,
        align: Align::Start,
    };
    let panel = popover::popover::<App>(look.paint(), at, "menu")
        .key(format!("{key}-content"))
        .label(name(place, part))
        // The keyboard stays in it, as in every list of the settings.
        .modal_tx(true, close);
    match part {
        Part::Model => {
            let list = model_picker_view::view(look, main, Whose::Place);
            panel.w(WIDE).child(list)
        }
        Part::Options => {
            let rows = main.open_models(Whose::Place).and_then(|open| {
                let chosen = open.chosen.as_deref()?;
                let whose = Whose::Place;
                let rows = model_options_view::rows(look, main, whose, &open.catalog, chosen, "");
                Some(rows)
            });
            let rows = rows.unwrap_or_default();
            panel.w(EFFORT).focus_group().child(scrolled(look, rows))
        }
    }
}

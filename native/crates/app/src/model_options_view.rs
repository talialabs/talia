//! The open list of a model's options: the message field's, and that of a setting that has a model
//! of its own.

use rune::{El, col, el, icon, row, text};
use talia_native_client::catalog::{Catalog, Trait, chosen};
use talia_native_client::effort_button::{self, Said, Typed};
use talia_native_client::wire::ModelSelection;

use crate::app::Main;
use crate::app::model_picker::Whose;
use crate::choose::{heading, tag, takes};
use crate::icons;
use crate::look::{Look, TINY, TINY_MEDIUM};

const ULTRATHINK_IN_TEXT: &str =
    "Your prompt contains \"ultrathink\" in the text. Remove it to change this option.";

/// What the button of the options says: the effort with the speed and Ultracode; of a model that is
/// unavailable, what was chosen. None for a model without options. `words`: the message in the
/// field, which a setting has not. `as_bars`: the levels are drawn.
pub(crate) fn said(
    catalog: &Catalog,
    selection: &ModelSelection,
    words: &str,
    as_bars: bool,
) -> Option<Said> {
    match catalog.shown(selection).model {
        Some(model) => effort_button::said(model, selection, words, as_bars),
        None => {
            let saved = catalog.saved(selection)?;
            Some(effort_button::said_of_saved(&saved, selection))
        }
    }
}

fn line_key(id: &str, label: &str) -> String {
    format!("option:{id}:{label}")
}

/// The key of the line the keyboard begins at: the chosen one, else the first that can be taken.
pub(crate) fn first_line(
    catalog: &Catalog,
    selection: &ModelSelection,
    words: &str,
) -> Option<String> {
    let model = catalog.shown(selection).model?;
    let typed = effort_button::typed(model, words);
    let ruled = |one: &Trait| typed.filter(|(ruled, _)| *ruled == one);
    // None of the choices of a list that is locked can have the keyboard.
    let one = { model.traits.iter() }.find(|one| !matches!(ruled(one), Some((_, Typed::Body))))?;
    let set = chosen(selection, one).filter(|_| ruled(one).is_none());
    let set = set.or_else(|| one.offered().next())?;
    Some(line_key(&one.id, &set.label))
}

/// The lists of the model's options, one under the other.
pub(crate) fn rows(
    look: &Look,
    main: &Main,
    whose: Whose,
    catalog: &Catalog,
    selection: &ModelSelection,
    words: &str,
) -> Vec<El> {
    let mut rows = Vec::new();
    let shown = catalog.shown(selection);
    let traits = shown.model.map_or(&[][..], |model| &model.traits);
    let typed = { shown.model }.and_then(|model| effort_button::typed(model, words));
    // What was chosen for a model that is unavailable is only told.
    let saved = catalog.saved(selection);
    for one in saved.iter().flat_map(|model| &model.traits) {
        rows.push(heading(look, &one.label));
        let choice = chosen(selection, one);
        rows.extend(choice.map(|choice| {
            note(look, &choice.label)
                .key(format!("saved:{}", one.id))
                .role("menuitemradio")
                .label(choice.label.clone())
                .checked(true)
                .disabled(true)
        }));
    }
    for one in traits {
        rows.push(heading(look, &one.label));
        let typed = typed.filter(|(ruled, _)| *ruled == one);
        let locked = typed.is_some_and(|(_, place)| place == Typed::Body);
        if locked {
            rows.push(note(look, ULTRATHINK_IN_TEXT));
        }
        let set = chosen(selection, one).filter(|_| typed.is_none());
        for choice in one.offered() {
            let (id, value) = (one.id.clone(), choice.value.clone());
            let on = set.is_some_and(|set| set.value == choice.value);
            let key = line_key(&id, &choice.label);
            if locked {
                rows.push(off(look, key, &choice.label));
                continue;
            }
            // A switch has no usual side (`TraitsMenuContent`).
            let usual = one.select && choice.is_default;
            let words = (choice.label.as_str(), usual);
            rows.push(item(look, main, whose, key, words, on, move |main| {
                main.take_option(whose, &id, value.clone());
            }));
        }
    }
    rows
}

/// One choice of a list. `usual`: the one that counts while none is chosen, which says so.
fn item(
    look: &Look,
    main: &Main,
    whose: Whose,
    key: String,
    (words, usual): (&str, bool),
    on: bool,
    choose: impl Fn(&mut Main) + 'static,
) -> El {
    let line = row()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .children(usual.then(|| tag(look, "Default")))
        .child(el().grow(1.0))
        .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text)));
    let line = takes(look, main, whose, line, (key, words), on, choose);
    if usual {
        line.description("Default")
    } else {
        line
    }
}

/// One choice of a list that cannot be taken now.
fn off(look: &Look, key: String, words: &str) -> El {
    row()
        .key(key)
        .role("menuitemradio")
        .label(words.to_owned())
        .checked(false)
        .disabled(true)
        .h(28.0)
        .px(8.0)
        .items_center()
        .opacity(0.5)
        .child(
            text(words.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .grow(1.0),
        )
}

/// Why the choices under a heading cannot be taken.
fn note(look: &Look, words: &str) -> El {
    col().px(8.0).pb(6.0).child(
        text(words.to_owned())
            .font(TINY)
            .color(look.muted)
            .wrap()
            .min_w(0.0),
    )
}

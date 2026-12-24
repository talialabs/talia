//! The list behind "vs main": what the branch's changes are counted against.

use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::changes::base::Choice;

use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};

/// The width of the column of remote switches.
const REMOTE: f32 = 52.0;

fn edit<'a>(app: &'a mut App, thread: &str) -> &'a mut TextEdit {
    let field = match &mut app.screen {
        Screen::Main(main) => main.changes.base_search_of(thread),
        Screen::Pairing(_) => None,
    };
    field.unwrap_or(&mut app.nowhere)
}

/// Escape closes the list; the field would only give up the keyboard. Down goes to its lines.
fn escape(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Down {
        tx.focus_next_in("diff-menu", true);
        return true;
    }
    let main = app.main_mut().filter(|_| event.key == Key::Escape);
    main.is_some_and(|main| main.diff_mut().menu.take().is_some())
}

fn typed(app: &mut App, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.search_bases();
    }
}

/// A line of the list.
fn line(look: &Look, key: String, label: &str, on: bool, base: Option<String>) -> El {
    row()
        .key(key)
        .role("menuitemradio")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(label.to_owned())
        .checked(on)
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .radius(7.0)
        .items_center()
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.choose_diff_base(base.clone());
            }
        })
        .child(
            el().w(14.0)
                .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text))),
        )
        .child(
            text(label.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
}

/// What stands in the column "Remote": a switch where there is a branch of each kind.
fn remote(look: &Look, choice: &Choice, chosen: Option<&str>) -> El {
    let column = row().w(REMOTE).justify_end();
    let (Some(local), Some(other)) = (&choice.local, &choice.remote) else {
        return match &choice.remote {
            Some(_) => column.child(
                el().label("Remote only")
                    .child(icon(&icons::CHECK, 12.0).color(look.muted)),
            ),
            None => column,
        };
    };
    let on = chosen == Some(other.as_str());
    let next = if on { local.clone() } else { other.clone() };
    let knob = el()
        .size(10.0, 10.0)
        .radius(5.0)
        .fill(if on { look.panel } else { look.muted });
    let track = row()
        .key("remote")
        .role("switch")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(format!("Use remote version of {}", choice.label))
        .checked(on)
        .w(24.0)
        .h(14.0)
        .px(2.0)
        .radius(7.0)
        .items_center()
        .border(1.0, look.edge)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_diff_base(Some(next.clone()));
            }
        });
    let track = if on {
        track.justify_end().fill(look.working)
    } else {
        track
    };
    column.child(track.child(knob))
}

/// The rows of the list, under its search field.
pub fn rows(look: &Look, main: &Main) -> Vec<El> {
    let thread = main.thread_id().unwrap_or_default().to_owned();
    let field = TextInput::new(&main.diff().base_search)
        .label("Search refs")
        .placeholder("Search refs...")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(move |app: &mut App| edit(app, &thread))
        .on_input_selection(typed)
        .build(&look.kit)
        .key("base-search")
        .on_key_preview(escape)
        .radius(7.0);
    let mut rows = vec![field];
    let chosen = main.chosen_diff_base();
    if main.diff().base_search.text.trim().is_empty() {
        rows.push(line(
            look,
            "base-auto".to_owned(),
            "Automatic",
            chosen.is_none(),
            None,
        ));
    }
    let said = |words: &str| {
        col()
            .key("base-said")
            .px(8.0)
            .py(6.0)
            .child(text(words.to_owned()).font(TINY).color(look.muted))
    };
    match main.base_choices() {
        None => rows.push(said("Loading refs...")),
        Some(choices) if choices.is_empty() => rows.push(said("No matching refs.")),
        Some(choices) => {
            let head = |words: &str| text(words.to_owned()).font(TINY).color(look.muted);
            rows.push(
                row()
                    .key("base-head")
                    .h(20.0)
                    .px(8.0)
                    .items_center()
                    .child(el().w(22.0))
                    .child(head("Branch").grow(1.0))
                    .child(head("Remote")),
            );
            rows.extend(choices.iter().map(|choice| {
                let value = choice.value(chosen);
                let key = format!("base:{}", choice.label);
                let on = chosen == Some(value);
                line(look, key, &choice.label, on, Some(value.to_owned()))
                    .child(remote(look, choice, chosen))
            }));
        }
    }
    rows
}

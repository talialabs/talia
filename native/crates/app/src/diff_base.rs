//! The list behind "vs main": what the branch's changes are counted against.

use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::changes::base::Choice;

use crate::app::changes::Menu;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TINY_MEDIUM};
use crate::pane_view;

/// The width of the column of remote switches.
const REMOTE: f32 = 52.0;

fn edit<'a>(app: &'a mut App, thread: &str) -> &'a mut TextEdit {
    let field = match &mut app.screen {
        Screen::Main(main) => main.changes.base_search_of(thread),
        Screen::Pairing(_) => None,
    };
    field.unwrap_or(&mut app.nowhere)
}

/// The key of the line that leaves the choice to the server.
const AUTOMATIC: &str = "base-auto";

/// The key of a choice's line.
fn key_of(choice: &Choice) -> String {
    format!("base:{}", choice.label)
}

/// The lines that can be taken, in the order shown: the key of each, and what it compares with.
fn takeable(main: &Main) -> Vec<(String, Option<String>)> {
    let typed = !main.diff().base_search.text.trim().is_empty();
    let chosen = main.chosen_diff_base();
    let choices = main.base_choices().unwrap_or_default();
    (!typed)
        .then(|| (AUTOMATIC.to_owned(), None))
        .into_iter()
        .chain({ choices.iter() }.map(|one| (key_of(one), Some(one.value(chosen).to_owned()))))
        .collect()
}

/// The line Return takes (`autoHighlight`): where the arrows stand, else the first of what the
/// typed words leave, else the chosen one.
fn lit(main: &Main, lines: &[(String, Option<String>)]) -> Option<usize> {
    let diff = main.diff();
    let stands = diff.base_lit.as_deref();
    let stands = stands.and_then(|key| lines.iter().position(|(line, _)| line == key));
    stands.or_else(|| {
        if !diff.base_search.text.trim().is_empty() {
            return (!lines.is_empty()).then_some(0);
        }
        let chosen = main.chosen_diff_base();
        lines.iter().position(|(_, base)| base.as_deref() == chosen)
    })
}

/// The keys of the search field. Escape closes the list; the field would only give up the
/// keyboard. The arrows go from line to line, round its ends, and Return takes the one that is lit.
fn list_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let open = |main: &&mut Main| main.diff().menu == Some(Menu::Base);
    let Some(main) = app.main_mut().filter(open) else {
        return false;
    };
    if event.key == Key::Escape {
        return main.diff_mut().menu.take().is_some();
    }
    let held = event.mods.cmd || event.mods.ctrl || event.mods.alt || event.mods.shift;
    if held || !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let mut lines = takeable(main);
    let at = lit(main, &lines);
    if event.key == Key::Enter {
        if let Some(at) = at {
            let (_, base) = lines.swap_remove(at);
            main.choose_diff_base(base);
            // The field goes with the list.
            pane_view::focus(main, tx, "diff-base");
        }
        return true;
    }
    let last = lines.len().saturating_sub(1);
    let next = match (event.key == Key::Down, at) {
        (true, Some(at)) if at < last => at + 1,
        (true, _) => 0,
        (false, Some(at)) if at > 0 => at - 1,
        (false, _) => last,
    };
    if let Some((line, _)) = lines.get(next) {
        main.diff_mut().base_lit = Some(line.clone());
        tx.scroll_into_view_in("diff-menu", line.clone());
    }
    true
}

fn typed(app: &mut App, _: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.search_bases();
    }
}

/// A line of the list; `lit` is the key of the one Return takes.
fn line(
    look: &Look,
    key: String,
    label: &str,
    on: bool,
    base: Option<String>,
    lit: Option<&str>,
) -> El {
    let line = row();
    let line = if lit == Some(key.as_str()) {
        line.fill(look.hover)
    } else {
        line
    };
    line.key(key)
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
        .on_key_preview(list_key)
        .radius(7.0);
    let mut rows = vec![field];
    let chosen = main.chosen_diff_base();
    let lines = takeable(main);
    let lit = lit(main, &lines).and_then(|at| lines.get(at));
    let lit = lit.map(|(key, _)| key.as_str());
    if main.diff().base_search.text.trim().is_empty() {
        rows.push(line(
            look,
            AUTOMATIC.to_owned(),
            "Automatic",
            chosen.is_none(),
            None,
            lit,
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
                let key = key_of(choice);
                let on = chosen == Some(value);
                line(look, key, &choice.label, on, Some(value.to_owned()), lit)
                    .child(remote(look, choice, chosen))
            }));
        }
    }
    rows
}

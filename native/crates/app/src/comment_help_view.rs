//! A markdown field of a pull request's page with its list after `@`, `#` and `!`.

use rune::{El, Icon, KeyEvent, Tx, col, el, icon, row, text};
use rune_kit::TextArea;
use talia_native_client::comment_help::Completion;

use crate::app::comment_help::{Field, List};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::pane_view;

/// The field `area`, which has the key `key`, with what helps with writing in it.
pub fn field(look: &Look, main: &Main, field: Field, key: &str, area: TextArea) -> El {
    let area = area
        .on_input_selection(move |app: &mut App, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.help_typed(field, now);
            }
        })
        .build(&look.kit)
        .key(key.to_owned());
    let over = format!("comment-help:{key}");
    col()
        // With the pane: two pull requests side by side have the same field.
        .key(pane_view::way_back(main, &over))
        .w_full()
        .on_focus_within_change(move |app: &mut App, on: bool, _: &mut Tx| {
            let now = app.time();
            if let Some(main) = app.main_mut() {
                main.help_focus(field, on, now);
            }
        })
        // Before the field's own keys: Escape closes the list and leaves the field.
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            app.main_mut()
                .is_some_and(|main| main.help_key(field, event))
        })
        .child(area)
        .children(
            main.help_list(field)
                .map(|list| suggestions(look, main, field, &list, &over)),
        )
}

/// What an empty list says.
fn empty(list: &List) -> &'static str {
    match (list.trigger.mention(), list.pending, list.failed) {
        (true, true, _) => "Searching users...",
        (true, false, true) => "Couldn't search users on the host",
        (true, false, false) => "No matching users",
        (false, true, _) => "Searching...",
        (false, false, true) => "Couldn't search the host",
        (false, false, false) => "No matching issues or change requests",
    }
}

fn sign(look: &Look, completion: &Completion) -> (El, Option<&'static str>) {
    let mark = |sign: &'static Icon, color| icon(sign, 15.0).color(color);
    match completion {
        Completion::Mention(_) => (mark(&icons::USER, look.muted), None),
        Completion::Reference(one) => {
            let (sign, color, said) = match (one.kind.as_str(), one.state.as_str()) {
                ("change-request", "merged") => (&icons::MERGE, look.muted, "Merged"),
                ("change-request", "closed") => (&icons::PULL_REQUEST, look.failed, "Closed"),
                ("change-request", _) => (&icons::PULL_REQUEST, look.added, "Open"),
                (_, "open") => (&icons::CIRCLE_DOT, look.added, "Open issue"),
                _ => (&icons::CIRCLE_CHECK, look.muted, "Closed issue"),
            };
            (mark(sign, color), Some(said))
        }
    }
}

fn suggestions(look: &Look, main: &Main, field: Field, list: &List, over: &str) -> El {
    let name = if list.trigger.mention() {
        "Mention a user"
    } else {
        "Reference an issue or change request"
    };
    let rows = list.rows.iter().enumerate().map(|(index, completion)| {
        let token = completion.token();
        let (mark, state) = sign(look, completion);
        let (first, second) = match completion {
            Completion::Mention(user) => (
                user.login.clone(),
                (user.name.clone()).filter(|name| !name.is_empty() && *name != user.login),
            ),
            Completion::Reference(one) => (one.reference.clone(), Some(one.title.clone())),
        };
        let label = [state, Some(&first), second.as_deref()];
        let label = label.into_iter().flatten().collect::<Vec<_>>().join(" ");
        let chosen = token.clone();
        let line = row()
            .key(format!("comment-suggestion:{token}"))
            .role("option")
            .label(label)
            .a11y_selected(index == list.active)
            .px(8.0)
            .py(5.0)
            .gap(8.0)
            .radius(8.0)
            .items_center()
            .hover_fill(look.hover)
            .child(mark)
            .child(text(first).font(SMALL_MEDIUM).color(look.text))
            .children(second.map(|words| {
                el().grow(1.0)
                    .min_w(0.0)
                    .child(text(words).font(SMALL).color(look.muted).truncate())
            }))
            // The keys are on the row under the pointer.
            .on_hover_change(move |app: &mut App, over: bool, _: &mut Tx| {
                if let Some(main) = app.main_mut().filter(|_| over) {
                    main.help_highlight(field, index);
                }
            })
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.help_choose(field, &chosen);
                }
            });
        if index == list.active {
            line.fill(look.hover)
        } else {
            line
        }
    });
    let body = if list.rows.is_empty() {
        col().px(8.0).py(6.0).child(
            text(empty(list))
                .font(TINY)
                .color(look.muted)
                .role("status"),
        )
    } else {
        col()
            .key("comment-suggestions-list")
            .role("listbox")
            .label(name)
            .children(rows)
    };
    let width = if list.trigger.mention() { 280.0 } else { 380.0 };
    col()
        .key("comment-suggestions")
        .anchored_fit(
            pane_view::way_back(main, over),
            rune::Side::Bottom,
            rune::Align::Start,
            4.0,
        )
        .w(width)
        .padding(4.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        // A press keeps the keyboard in the field.
        .preserve_focus_on_press(true)
        .child(body)
}

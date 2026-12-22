//! The button under an answer that forks from it, the line that says where a fork was made, and
//! quoting a selection: "Cite" over it and the quotes above the message field.

use rune::{Cx, El, SelectionChange, Tx, col, el, icon, row, text};
use talia_native_client::forks::quote::Part;

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::{composer, icons};

/// The height of the toolbar and its distance from the selected line.
const BAR: f32 = 32.0;
const GAP: f32 = 6.0;

/// `busy`: its fork is under way.
pub fn button(look: &Look, item: &str, busy: bool) -> El {
    let item = item.to_owned();
    let button = row()
        .key("fork-answer")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Fork from this response")
        .child(icon(&icons::FORK, 12.0).color(look.muted));
    if busy {
        return button.aria_disabled(true).opacity(0.45);
    }
    button
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.fork(&item);
            }
        })
}

/// `V2LifecycleRow` for a `fork` item. `from`: this thread goes on from that one.
pub fn marker(look: &Look, thread: &str, from: bool) -> El {
    let (words, action) = if from {
        ("Forked from conversation", "Open source conversation")
    } else {
        ("Conversation fork", "Open fork")
    };
    let thread = thread.to_owned();
    row().pb(8.0).child(
        row()
            .key("forked")
            .h(24.0)
            .gap(10.0)
            .items_center()
            .radius(6.0)
            .role("button")
            .focusable(true)
            .label(action)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_thread(&thread);
                }
            })
            .child(icon(&icons::FORK, 14.0).color(look.muted))
            .child(text(words).font(SMALL).color(look.muted)),
    )
}

/// Hears the conversation's text selection. The toolbar comes when the drag ends.
pub fn selected(app: &mut App, change: &SelectionChange, _: &mut Tx) {
    let Some(main) = app.main_mut() else { return };
    let selection = change.selection().filter(|_| !change.dragging);
    let parts: Vec<(&str, Part)> = selection
        .iter()
        .flat_map(|selection| selection.texts())
        .filter(|text| text.is_selected())
        .map(|selected| {
            let part = Part {
                text: selected.text(),
                from: selected.range().start,
                len: selected.len(),
            };
            (selected.path(), part)
        })
        .collect();
    main.selected(&parts);
}

/// "Cite", over the first selected line, or under the last where there is no room above.
pub fn toolbar(look: &Look, main: &Main, cx: &Cx<App>) -> Option<El> {
    let too_long = main.citable()?.too_long();
    let lines = cx.selection_rects();
    let (first, last) = (lines.first()?, lines.last()?);
    let above = first[1] - BAR - GAP;
    let y = if above >= 44.0 {
        above
    } else {
        last[1] + last[3] + GAP
    };
    let (words, label) = if too_long {
        ("Shorten selection", "Selection is too long to cite")
    } else {
        ("Cite", "Cite selection in composer")
    };
    let button = row()
        .key("cite")
        .h(BAR)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(10.0)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .border(1.0, look.edge)
        .role("button")
        .focusable(true)
        .label(label)
        .child(icon(&icons::QUOTE, 14.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(look.text));
    let button = if too_long {
        button.aria_disabled(true).opacity(0.6)
    } else {
        button.on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.cite();
            }
            tx.clear_text_selection();
            composer::focus(tx);
        })
    };
    // A press on it leaves the selection as it is.
    Some(el().absolute(first[0], y).keeps_text_selection().child(button))
}

/// The quotes that go with the message, above the field.
pub fn quotes(look: &Look, main: &Main) -> Option<El> {
    let quotes = main.quotes();
    if quotes.is_empty() {
        return None;
    }
    let lines = quotes.iter().enumerate().map(|(index, quote)| {
        let label = quote.label();
        row()
            .key(format!("quote-{index}"))
            .role("listitem")
            .label(label.as_str())
            .h(24.0)
            .gap(8.0)
            .items_center()
            .child(icon(&icons::QUOTE, 13.0).color(look.muted))
            .child(
                text(label.as_str())
                    .font(TINY)
                    .color(look.text)
                    .truncate()
                    .grow(1.0),
            )
            .child(
                el().key("remove-quote")
                    .role("button")
                    .focusable(true)
                    .label(format!("Remove quote {label}"))
                    .size(18.0, 18.0)
                    .radius(5.0)
                    .center()
                    .hover_fill(look.hover)
                    .child(icon(&icons::CLOSE, 12.0).color(look.muted))
                    .on_press(move |app: &mut App| {
                        if let Some(main) = app.main_mut() {
                            main.unquote(index);
                        }
                    }),
            )
    });
    Some(
        col()
            .key("quotes")
            .role("list")
            .label("Quotes")
            .px(14.0)
            .pt(10.0)
            .children(lines),
    )
}

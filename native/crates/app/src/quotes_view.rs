//! Quoting an answer: "Cite" over a selection, the popover for the comment on a quote, and the
//! cards of a sent message.

use rune::{
    Align, Color, Cx, El, Key, KeyEvent, SelectionChange, Side, Span, TextSelection, Tx, col, el,
    icon, row, text,
};
use rune_kit::{Button, ButtonVariant, ControlSize, TextArea};
use talia_native_client::quotes::{self, Part, Quote};

use crate::app::{App, Main};
use crate::dictation_view;
use crate::floats::Floats as _;
use crate::look::{BODY, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::{composer, find_view, forks_view, icons, keys, pane_view};

/// The key of the comment's field.
pub const COMMENT: &str = "citation-comment";

/// The popover's width, and how far right of the point it opened at its right edge is, so that
/// "Save" is under the pointer.
const WIDTH: f32 = 384.0;
const UNDER_SAVE: f32 = 132.0;

const SEND: &str = if cfg!(target_os = "macos") {
    "Send ⌘↵"
} else {
    "Send Ctrl+↵"
};

/// The selection in the conversation changed.
pub fn selected(app: &mut App, change: &SelectionChange, _: &mut Tx) {
    let Some(main) = app.main_mut() else {
        return;
    };
    let selection = change.selection().filter(|_| !change.dragging);
    let texts = selection.map(TextSelection::texts).unwrap_or_default();
    let parts: Vec<(&str, Part)> = texts
        .iter()
        .filter(|one| one.is_selected())
        .map(|one| {
            let part = Part {
                text: &one.text,
                from: one.range().start,
                len: one.len,
                place: &[],
            };
            (one.path(), part)
        })
        .collect();
    main.quotes.backward = selection.is_some_and(TextSelection::backward);
    main.selected(&parts, change.dragging);
}

/// "Cite" over the selection, at the end the pointer let go of.
pub fn toolbar(look: &Look, main: &Main, cx: &mut Cx<App>) -> Option<El> {
    let long = main.citable()?.too_long();
    let rects = cx.selection_rects();
    let [x, y] = if main.quotes.backward {
        let first = rects.first()?;
        [first[0], first[1] + first[3] / 2.0]
    } else {
        let last = rects.last()?;
        [last[0] + last[2], last[1] + last[3] / 2.0]
    };
    let (wide, high) = cx.window_size();
    let side = main.side_chats_offered() && main.side_chat_unavailable().is_none();
    let beside = if side { 148.0 } else { 0.0 };
    let (width, height) = (beside + if long { 160.0 } else { 68.0 }, 28.0);
    let at = |point: f32, size: f32, most: f32| point.min(most - size - 8.0).max(8.0);
    let (left, top) = (at(x - 16.0, width, wide), at(y - 14.0, height, high));
    main.quotes.at.set([x, y]);
    let (name, words) = if long {
        ("Selection is too long to cite", "Shorten selection")
    } else {
        ("Cite selection in composer", "Cite")
    };
    let button = row()
        .key("cite")
        .role("button")
        .focusable(true)
        .label(name)
        .aria_disabled(long)
        .h(height)
        .px(10.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .child(icon(&icons::QUOTE, 13.0).color(look.muted))
        .child(text(words).font(SMALL_MEDIUM).color(look.text))
        .keeps_text_selection();
    let button = if long {
        button
    } else {
        button.on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                cite(main, tx);
            }
        })
    };
    let side = side.then(|| ask_in_side_chat(look, long, height));
    Some(
        row()
            .key("cite-toolbar")
            .absolute(left, top)
            .gap(4.0)
            .keeps_text_selection()
            // The gap, and a button that takes no press: a press there ends here.
            .surface("group")
            .on_escape(|app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.leave_selection();
                }
            })
            .escape_band(keys::SELECTION)
            .child(button)
            .children(side),
    )
}

fn ask_in_side_chat(look: &Look, long: bool, height: f32) -> El {
    let button = row()
        .key("ask-side")
        .role("button")
        .focusable(true)
        .label("Ask in side chat")
        .aria_disabled(long)
        .h(height)
        .px(10.0)
        .gap(6.0)
        .radius(8.0)
        .items_center()
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .child(icon(&icons::MESSAGES, 13.0).color(look.muted))
        .child(text("Ask in side chat").font(SMALL_MEDIUM).color(look.text))
        .keeps_text_selection();
    if long {
        return button;
    }
    button.on_press(|app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut()
            && let Some(made) = main.ask_in_side_chat()
        {
            tx.clear_text_selection();
            // The pane of it is there only when the server's list has it; its key is its own.
            let holds = forks_view::composer_key(main);
            tx.focus_when_shown_in(holds, format!("side-field-{made}"), false);
        }
    })
}

/// Puts what is selected into the message and asks for its comment.
pub fn cite(main: &mut Main, tx: &mut Tx) {
    let at = main.quotes.at.get();
    main.cite(at);
    if main.quotes.editor.is_some() {
        tx.clear_text_selection();
        tx.focus_when_shown(COMMENT, false);
    }
}

fn act(app: &mut App, tx: &mut Tx, what: impl FnOnce(&mut Main, &mut Tx)) {
    let Some(main) = app.main_mut() else {
        return;
    };
    what(main, tx);
    // The popover is gone: the message field has the keyboard again.
    if main.quotes.editor.is_none() {
        pane_view::focus_now(main, tx, composer::FIELD, false);
    }
}

fn comment_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Escape => act(app, tx, |main, _| escape(main)),
        Key::Enter if event.mods.cmd => act(app, tx, |main, tx| main.submit_comment(true, tx)),
        // Read only while its words are recorded, the field submits nothing itself.
        Key::Enter if !event.mods.shift && app.main_mut().is_some_and(|m| m.comment_is_held()) => {
            act(app, tx, |main, tx| main.submit_comment(false, tx));
        }
        _ => return false,
    }
    true
}

/// Escape: out of the question, then out of a recording, then out of the popover.
fn escape(main: &mut Main) {
    let asks = main
        .quotes
        .editor
        .as_ref()
        .is_some_and(|one| one.confirming);
    if asks {
        main.keep_comment();
    } else if !main.cancel_comment_dictation() {
        main.cancel_comment();
    }
}

/// The popover of a chip, over the point it was opened at.
pub fn popover(look: &Look, main: &Main) -> Vec<El> {
    let Some(editor) = &main.quotes.editor else {
        return Vec::new();
    };
    let scrim = el()
        .key("citation-scrim")
        .a11y_hidden()
        // It is pressed beside the comment, which holds the keyboard.
        .modal_exempt(true)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main, _| main.dismiss_comment()));
    let pane = main.pane();
    let field = TextArea::new(&editor.comment)
        .spellcheck(true)
        .label("Comment on selected text")
        .placeholder("Add an optional comment...")
        .plain()
        .width(None)
        .auto_grow(2, 8)
        // While words are recorded and written the field holds still, with its own words in it.
        .read_only(main.comment_is_held())
        .on_edit(move |app: &mut App| {
            app.text_in(pane, |pane| Some(&mut pane.quotes.editor.as_mut()?.comment))
        })
        .on_key_preview(comment_key)
        .on_submit(|app: &mut App, tx: &mut Tx| {
            act(app, tx, |main, tx| main.submit_comment(false, tx));
        })
        .build(&look.kit)
        .key(COMMENT);
    let long = editor.too_long();
    let limit = long.then(|| {
        text("Comments can contain up to 8,000 characters.")
            .key("citation-limit")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    let button = |key: &str, words: &str, variant: ButtonVariant| {
        Button::new(words.to_owned())
            .variant(variant)
            .control_size(ControlSize::Small)
            .build(&look.kit)
            .key(key.to_owned())
    };
    let footer = if editor.confirming {
        let ask = text("Discard your comment?")
            .font(SMALL)
            .color(look.text)
            .grow(1.0);
        let discard = button("citation-discard", "Discard", ButtonVariant::Danger)
            .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main, _| main.discard_comment()));
        let keep = button("citation-keep", "Keep editing", ButtonVariant::Neutral).on_press(
            |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.keep_comment();
                    tx.focus(COMMENT, false);
                }
            },
        );
        row()
            .items_center()
            .gap(8.0)
            .child(ask)
            .child(discard)
            .child(keep)
    } else {
        let cancel = button("citation-cancel", "Cancel", ButtonVariant::Ghost)
            .on_press(|app: &mut App, tx: &mut Tx| act(app, tx, |main, _| main.cancel_comment()));
        let row = row().items_center().justify_end().gap(8.0);
        let row = row
            .children(dictation_view::comment_button(look, main))
            .child(cancel);
        if long {
            let shorten = button(
                "citation-shorten",
                "Shorten comment",
                ButtonVariant::Contrast,
            );
            row.child(shorten.aria_disabled(true).opacity(0.45))
        } else {
            let save = button("citation-save", "Save ↵", ButtonVariant::Contrast).on_press(
                |app: &mut App, tx: &mut Tx| {
                    act(app, tx, |main, tx| main.submit_comment(false, tx));
                },
            );
            let send = button("citation-send", SEND, ButtonVariant::Neutral).on_press(
                |app: &mut App, tx: &mut Tx| {
                    act(app, tx, |main, tx| main.submit_comment(true, tx));
                },
            );
            row.child(save).child(send)
        }
    };
    let [x, y] = editor.at;
    let panel = col()
        .key("citation")
        .role("dialog")
        .label("Edit citation comment")
        .anchored_rect([x, y, UNDER_SAVE, 0.0], Side::Top, Align::End, -22.0)
        .w(WIDTH)
        .padding(10.0)
        .gap(8.0)
        .radius(12.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .on_escape(|app: &mut App, tx: &mut Tx| act(app, tx, |main, _| escape(main)))
        .modal_trap()
        .child(field)
        .children(dictation_view::comment_preview(look, main))
        .children(limit)
        // What comes after a part that is only sometimes there has a key of its own.
        .child(footer.key("citation-footer"));
    vec![scrim, panel]
}

/// `\s+` as one blank.
fn flat(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut blank = false;
    for c in text.chars() {
        if c.is_whitespace() || c == '\u{feff}' {
            blank = true;
        } else {
            if blank {
                out.push(' ');
            }
            blank = false;
            out.push(c);
        }
    }
    if blank {
        out.push(' ');
    }
    out
}

/// The card of one quote in a sent message: what stands around the quoted words, those marked, and
/// the comment under it. A press goes to the answer.
fn card(look: &Look, at: usize, quote: Quote) -> El {
    let selector = &quote.selector;
    let mut preview = String::new();
    if !selector.prefix.is_empty() {
        preview.push('…');
        preview.push_str(&flat(&selector.prefix));
    }
    let from = preview.len();
    preview.push_str(&flat(&selector.text));
    let to = preview.len();
    if !selector.suffix.is_empty() {
        preview.push_str(&flat(&selector.suffix));
        preview.push('…');
    }
    let whole = selector.prefix.is_empty() && selector.suffix.is_empty();
    let mark = (!whole).then(|| {
        Span::new(from, to)
            .color(look.text)
            .bg(look.text.alpha(0.12), 2.0)
    });
    let shade = |alpha| Color::BLACK.alpha(alpha);
    let (fill, over) = if look.kit.dark {
        (shade(0.35), shade(0.5))
    } else {
        (shade(0.1), shade(0.14))
    };
    let comment = quote.comment.as_ref().map(|comment| {
        text(comment.as_str())
            .font(BODY.lh(22.0))
            .color(look.text)
            .wrap_anywhere()
            .selectable(true)
    });
    let label = Quote {
        comment: None,
        ..quote.clone()
    }
    .label();
    let link = col()
        .key("quote-card")
        .role("link")
        .focusable(true)
        .label(format!("Go to quoted response: {label}"))
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(fill)
        .hover_fill(over)
        .child(
            text(preview)
                .spans(mark.into_iter().collect::<Vec<_>>())
                .font(SMALL.lh(20.0))
                .color(look.muted)
                .wrap_anywhere()
                .max_lines(2),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                go(main, &quote.thread, &quote.message, tx);
            }
        });
    col()
        .key(format!("quote:{at}"))
        .gap(6.0)
        .child(link)
        .children(comment)
}

/// To the answer a quote is from, in this thread or in another, as a search's result goes to its
/// message.
fn go(main: &mut Main, thread: &str, message: &str, tx: &mut Tx) {
    if main.thread_id() != Some(thread) && main.view.shell.thread(thread).is_none() {
        return;
    }
    main.open_at(thread, Some(message.to_owned()));
    find_view::show(main, tx);
}

/// The words of a sent message that quotes: its text, with a card where each link stands. `None`
/// for a message that quotes nothing.
pub fn sent(look: &Look, words: &str, drawn: &dyn Fn(&str) -> El) -> Option<El> {
    let found = quotes::collect(words);
    (!found.is_empty()).then(|| carded(look, words, found, drawn))
}

/// The words with a card where each of these links stands.
pub(crate) fn carded(
    look: &Look,
    words: &str,
    found: Vec<quotes::Found>,
    drawn: &dyn Fn(&str) -> El,
) -> El {
    let part = |part: &str| {
        let part = part.trim_matches(['\n', ' ']);
        (!part.is_empty()).then(|| drawn(part))
    };
    let mut out = col().gap(10.0).selection_group(true);
    let mut at = 0;
    for (index, one) in found.into_iter().enumerate() {
        out = out
            .children(part(&words[at..one.range.start]))
            .child(card(look, index, one.quote));
        at = one.range.end;
    }
    out.children(part(&words[at..]))
}

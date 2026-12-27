//! The reply: the button under an answer, the bar over the message field, and the card of a sent
//! reply (`AssistantReplyButton`, the composer's "Replying to" banner, `ResponseReplyCard`).

use rune::{Color, El, Tx, col, el, icon, row, text};
use serde_json::Value;
use talia_native_client::reply;

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM};
use crate::{icons, keys, quotes_view};

/// Under an answer, beside "Copy answer".
pub fn button(look: &Look, item: &str) -> El {
    let item = item.to_owned();
    let label = "Reply to this response";
    el().key("reply-answer")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .hover_fill(look.hover)
        .child(icon(&icons::REPLY, 12.0).color(look.muted))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut()
                && main.reply_to(&item)
            {
                crate::composer::focus(main, tx);
            }
        })
}

/// The answer a reply record is of: its thread and its message.
fn place(record: &Value) -> (String, String) {
    let of = |name: &str| record["citation"][name].as_str().unwrap_or_default();
    (of("threadId").to_owned(), of("messageId").to_owned())
}

/// "Replying to …" over the message field, with what takes it back.
pub fn bar(look: &Look, main: &Main) -> Option<El> {
    let record = main.pending_reply()?;
    let (title, preview) = reply::banner(record);
    let (thread, message) = place(record);
    let cancel = el()
        .key("reply-cancel")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Cancel reply")
        .help("Cancel reply")
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 12.0).color(look.muted))
        .on_press(keys::answers(|app| {
            if let Some(main) = app.main_mut() {
                main.cancel_reply();
            }
        }));
    let preview = el()
        .key("reply-preview")
        .role("link")
        .focusable(true)
        .label(format!("Go to the response this replies to: {preview}"))
        .grow(1.0)
        .min_w(0.0)
        .child(text(preview).font(SMALL).color(look.muted).truncate())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                quotes_view::go(main, &thread, &message, tx);
            }
        });
    let line = row()
        .h(32.0)
        .pl(13.0)
        .pr(8.0)
        .gap(8.0)
        .items_center()
        .child(icon(&icons::REPLY, 14.0).color(look.muted))
        .child(
            text(title.as_str())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .child(preview)
        .child(cancel);
    Some(
        col()
            .key("reply-bar")
            .role("group")
            .label(title)
            .child(line),
    )
}

/// The card of a sent reply, over its words. A press goes to the answer.
pub fn card(look: &Look, at: usize, record: &Value) -> El {
    let (thread, message) = place(record);
    let (title, preview) = reply::banner(record);
    let name = record["label"].as_str().unwrap_or_default();
    let shade = |alpha| Color::BLACK.alpha(alpha);
    let (fill, over) = if look.kit.dark {
        (shade(0.35), shade(0.5))
    } else {
        (shade(0.1), shade(0.14))
    };
    // Only the subagents' names head the card.
    let named = record["subagents"].is_array().then_some(title);
    col()
        .key(format!("reply-card:{at}"))
        .role("link")
        .focusable(true)
        .label(format!("Go to the response this replies to: {name}"))
        .px(10.0)
        .py(6.0)
        .gap(2.0)
        .radius(8.0)
        .fill(fill)
        .hover_fill(over)
        .children(named.map(|named| text(named).font(SMALL_MEDIUM).color(look.text).truncate()))
        .child(
            text(preview)
                .font(SMALL.lh(20.0))
                .color(look.muted)
                .wrap_anywhere()
                .max_lines(2),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                quotes_view::go(main, &thread, &message, tx);
            }
        })
}

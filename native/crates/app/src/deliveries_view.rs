//! The dialog of a webhook's deliveries (`WebhookDeliveriesDialog`). What a request held is shown
//! as plain text: never as Markdown, and nothing of it is a link.

use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::ButtonVariant;
use talia_native_client::deliveries::{Delivery, Summary, Tone};
use talia_native_client::scheduled;
use talia_native_client::time::Millis;
use talia_native_parts::values;

use crate::app::deliveries::Deliveries;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::sign_in_view::{alert, button, over_window, words};

/// The dialog, while it is open.
pub fn dialog(look: &Look, main: &Main, window: (f32, f32), now: Millis) -> Option<El> {
    let open = main.deliveries()?;
    let title =
        (main.scheduled_task(open.task())).map_or_else(String::new, |one| one.title.clone());
    let body = col()
        .key("deliveries-body")
        .gap(10.0)
        .max_h((window.1 - 220.0).max(160.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(open.error().map(|error| alert(look, error)))
        .child(shown(look, open, now));
    let back = match open.picked() {
        Some(_) => button(
            look,
            "deliveries-back",
            "Back",
            ButtonVariant::Neutral,
            false,
            Main::leave_delivery,
        ),
        None => button(
            look,
            "deliveries-refresh",
            "Refresh",
            ButtonVariant::Neutral,
            open.listing(),
            Main::ask_deliveries,
        ),
    };
    let content = col()
        .gap(12.0)
        .child(
            col()
                .gap(4.0)
                .child(
                    text("Deliveries")
                        .role("heading")
                        .font(TITLE)
                        .color(look.title),
                )
                .child(words(
                    look,
                    format!("{title}. Recent requests to this task's webhook URL."),
                )),
        )
        .child(body)
        .child(row().gap(8.0).justify_end().child(back).child(button(
            look,
            "deliveries-done",
            "Done",
            ButtonVariant::Contrast,
            false,
            Main::close_deliveries,
        )));
    Some(over_window(
        look,
        "deliveries",
        640.0_f32.min(window.0 - 32.0),
        Main::close_deliveries,
        content,
    ))
}

fn shown(look: &Look, open: &Deliveries, now: Millis) -> El {
    let status = |said: &str| words(look, said).role("status");
    if open.picked().is_some() {
        return match open.one() {
            Some(one) => detail(look, one, now),
            None if open.error().is_none() => status("Loading delivery…"),
            None => el(),
        };
    }
    match open.list() {
        None if open.error().is_none() => status("Loading deliveries…"),
        None => el(),
        Some([]) => words(look, "No requests yet."),
        Some(list) => {
            let rows = list.iter().enumerate().map(|(index, one)| {
                let line = line(look, one, now);
                if index == 0 {
                    line
                } else {
                    line.border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                }
            });
            col()
                .key("deliveries-list")
                .children(rows.collect::<Vec<_>>())
        }
    }
}

fn badge(look: &Look, one: &Summary) -> El {
    let color = match one.tone() {
        Tone::Good => look.done,
        Tone::Bad => look.failed,
        Tone::Warning => look.text,
        Tone::Quiet => look.muted,
    };
    row()
        .h(18.0)
        .px(6.0)
        .radius(values::BADGE)
        .border(1.0, look.line)
        .items_center()
        .child(text(one.label()).font(TINY_MEDIUM).color(color))
}

fn age(one: &Summary, now: Millis) -> Option<String> {
    one.received.map(|then| scheduled::relative(then, now))
}

/// One delivery of the list.
fn line(look: &Look, one: &Summary, now: Millis) -> El {
    let quiet = |said: String| text(said).font(TINY).color(look.muted);
    let filtered = (one.outcome == "filtered")
        .then(|| one.error.clone())
        .flatten();
    let empty = match one.missing.len() {
        0 => None,
        1 => Some("1 empty placeholder".to_owned()),
        count => Some(format!("{count} empty placeholders")),
    };
    let id = one.id.clone();
    let mut said = format!("{} {}", one.label(), one.method);
    if let Some(age) = age(one, now) {
        said = format!("{said}, {age}");
    }
    row()
        .key(format!("delivery-{id}"))
        .role("button")
        .focusable(true)
        .label(said)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .hover_fill(look.hover)
        .child(badge(look, one))
        .child(text(one.method.clone()).font(SMALL).color(look.text))
        .children(age(one, now).map(quiet))
        .children(filtered.map(quiet))
        .children(empty.map(quiet))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pick_delivery(&id);
            }
        })
}

/// A title and what the request held under it, as it came.
fn block(look: &Look, key: &'static str, title: &str, said: String) -> El {
    col()
        .gap(4.0)
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(
            col()
                .key(key)
                .max_h(220.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .padding(8.0)
                .radius(values::CONTROL)
                .fill(look.code)
                .child(
                    text(said)
                        .font(TINY.mono())
                        .color(look.text)
                        .wrap_anywhere()
                        .selectable(true),
                ),
        )
}

fn detail(look: &Look, delivery: &Delivery, now: Millis) -> El {
    let one = &delivery.summary;
    let quiet = |said: String| text(said).font(TINY).color(look.muted).wrap();
    let when = age(one, now).map_or_else(
        || one.method.clone(),
        |age| format!("{} · {age}", one.method),
    );
    let head = row()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(badge(look, one))
        .child(text(when).font(SMALL).color(look.text))
        .children(
            one.signature_verified
                .then(|| quiet("Signature verified".to_owned())),
        );
    let error = one.error.clone().map(|error| {
        let color = if one.outcome == "filtered" {
            look.muted
        } else {
            look.failed
        };
        text(error).font(SMALL).color(color).wrap()
    });
    let (title, none) = if one.pending_window {
        (
            "Scheduled run",
            "Run scheduled when the window closes; no run started yet.",
        )
    } else {
        (
            "Prompt sent to the agent",
            "No run was started for this request.",
        )
    };
    let prompt = delivery.prompt.clone().unwrap_or_else(|| none.to_owned());
    let missing = (!one.missing.is_empty())
        .then(|| quiet(format!("Empty placeholders: {}", one.missing.join(", "))));
    let headers: Vec<String> = (delivery.headers.iter())
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    let body = if delivery.body.is_empty() {
        "(empty)".to_owned()
    } else {
        delivery.body.clone()
    };
    let body_title = if delivery.body_truncated {
        "Body (truncated)"
    } else {
        "Body"
    };
    col()
        .key("delivery")
        .gap(12.0)
        .child(head)
        .children(error)
        .child(block(look, "delivery-prompt", title, prompt))
        .children(missing)
        .child(block(
            look,
            "delivery-headers",
            "Headers",
            headers.join("\n"),
        ))
        .children(
            (!delivery.query.is_empty())
                .then(|| block(look, "delivery-query", "Query", delivery.query.clone())),
        )
        .child(block(look, "delivery-body", body_title, body))
}

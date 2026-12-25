//! Machines that ask to join the person's account: the question about one, and all of them on the
//! account's page (`HostRequests.tsx` of the web app). What a machine says of itself can be anything:
//! the code is what counts, so it is drawn largest, and a machine without one cannot be added.

use rune::{Color, El, ElementInfo, Tx, col, el, icon, row, text};
use rune_kit::{Button as KitButton, ButtonVariant};
use talia_native_client::connect::requests::{COMPARE, CONNECTING, HEADING, NO_MATCH, TITLE};
use talia_native_client::connect::{Decision, HostRequest};
use talia_native_client::issues;
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::App;
use crate::broadcast_view::Mask;
use crate::icons;
use crate::keys::{comes, meant, meant_here};
use crate::look::{self, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::settings_page::{card, heading};

fn small(look: &Look, words: String) -> El {
    text(words).data(Mask::Private).font(TINY).color(look.muted)
}

/// In one line whatever is in it: the second line of a machine's words could pass for the app's own.
fn line(look: &Look, words: String) -> El {
    small(look, words).truncate()
}

/// What the machine says of itself, and where the service saw it.
fn details(look: &Look, request: &HostRequest) -> Vec<El> {
    let runs = (!request.runs.is_empty()).then(|| format!("Reported: {}", request.runs));
    let seen = { request.seen_from.as_ref() }.map(|seen| format!("Seen from {seen}"));
    let runs = runs.map(|words| line(look, words));
    let seen = seen.map(|words| small(look, words).wrap_anywhere());
    runs.into_iter().chain(seen).collect()
}

fn no_match(look: &Look) -> El {
    text(NO_MATCH)
        .role("alert")
        .font(SMALL)
        .color(look.failed)
        .wrap()
}

/// The question about the machine whose message was pressed.
pub(crate) fn question(app: &App, dark: bool) -> Option<El> {
    let request = app.connect_requests.noticed.review.as_ref()?;
    let look = &app.look(dark);
    let busy = app.answers_a_request();
    let answer = |key: &str, words: &str, variant, decision: Decision| {
        let request = request.clone();
        KitButton::new(words)
            .variant(variant)
            .disabled(busy)
            .on_press(meant(move |app: &mut App, tx: &mut Tx| {
                if app.takes_request_answer(tx) {
                    app.answer_host_request(&request, decision);
                }
            }))
            .build(&look.kit)
            .key(key.to_owned())
            .press_on_return()
    };
    let later = KitButton::new("Not now")
        .variant(ButtonVariant::Ghost)
        .disabled(busy)
        .on_press(meant(|app: &mut App, tx: &mut Tx| {
            if app.takes_request_answer(tx) {
                app.leave_request_question();
            }
        }))
        .build(&look.kit)
        .key("join-later")
        .press_on_return()
        // It has the keyboard when the question opens, so that Return lets nothing in.
        .autofocus();
    let compares = match &request.code {
        Some(code) => vec![
            text(code.clone())
                .key("join-code")
                .font(look::HEADING.mono())
                .color(look.text)
                .selectable(true),
            text(COMPARE).font(SMALL).color(look.text).wrap(),
        ],
        None => vec![no_match(look)],
    };
    let add = request.code.is_some().then(|| {
        let words = if busy {
            "Saving\u{2026}"
        } else {
            "Add machine"
        };
        answer(
            "join-add",
            words,
            ButtonVariant::Contrast,
            Decision::Approve,
        )
    });
    let card = col()
        // Another request is another card, which takes no press at first.
        .key(format!("join-card:{}", request.id))
        .role("alertdialog")
        .label(TITLE)
        .w(420.0)
        .padding(20.0)
        .gap(8.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| app.request_question_opened(tx.clock()))
        .modal(false, App::leave_request_question)
        .child(text(TITLE).font(look::TITLE).color(look.text).wrap())
        .children(compares)
        .child(
            col()
                .pt(8.0)
                .gap(3.0)
                .child(line(look, format!("Reported name \u{b7} {}", request.host)))
                .children(details(look, request)),
        )
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(later)
                .child(answer(
                    "join-reject",
                    "Reject",
                    ButtonVariant::Neutral,
                    Decision::Reject,
                ))
                .children(add),
        );
    Some(
        col()
            .key("join-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}

/// "Machines waiting to join". None when there are none.
pub(crate) fn section(look: &Look, app: &App) -> Option<El> {
    let known = &app.connect_requests.list;
    if known.all.is_empty() && known.problem.is_none() {
        return None;
    }
    let problem = known.problem.as_ref().map(|problem| {
        row()
            .key("join-problem")
            .role("alert")
            .px(16.0)
            .py(12.0)
            .gap(12.0)
            .items_center()
            .child(
                text(problem.to_string())
                    .font(TINY)
                    .color(look.failed)
                    .grow(1.0)
                    .min_w(0.0)
                    .wrap(),
            )
            .child(
                Button::new("Retry")
                    .variant(Variant::Secondary)
                    .size(Size::Micro)
                    .build(look.paint())
                    .on_press(|app: &mut App, _: &mut Tx| app.ask_host_requests())
                    .key("join-retry")
                    .press_on_return(),
            )
    });
    let now = app.time();
    let rows = known.all.iter().map(|one| waiting(look, app, one, now));
    let rows: Vec<El> = problem.into_iter().chain(rows).collect();
    Some(
        col()
            .key("join-requests")
            .gap(12.0)
            .child(heading(look, HEADING))
            .child(card(look, rows).key("join-rows")),
    )
}

fn row_key(request: &HostRequest) -> String {
    format!("join:{}", request.id)
}

fn code_key(request: &HostRequest) -> String {
    format!("join-code:{}", request.id)
}

/// Lets in the machine of a row whose code is seen: the page scrolls, and a button can be on the window
/// without it. A key needs the whole row, as nothing else says which one it presses. Where that is not
/// so the row is shown instead.
fn add_if_seen(request: &HostRequest, tx: &mut Tx) {
    let request = request.clone();
    let needed = if tx.press_point().is_none() {
        row_key(&request)
    } else {
        code_key(&request)
    };
    tx.read_elements(move |app: &mut App, shown, tx| {
        let sees = |one: &ElementInfo| {
            let mut sides = one.rect.iter().zip(one.visible);
            let whole = sides.all(|(side, seen)| (side - seen).abs() < 1.0);
            whole && !one.exiting && one.key.as_ref() == Some(&needed)
        };
        if shown.iter().any(sees) {
            app.answer_host_request(&request, Decision::Approve);
        } else {
            tx.scroll_into_view(row_key(&request));
        }
    });
}

fn waiting(look: &Look, app: &App, request: &HostRequest, now: i64) -> El {
    let id = &request.id;
    let busy = app.answers_a_request();
    let answer = |key: &str, words: &str, variant, decision: Decision| {
        let pressed = request.clone();
        // With the code: a button that has the keyboard is not that of another code.
        let key = format!("{key}:{id}:{}", request.code.as_deref().unwrap_or_default());
        let button = Button::new(words)
            .variant(variant)
            .size(Size::Micro)
            .disabled(busy)
            .build(look.paint())
            .on_press(meant_here(move |app: &mut App, tx: &mut Tx| {
                if app.takes_request_presses(tx) {
                    match decision {
                        Decision::Approve => add_if_seen(&pressed, tx),
                        Decision::Reject => app.answer_host_request(&pressed, decision),
                    }
                }
            }))
            .key(key.clone())
            .label(format!("{words}: {}", request.host))
            .press_on_return();
        comes(button, key)
    };
    let add = (request.waits && request.code.is_some()).then(|| {
        answer(
            "join-add",
            "Add machine",
            Variant::Default,
            Decision::Approve,
        )
    });
    let compares = match &request.code {
        Some(code) => vec![
            text(code.clone())
                .key(code_key(request))
                .font(look::TITLE.mono())
                .color(look.text)
                .selectable(true),
            text(if request.waits { COMPARE } else { CONNECTING })
                .role("status")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        ],
        None => vec![no_match(look)],
    };
    let asked = format!("Requested {}", issues::ago_millis(request.created, now));
    let place = row_key(request);
    row()
        .key(place.clone())
        // Tab shows the button alone, and what is to be compared stands below it.
        .on_focus_within_change(move |_: &mut App, within, tx: &mut Tx| {
            if within && tx.focus_visible() {
                tx.scroll_into_view(place.clone());
            }
        })
        .role("listitem")
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .items_start()
        .child(icon(&icons::SERVER, 16.0).color(look.muted))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(request.host.clone())
                        .data(Mask::Private)
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .children(details(look, request))
                .child(line(look, asked))
                .children(compares),
        )
        .child(answer(
            "join-reject",
            "Reject",
            Variant::Ghost,
            Decision::Reject,
        ))
        .children(add)
}

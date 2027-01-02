//! The card of a secret the agent asks for, and the line of one that was answered (the web app's
//! `SecretRequestCard.tsx`). What is typed lives in `app/secrets.rs`.

use rune::{El, Icon, Link, Span, Tx, col, el, icon, rich, row, text};
use rune_kit::TextInput;
use talia_native_client::approval_text;
use talia_native_client::secret::{Input, Request, State};
use talia_native_client::thread::{Item, Kind};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use crate::app::secrets::Form;
use crate::app::{App, Main, PaneId};
use crate::ask;
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::pill_view::still_where;
use crate::rows::Shown;

pub fn view(item: &Item, asked: &Request, shown: &Shown) -> El {
    let form = shown.secrets.form(&item.id);
    match form {
        Some(form) if asked.open() => card(shown.links, &item.id, asked, form, shown.look, false),
        _ => line(asked, shown.look),
    }
}

/// The card of an item that asks and can be answered, above the message field.
pub(crate) fn above(main: &Main, item: &Item, look: &Look, in_pill: bool) -> Option<El> {
    let Kind::Secret(asked) = &item.kind else {
        return None;
    };
    let form = main.secrets.form(&item.id).filter(|_| asked.open())?;
    Some(card(main, &item.id, asked, form, look, in_pill))
}

/// An answered card, or one that only the thread it came from can answer.
fn line(asked: &Request, look: &Look) -> El {
    let sign: &'static Icon = match asked.state {
        State::Pending => &icons::LOCK,
        State::Saved => &icons::CHECK,
        State::Declined | State::Ended => &icons::MINUS,
    };
    let label = approval_text::named(&asked.label);
    let words = format!("{label} {}", asked.state.outcome());
    row()
        .py(6.0)
        .gap(8.0)
        .child(el().pt(1.0).child(icon(sign, 14.0).color(look.muted)))
        .child(
            text(words)
                .font(SMALL)
                .color(look.muted)
                .grow(1.0)
                .wrap_anywhere()
                .selectable(true),
        )
}

fn card(main: &Main, item: &str, asked: &Request, form: &Form, look: &Look, in_pill: bool) -> El {
    let pane = main.pane();
    // With little room the note on privacy goes under the name, which keeps its words whole.
    let title = row()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(icon(&icons::KEY, 16.0).color(look.waiting))
        .child(
            text(approval_text::named(&asked.label))
                .font(TITLE)
                .color(look.text)
                .grow(1.0)
                .min_w(140.0)
                .wrap_anywhere(),
        )
        .child(
            row()
                .gap(4.0)
                .items_center()
                .help(asked.privacy_note())
                .child(icon(&icons::SHIELD_CHECK, 12.0).color(look.muted))
                .child(text(asked.privacy_label()).font(TINY).color(look.muted)),
        );
    let fields = (asked.inputs.iter().enumerate())
        .map(|(index, input)| field(pane, item, asked, form, index, input, look));
    let error = form.error.as_ref().map(|error| {
        col()
            .key("error")
            .role("alert")
            .child(text(error.as_str()).font(SMALL).color(look.failed).wrap())
    });
    let held = item.to_owned();
    col().py(6.0).child(
        col()
            .key("secret")
            .on_focus_within_change(move |app: &mut App, within: bool, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.secret_held(&held, within, tx.clock());
                }
            })
            .role("group")
            .label(approval_text::named(&asked.label))
            .padding(12.0)
            .gap(10.0)
            .radius(14.0)
            .fill(look.card)
            .border(1.0, look.line)
            .child(title)
            .children(reason(asked, look))
            .child(col().key("fields").gap(8.0).children(fields))
            .child(actions(main, item, asked, form, look, in_pill))
            .children(error),
    )
}

/// The reason, with the page it names as a link that shows its host.
fn reason(asked: &Request, look: &Look) -> Option<El> {
    let parts = asked.reason_parts();
    let Some(link) = parts.link else {
        return (!parts.before.is_empty()).then(|| {
            text(approval_text::named(&parts.before))
                .key("reason")
                .font(SMALL)
                .color(look.muted)
                .wrap_anywhere()
                .selectable(true)
        });
    };
    let before = approval_text::named(&parts.before);
    let host = approval_text::named(&link.host);
    let start = before.len();
    let end = start + host.len();
    let words = format!("{before}{host}{}", approval_text::named(&parts.after));
    let href = link.href.clone();
    let words = rich(words, vec![Span::new(start, end).color(look.working)])
        .key("reason")
        .font(SMALL)
        .color(look.muted)
        .wrap_anywhere()
        .selectable(true)
        .help(link.href)
        .link(Link::new(start..end, "page"))
        .on_link(move |app: &mut App, _: &str, tx: &mut Tx| {
            if tx.open_url(&href).is_err()
                && let Some(main) = app.main_mut()
            {
                main.notice = Some(format!("This link cannot be opened here: {href}"));
            }
        });
    Some(words)
}

fn field(
    pane: PaneId,
    item: &str,
    asked: &Request,
    form: &Form,
    index: usize,
    input: &Input,
    look: &Look,
) -> El {
    let Some(edit) = form.fields.get(index) else {
        return el();
    };
    let shown = form.shown.get(index) == Some(&true);
    let prefix = asked.prefix().map(|prefix| {
        text(prefix)
            .key("prefix")
            .font(SMALL.mono())
            .color(look.muted)
            .truncate()
            .max_w(200.0)
    });
    let typing = item.to_owned();
    let enter = item.to_owned();
    let box_ = TextInput::new(edit)
        .label(input.label.clone())
        .placeholder(input.placeholder.as_str())
        .secure()
        .width(None)
        .disabled(form.busy)
        .on_edit(move |app: &mut App| {
            app.text_in(pane, |pane| Some(pane.secret_field(&typing, index)))
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_secret(&enter);
            }
        })
        .build(&look.kit)
        .key("typed")
        .grow(1.0)
        .min_w(0.0);
    let reveal = input.secret.then(|| {
        let item = item.to_owned();
        let sign: &'static Icon = if shown { &icons::EYE_OFF } else { &icons::EYE };
        IconButton::new(sign, format!("Show {}", input.label))
            .icon_size(14.0)
            .variant(Variant::Ghost)
            .size(Square::Micro)
            .disabled(form.busy)
            .help(format!(
                "{} {}",
                if shown { "Hide" } else { "Show" },
                input.label
            ))
            .on(shown)
            .build(look.paint())
            .checked(shown)
            .key("reveal")
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.reveal_secret(&item, index);
                }
            })
    });
    // A single input is told by the card's title.
    let label = asked
        .named
        .then(|| text(input.label.as_str()).font(TINY).color(look.muted));
    col()
        .key(format!("field-{index}"))
        .gap(4.0)
        .children(label)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .flex_wrap()
                .children(prefix)
                // The field takes its eye along to the next line.
                .child(
                    row()
                        .key("typing")
                        .grow(1.0)
                        .min_w(176.0)
                        .gap(6.0)
                        .items_center()
                        .child(box_)
                        .children(reveal),
                ),
        )
}

fn actions(
    main: &Main,
    item: &str,
    asked: &Request,
    form: &Form,
    look: &Look,
    in_pill: bool,
) -> El {
    // Without a connection they keep their place, and the keyboard.
    let away = main.no_answer_now().filter(|_| !form.busy);
    let button = |words: &str, variant: Variant| {
        let button = Button::new(words).variant(variant).size(Size::Compact);
        match away {
            Some(away) => button.unavailable(true).help(away),
            None => button,
        }
    };
    let (to_save, to_decline) = (item.to_owned(), item.to_owned());
    let save = button("Save securely", Variant::Default)
        .shortcut("enter")
        .show_shortcut()
        .disabled(away.is_none() && !form.complete(asked))
        .busy(form.busy)
        .build(look.paint())
        .key("save");
    let decline = button("Decline", Variant::Ghost)
        .disabled(form.busy)
        .build(look.paint())
        .key("decline");
    let [save, decline] = match away {
        Some(_) => [save, decline].map(ask::reached),
        None => [
            save.on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.save_secret(&to_save);
                }
            }),
            decline.on_press(still_where(in_pill, move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.decline_secret(&to_decline);
                }
            })),
        ],
    };
    row()
        .key("actions")
        .gap(6.0)
        .justify_end()
        .flex_wrap()
        .child(decline)
        .child(save)
}

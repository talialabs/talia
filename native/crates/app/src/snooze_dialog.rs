//! The dialog of "Custom…" in a thread's snooze times (`CustomSnoozeDialog`).

use std::sync::Arc;

use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, SegmentedControl, TextInput};
use talia_native_client::threads::snooze;

use crate::app::threads::snooze_form::{Field, Form};
use crate::app::{App, Main};
use crate::composer;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};

fn submit(server: &Arc<str>) -> impl Fn(&mut App, &mut Tx) + 'static {
    let server = Arc::clone(server);
    move |app: &mut App, tx: &mut Tx| {
        let now = app.time();
        if let Some(main) = app.server_mut(&server)
            && main.submit_snooze_form(now)
        {
            composer::focus_shown(app, tx);
            crate::app::tidy::snooze_asked(app, now);
        }
    }
}

fn input(look: &Look, server: &Arc<str>, form: &Form, field: Field) -> El {
    let (typed, edited) = (Arc::clone(server), Arc::clone(server));
    let (key, words, placeholder) = match field {
        Field::Days => ("snooze-days", "Days", "0"),
        Field::Hours => ("snooze-hours", "Hours", "0"),
        Field::Minutes => ("snooze-minutes", "Minutes", "0"),
        Field::Date => ("snooze-date", "Date", "YYYY-MM-DD"),
        Field::Time => ("snooze-time", "Time", "HH:MM"),
    };
    let input = TextInput::new(form.field(field))
        .label(words)
        .placeholder(placeholder)
        .width(None)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.server_mut(&typed) {
                main.snooze_form_typed();
            }
        })
        .on_submit(submit(server))
        .on_edit(move |app: &mut App| app.text_on(&edited, |main| main.snooze_field(field)))
        .build(&look.kit)
        .key(key);
    col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(text(words).font(TINY).color(look.muted))
        .child(input)
}

pub fn view(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    crate::thread_menu_view::dialog(app, main, dark, layer);
    let shown = main;
    // The form is of the server whose thread it snoozes, shown or not.
    let Some((server, main)) = app.screen_with(main, |screen| screen.snooze_form().is_some())
    else {
        return;
    };
    let Some(form) = main.snooze_form() else {
        return;
    };
    let look = &app.look(dark);
    let (picked_on, cancelled, left) = (
        Arc::clone(&server),
        Arc::clone(&server),
        Arc::clone(&server),
    );
    let mode = SegmentedControl::new(
        &["Snooze for", "Date and time"],
        Some(usize::from(form.on_date)),
    )
    .label("Schedule type")
    .on_pick(move |app: &mut App, picked, _: &mut Tx| {
        if let Some(main) = app.server_mut(&picked_on) {
            main.show_snooze_by_date(picked == 1);
        }
    })
    .build(&look.kit)
    .key("snooze-mode");
    let fields = row().gap(8.0);
    let fields = if form.on_date {
        fields
            .child(input(look, &server, form, Field::Date))
            .child(input(look, &server, form, Field::Time))
    } else {
        fields
            .child(input(look, &server, form, Field::Days))
            .child(input(look, &server, form, Field::Hours))
            .child(input(look, &server, form, Field::Minutes))
    };
    let returns = (!form.on_date).then(|| {
        let said = form.length().map_or_else(
            || "Set a duration longer than zero.".to_owned(),
            |length| snooze::returns(app.now.saturating_add(length), app.now),
        );
        text(said).font(SMALL).color(look.text).wrap()
    });
    // The settings are those of the server that is shown.
    let edit = std::ptr::eq(main, shown).then(|| {
        let edited = Arc::clone(&server);
        Button::new("Edit snooze options")
            .icon(&icons::SETTINGS)
            .variant(ButtonVariant::Ghost)
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.server_mut(&edited) {
                    main.close_snooze_form();
                    main.open_setting("snooze-options", tx);
                }
            })
            .build(&look.kit)
            .key("snooze-edit-options")
            .press_on_return()
    });
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Neutral)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&cancelled) {
                main.close_snooze_form();
                composer::focus_shown(app, tx);
            }
        })
        .build(&look.kit)
        .key("snooze-cancel")
        .press_on_return();
    let confirm = Button::new("Snooze")
        .variant(ButtonVariant::Contrast)
        .on_press(submit(&server))
        .build(&look.kit)
        .key("snooze-confirm")
        .press_on_return();
    let card = col()
        .key("snooze-dialog")
        .role("dialog")
        .label("Custom snooze")
        .w(420.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, move |app: &mut App| {
            if let Some(main) = app.server_mut(&left) {
                main.close_snooze_form();
            }
        })
        .child(
            col()
                .gap(4.0)
                .child(text("Custom snooze").font(TITLE).color(look.text))
                .child(
                    text("Choose when snoozed threads return to your inbox.")
                        .font(SMALL)
                        .color(look.muted)
                        .wrap(),
                ),
        )
        .child(mode.autofocus())
        .child(fields)
        .children(returns)
        .children(form.error.map(|error| {
            row()
                .key("snooze-error")
                .role("alert")
                .child(text(error).font(SMALL_MEDIUM).color(look.failed).wrap())
        }))
        // By key: the time of return and an error come and go above it.
        .child(
            row()
                .key("snooze-actions")
                .gap(8.0)
                .children(edit)
                .child(el().grow(1.0))
                .child(cancel)
                .child(confirm),
        );
    layer.push(
        col()
            // Without a name it is drawn anew when something comes or goes before it.
            .key("snooze-question")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .px(24.0)
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}

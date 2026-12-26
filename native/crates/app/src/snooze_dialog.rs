//! The dialog of "Custom…" in a thread's snooze times (`CustomSnoozeDialog`).

use std::sync::Arc;

use rune::{Color, El, Key, KeyEvent, Mods, Tx, col, el, icon, row, text};
use rune_kit::{DatePicker, DateValue, Placement, Popover, SegmentedControl, TextInput, TimeField};
use talia_native_client::threads::snooze;
use talia_native_parts::button::{Button, Size, Variant};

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

/// One of the three fields of a length, with its "−" and "+" and its name under it.
fn amount(look: &Look, server: &Arc<str>, form: &Form, field: Field) -> El {
    let (typed, edited, stepped) = (Arc::clone(server), Arc::clone(server), Arc::clone(server));
    let (key, words, fewer, more) = match field {
        Field::Days => ("snooze-days", "Days", "Fewer days", "More days"),
        Field::Hours => ("snooze-hours", "Hours", "Fewer hours", "More hours"),
        Field::Minutes => ("snooze-minutes", "Minutes", "Fewer minutes", "More minutes"),
    };
    let input = TextInput::new(form.field(field))
        .label(words)
        .placeholder("0")
        .width(None)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.server_mut(&typed) {
                main.snooze_form_typed();
            }
        })
        .on_submit(submit(server))
        .on_edit(move |app: &mut App| app.text_on(&edited, |main| main.snooze_field(field)))
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let by = match event.key {
                Key::Up => 1,
                Key::Down => -1,
                _ => return false,
            };
            if let Some(main) = app.server_mut(&stepped) {
                main.step_snooze_field(field, by);
            }
            true
        })
        .build(&look.kit)
        .key(key);
    let step = |end: &str, name: &'static str, sign: &'static rune::Icon, by: i32| {
        let server = Arc::clone(server);
        let button = square(look, format!("{key}-{end}"), name, sign)
            // The field keeps the keyboard, and the Tab order its three stops.
            .focusable(false)
            .preserve_focus_on_press(true);
        // Off where there is no step to make; a press there still leaves the keyboard alone.
        if snooze::stepped(&form.field(field).text, by).is_none() {
            return button
                .disabled(true)
                .opacity(0.4)
                .hover_fill(Color::TRANSPARENT);
        }
        button.on_press(move |app: &mut App| {
            if let Some(main) = app.server_mut(&server) {
                main.step_snooze_field(field, by);
            }
        })
    };
    col()
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .gap(4.0)
        .items_center()
        .child(
            row()
                .w_full()
                .gap(4.0)
                .items_center()
                .child(step("less", fewer, &icons::MINUS, -1))
                .child(col().grow(1.0).min_w(0.0).child(input))
                .child(step("more", more, &icons::PLUS, 1)),
        )
        .child(text(words).font(TINY).color(look.muted))
}

/// A button that is only a sign.
fn square(look: &Look, key: String, name: &'static str, sign: &'static rune::Icon) -> El {
    row()
        .key(key)
        .role("button")
        .label(name)
        .w(24.0)
        .h(24.0)
        .items_center()
        .justify_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .child(icon(sign, 13.0).color(look.muted))
}

/// "Duration": the three fields, and when that returns.
fn length(app: &App, look: &Look, server: &Arc<str>, form: &Form) -> El {
    let said = form.length().map_or_else(
        || "Set a duration longer than zero.".to_owned(),
        |length| snooze::returns(app.now.saturating_add(length), app.now),
    );
    let returns = row()
        .key("snooze-returns")
        .gap(8.0)
        .px(10.0)
        .py(8.0)
        .radius(8.0)
        .fill(look.hover)
        .items_center()
        .child(icon(&icons::ALARM, 14.0).color(look.muted))
        .child(
            text(said)
                .font(SMALL)
                .color(look.text)
                .wrap()
                .min_w(0.0)
                .shrink(),
        );
    col()
        .gap(12.0)
        .child(
            col()
                .gap(6.0)
                .child(text("Duration").font(TINY).color(look.muted))
                .child(
                    row()
                        .gap(8.0)
                        .items_start()
                        .child(amount(look, server, form, Field::Days))
                        .child(amount(look, server, form, Field::Hours))
                        .child(amount(look, server, form, Field::Minutes)),
                ),
        )
        .child(returns)
}

/// "Date and time": the day, picked in a calendar, and the time of day.
fn moment(look: &Look, server: &Arc<str>, form: &Form) -> El {
    let (opened, edited, typed, sent) = (
        Arc::clone(server),
        Arc::clone(server),
        Arc::clone(server),
        submit(server),
    );
    let day = snooze::day_words((form.date.year(), form.date.month(), form.date.day()));
    let date = Button::new(day)
        .icon(&icons::CALENDAR_CLOCK)
        .size(Size::Xs)
        .variant(Variant::Secondary)
        .build(look.paint())
        .on_press(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.server_mut(&opened) {
                main.toggle_snooze_calendar();
            }
        })
        .key("snooze-date")
        .press_on_return();
    // Enter sends the dialog from the time as from any other field. The field
    // would keep it for itself, so it is taken before the field sees it.
    let time = TimeField::new(&form.time)
        .label("Time")
        .hour_12(talia_native_client::time::hour12())
        .key("snooze-time")
        .width(None)
        .on_change(move |app: &mut App, _| {
            if let Some(main) = app.server_mut(&typed) {
                main.snooze_form_typed();
            }
        })
        .on_edit(move |app: &mut App| app.snooze_time_on(&edited))
        .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let enter = event.key == Key::Enter && event.mods == Mods::default();
            if enter {
                sent(app, tx);
            }
            enter
        })
        .build(&look.kit);
    let named = |words: &'static str, control: El| {
        col()
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(0.0)
            .gap(6.0)
            .child(text(words).font(TINY).color(look.muted))
            .child(control)
    };
    row()
        .gap(8.0)
        .flex_wrap()
        .items_start()
        .child(named("Date", date))
        .child(named("Time", time))
}

/// The calendar that "Date" opens.
fn calendar(app: &App, look: &Look, server: &Arc<str>, form: &Form, layer: &mut Vec<El>) {
    let Some(state) = &form.calendar else {
        return;
    };
    let (edited, picked, left) = (Arc::clone(server), Arc::clone(server), Arc::clone(server));
    let mut days = DatePicker::new(state)
        .key("snooze-calendar")
        .locale(&talia_native_client::time::system_place().1)
        .on_edit(move |app: &mut App| app.snooze_calendar_on(&edited))
        .on_select(move |app: &mut App, day| {
            if let Some(main) = app.server_mut(&picked) {
                main.pick_snooze_day(day);
            }
        });
    let today = snooze::today(app.now);
    if let Some(today) = today.and_then(|(year, month, day)| DateValue::new(year, month, day)) {
        days = days.today(today).min(today);
    }
    Popover::new("snooze-calendar-popover")
        .anchor_key("snooze-date")
        .label("Choose snooze date")
        .placement(Placement::Bottom)
        .padding(8.0)
        .open(true)
        .on_close(move |app: &mut App| {
            if let Some(main) = app.server_mut(&left) {
                main.close_snooze_calendar();
            }
        })
        .child(days.build(&look.kit))
        .build_overlay(&look.kit, layer);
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
    let fields = if form.on_date {
        moment(look, &server, form).key("snooze-moment")
    } else {
        length(app, look, &server, form).key("snooze-length")
    };
    let closed = Arc::clone(&server);
    let close = square(look, "snooze-close".to_owned(), "Close", &icons::CLOSE)
        .focusable(true)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&closed) {
                main.close_snooze_form();
                composer::focus_shown(app, tx);
            }
        })
        .press_on_return();
    // The settings are those of the server that is shown.
    let edit = std::ptr::eq(main, shown).then(|| {
        let edited = Arc::clone(&server);
        Button::new("Edit snooze options")
            .icon(&icons::SETTINGS)
            .size(Size::Xs)
            .variant(Variant::Ghost)
            .build(look.paint())
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.server_mut(&edited) {
                    main.close_snooze_form();
                    main.open_setting("snooze-options", tx);
                }
            })
            .key("snooze-edit-options")
            .press_on_return()
    });
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.server_mut(&cancelled) {
                main.close_snooze_form();
                composer::focus_shown(app, tx);
            }
        })
        .key("snooze-cancel")
        .press_on_return();
    let confirm = Button::new("Snooze")
        .variant(Variant::Default)
        .size(Size::Xs)
        .shortcut("↵")
        .build(look.paint())
        .on_press(submit(&server))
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
            row()
                .gap(8.0)
                .items_start()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(text("Custom snooze").font(TITLE).color(look.text))
                        .child(
                            text("Choose when snoozed threads return to your inbox.")
                                .font(SMALL)
                                .color(look.muted)
                                .wrap(),
                        ),
                )
                .child(close),
        )
        .child(mode.autofocus())
        .child(fields)
        .children(form.error.map(|error| {
            col()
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
    calendar(app, look, &server, form, layer);
}

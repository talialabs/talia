//! The dialog of "Custom…" in a thread's snooze times (`CustomSnoozeDialog`).

use std::sync::Arc;

use rune::{Color, El, Key, KeyEvent, Mods, Tx, col, icon, row, text};
use rune_kit::{DatePicker, DateValue, Placement, Popover, TextInput, TimeField};
use talia_native_client::threads::snooze;
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::choices::{Choice, Segmented};
use talia_native_parts::dialog::Dialog;

use crate::app::threads::snooze_form::{Field, Form};
use crate::app::{App, Main};
use crate::composer;
use crate::icons;
use crate::look::{Look, SMALL, TINY};

/// `max-w-md`, as on the web.
const WIDE: f32 = 448.0;

/// "Cancel" and the cross: the message field has the keyboard afterwards.
fn leave(server: &Arc<str>) -> impl Fn(&mut App, &mut Tx) + 'static {
    let server = Arc::clone(server);
    move |app, tx| {
        if let Some(main) = app.server_mut(&server) {
            main.close_snooze_form();
            composer::focus_shown(app, tx);
        }
    }
}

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
        .help(name)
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
        .size(Size::Compact)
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
    let modes = [
        (false, "snooze-by-length", "Snooze for"),
        (true, "snooze-by-date", "Date and time"),
    ];
    let mode = Segmented::new("snooze-mode", "Schedule type")
        .choices(modes.map(|(by_date, key, words)| {
            let picked_on = Arc::clone(&server);
            let one = Choice::new(key, words, form.on_date == by_date);
            one.on_press(move |app: &mut App| {
                if let Some(main) = app.server_mut(&picked_on) {
                    main.show_snooze_by_date(by_date);
                }
            })
        }))
        .autofocus()
        .build(look.paint());
    let fields = if form.on_date {
        moment(look, &server, form).key("snooze-moment")
    } else {
        length(app, look, &server, form).key("snooze-length")
    };
    let closed = Arc::clone(&server);
    // What had the keyboard before has it again.
    let close = move |app: &mut App| {
        if let Some(main) = app.server_mut(&closed) {
            main.close_snooze_form();
        }
    };
    // The settings are those of the server that is shown.
    let edit = std::ptr::eq(main, shown).then(|| {
        let edited = Arc::clone(&server);
        Button::new("Edit snooze options")
            .icon(&icons::SETTINGS)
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
        .build(look.paint())
        .on_press(leave(&server))
        .key("snooze-cancel")
        .press_on_return();
    let confirm = Button::new("Snooze")
        .variant(Variant::Default)
        .shortcut("↵")
        .build(look.paint())
        .on_press(submit(&server))
        .key("snooze-confirm")
        .press_on_return();
    let title = "Custom snooze";
    let dialog = Dialog::new("snooze-question", "snooze-dialog", title, close)
        .wide(WIDE)
        .words("Choose when snoozed threads return to your inbox.")
        .cross("snooze-close", &icons::CLOSE)
        .cross_does(leave(&server))
        // What was entered is not lost by a press beside it.
        .closes_outside(form.is_untouched())
        .body([row().child(mode), fields])
        .error(form.error.map(str::to_owned))
        .foot([cancel, confirm]);
    let dialog = match edit {
        Some(edit) => dialog.left(edit),
        None => dialog,
    };
    layer.push(dialog.build(look.paint()));
    calendar(app, look, &server, form, layer);
}

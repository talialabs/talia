//! "Snooze" on the Threads page: the choices of every snooze menu, one row each, and what the menu
//! says now.

use rune::{El, Icon, Key, KeyEvent, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Select, SelectOption, TextInput};
use talia_native_client::snooze_options::{self as options, Choice, Day, MOST, Preview, Unit};

use crate::app::snooze_options::Row;
use crate::app::{App, Main, Screen, settings};
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::preferences_view::marked;
use crate::settings_page::{card, heading, setting_noted};

const ID: &str = "snooze-options";

/// The section; none for one project, which cannot have choices of its own.
/// Below this a row has its preview and remove button on a line of their own.
const ONE_LINE: f32 = 592.0;

pub(crate) fn section(
    look: &Look,
    app: &App,
    main: &Main,
    column: f32,
    layer: &mut Vec<El>,
) -> Option<El> {
    if main.settings_scope().is_some() {
        return None;
    }
    let list = main.snooze_listed(app.now);
    let back = (!options::same(&list, &options::defaults())).then(|| reset(look));
    let words = setting_noted(
        look,
        "Snooze options",
        "Choices in every snooze menu, listed soonest first. Weekdays mean the next one after \
         today.",
        None,
        back,
        Vec::new(),
    );
    let previews = options::previews(&list, app.now);
    let rows = main.snooze_rows(app.now);
    let rows = rows
        .into_iter()
        .zip(previews)
        .enumerate()
        .map(|(at, (one, preview))| {
            let stacked = column < ONE_LINE;
            line(look, main, layer, one, (at + 1, stacked), preview)
        })
        .collect::<Vec<_>>();
    let lines = options::menu(&list, app.now);
    let menu = col()
        .key("snooze-menu")
        .gap(3.0)
        .child(text("Menu now").font(SMALL).color(look.muted))
        .children(
            lines
                .into_iter()
                .map(|line| text(line).font(SMALL).color(look.text)),
        );
    let full = list.len() >= MOST;
    let add = Button::new("Add option")
        .icon(&icons::PLUS)
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .disabled(full)
        .on_press(|app: &mut App| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                main.add_snooze_option(now);
            }
        })
        .build(&look.kit)
        .key("snooze-add");
    let most = full.then(|| {
        text(format!("Up to {MOST} options"))
            .font(TINY)
            .color(look.muted)
    });
    let list = col()
        .key("snooze-list")
        .px(16.0)
        .pb(14.0)
        .gap(8.0)
        .children(rows)
        .child(menu)
        .child(
            row()
                .key("snooze-grow")
                .gap(8.0)
                .items_center()
                .child(add)
                .children(most),
        )
        .on_focus_within_change(|app: &mut App, within: bool, _: &mut Tx| {
            // An open list of a row is drawn outside the card and counts as inside.
            if !within
                && let Some(main) = app.main_mut()
                && !matches!(
                    main.choosing(),
                    Some(settings::Choice::SnoozeWhen(_) | settings::Choice::SnoozeUnit(_))
                )
            {
                main.settle_snooze_rows();
            }
        });
    let entry = marked(look, main, ID, col().child(words).child(list));
    Some(
        col()
            .key("section-Snooze")
            .gap(10.0)
            .child(heading(look, "Snooze"))
            .child(card(look, vec![entry])),
    )
}

fn reset(look: &Look) -> El {
    el().key(format!("reset-{ID}"))
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Reset snooze options to default")
        .help("Reset snooze options to default")
        .hover_fill(look.hover)
        .child(icon(&icons::RESET, 12.0).color(look.muted))
        .on_press(|app: &mut App| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                main.reset_snooze_options(now);
            }
        })
}

fn small(
    look: &Look,
    key: String,
    label: String,
    sign: &'static Icon,
    press: impl Fn(&mut Main, talia_native_client::time::Millis) + 'static,
) -> El {
    el().key(key)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label.clone())
        .help(label)
        .hover_fill(look.hover)
        .child(icon(sign, 14.0).color(look.muted))
        .on_press(move |app: &mut App| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                press(main, now);
            }
        })
}

/// A select of one row, closed by the same choice as every select of the settings.
fn select(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    (choice, key, name): (settings::Choice, String, &'static str),
    (list, current): (Vec<SelectOption>, usize),
    then: impl Fn(&mut Main, usize, talia_native_client::time::Millis) + Clone + 'static,
) -> El {
    let current = current.to_string();
    Select::options(key, list)
        .label(name)
        .current(Some(current.as_str()))
        .open(main.choosing() == Some(choice))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(choice);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        })
        .on_choose(move |app: &mut App, at, _| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                main.close_choice();
                if let Ok(at) = at.parse() {
                    then(main, at, now);
                }
            }
        })
        .build(&look.kit, layer)
}

fn numbered<'a>(words: impl Iterator<Item = &'a str>) -> Vec<SelectOption> {
    words
        .enumerate()
        .map(|(at, words)| SelectOption::new(at.to_string(), words.to_owned()))
        .collect()
}

fn line(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    one: &Row,
    (number, stacked): (usize, bool),
    preview: Preview,
) -> El {
    let key = one.key;
    let day = match one.choice() {
        Choice::After(_) => None,
        Choice::At(day, _) => Some(*day),
    };
    let when = std::iter::once("In").chain(Day::ALL.iter().map(|day| day.label()));
    let current = day
        .and_then(|day| Day::ALL.iter().position(|one| *one == day))
        .map_or(0, |at| at + 1);
    let when = select(
        look,
        main,
        layer,
        (
            settings::Choice::SnoozeWhen(key),
            format!("snooze-when-{key}"),
            "When",
        ),
        (numbered(when), current),
        move |main, at, now| {
            let day = at.checked_sub(1).and_then(|at| Day::ALL.get(at).copied());
            main.set_snooze_when(key, day, now);
        },
    );
    let fields: Vec<El> = if day.is_none() {
        let amount = field(
            look,
            &one.amount,
            key,
            ("Amount", "snooze-amount", 48.0),
            |main, key| main.snooze_amount_field(key),
        );
        let less = small(
            look,
            format!("snooze-less-{key}"),
            "Decrease".to_owned(),
            &icons::MINUS,
            move |main, now| main.step_snooze(key, -1, now),
        );
        let more = small(
            look,
            format!("snooze-more-{key}"),
            "Increase".to_owned(),
            &icons::PLUS,
            move |main, now| main.step_snooze(key, 1, now),
        );
        let unit = one.unit();
        let amount_now = one.amount_now();
        let units = numbered(Unit::ALL.iter().map(|unit| unit.label(amount_now)));
        let at = Unit::ALL.iter().position(|one| *one == unit).unwrap_or(0);
        let unit = select(
            look,
            main,
            layer,
            (
                settings::Choice::SnoozeUnit(key),
                format!("snooze-unit-{key}"),
                "Unit",
            ),
            (units, at),
            move |main, at, now| {
                if let Some(unit) = Unit::ALL.get(at) {
                    main.set_snooze_unit(key, *unit, now);
                }
            },
        );
        let stepper = row()
            .key(format!("snooze-stepper-{key}"))
            .gap(2.0)
            .items_center()
            .child(less)
            .child(amount)
            .child(more);
        vec![stepper, unit]
    } else {
        let time = field(
            look,
            &one.time,
            key,
            ("Time", "snooze-time", 64.0),
            |main, key| main.snooze_time_field(key),
        );
        vec![text("at").font(SMALL).color(look.muted), time]
    };
    let said = match preview {
        Preview::Offered { label, when } => row()
            .gap(8.0)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(text(label).font(SMALL).color(look.text)),
            )
            .child(text(when).font(SMALL).color(look.muted)),
        Preview::Left(words) => row().child(text(words).font(SMALL).color(look.muted)),
    };
    let remove = small(
        look,
        format!("snooze-remove-{key}"),
        format!("Remove snooze option {number}"),
        &icons::CLOSE,
        move |main, now| main.remove_snooze_option(key, now),
    );
    let kind = col().key(format!("snooze-kind-{key}")).w(120.0).child(when);
    let said = col()
        .key(format!("snooze-said-{key}"))
        .grow(1.0)
        .min_w(0.0)
        .child(said);
    let option = if stacked {
        let asked = row()
            .key(format!("snooze-asked-{key}"))
            .gap(8.0)
            .items_center()
            .child(kind)
            .children(fields);
        let told = row()
            .key(format!("snooze-told-{key}"))
            .gap(8.0)
            .items_center()
            .child(said)
            .child(remove);
        col().gap(4.0).child(asked).child(told)
    } else {
        row()
            .gap(8.0)
            .items_center()
            .child(kind)
            .children(fields)
            .child(said)
            .child(remove)
    };
    option
        .key(format!("snooze-option-{key}"))
        .role("group")
        .label(format!("Snooze option {number}"))
}

fn edited(
    app: &mut App,
    key: u64,
    of: fn(&mut Main, u64) -> Option<&mut TextEdit>,
) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match of(main, key) {
            Some(field) => field,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// A typed field of a row: taken on Return and when it is left, put back by Escape.
fn field(
    look: &Look,
    value: &TextEdit,
    key: u64,
    (name, id, width): (&'static str, &'static str, f32),
    of: fn(&mut Main, u64) -> Option<&mut TextEdit>,
) -> El {
    TextInput::new(value)
        .label(name)
        .width(Some(width))
        .text_style(SMALL)
        .on_edit(move |app: &mut App| edited(app, key, of))
        .on_change(move |app: &mut App, _: &mut Tx| {
            let now = app.now;
            if let Some(main) = app.main_mut() {
                main.hold_snooze_rows(now);
                main.snooze_typed(key);
            }
        })
        .on_submit(move |app: &mut App, _: &mut Tx| commit(app, key))
        .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            event.key == Key::Escape
                && app
                    .main_mut()
                    .is_some_and(|main| main.revert_snooze_row(key))
        })
        .build(&look.kit)
        .key(format!("{id}-{key}"))
        .on_focus_change(move |app: &mut App, focused, _: &mut Tx| {
            if !focused {
                commit(app, key);
            }
        })
}

fn commit(app: &mut App, key: u64) {
    let now = app.now;
    if let Some(main) = app.main_mut() {
        main.commit_snooze_row(key, now);
    }
}

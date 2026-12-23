//! The general, chat, thread and diff settings, for whom they hold, and finding one: what is drawn.

use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Select, SelectOption, TextInput};
use talia_native_client::preferences::{self, Control, Item, Setting, TABLE};

use crate::app::preferences::page_of;
use crate::app::settings::Choice;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::settings_page::{card, heading, setting, switch};

pub(crate) fn chat(look: &Look, _app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    page(look, main, layer, "chat")
}

pub(crate) fn diffs(look: &Look, _app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    page(look, main, layer, "diffs")
}

pub(crate) fn appearance(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    page(look, main, layer, "appearance")
}

/// The sections of the table's settings of one page.
fn page(look: &Look, main: &Main, layer: &mut Vec<El>, web: &str) -> El {
    let entries: Vec<&Setting> = TABLE.iter().filter(|one| one.page == web).collect();
    let sections = entries
        .chunk_by(|a, b| a.section == b.section)
        .map(|section| {
            let name = section[0].section;
            let rows = section
                .iter()
                .map(|one| entry(look, main, layer, one))
                .collect();
            col()
                .key(format!("section-{name}"))
                .gap(10.0)
                .child(heading(look, name))
                .child(card(look, rows))
        });
    col()
        .key(format!("settings-{web}"))
        .gap(16.0)
        .children(sections)
}

/// A row of the settings page that a search can lead to: it has the key, and the mark when it was
/// just found.
pub(crate) fn marked(look: &Look, main: &Main, id: &str, row: El) -> El {
    let row = row.key(format!("setting-{id}"));
    if main.marked_setting() == Some(id) {
        row.fill(look.hover)
    } else {
        row
    }
}

fn title_of(one: &Setting) -> &'static str {
    preferences::item(one.id).map_or(one.label, |item| item.title.as_str())
}

/// One setting of the table: its title, what it means, its control, and the way back.
pub(crate) fn entry(look: &Look, main: &Main, layer: &mut Vec<El>, one: &'static Setting) -> El {
    let value = main.setting_value(one);
    let back = (!preferences::is_default(one, &value)).then(|| back(look, one));
    let control = match one.control {
        Control::Switch => {
            let on = value == true;
            switch(look, on)
                .key(format!("set-{}", one.id))
                .label(one.label)
                .on_press(move |app: &mut App| app.set_setting(one, (!on).into()))
        }
        Control::Select(choices) => {
            let options: Vec<SelectOption> = choices
                .iter()
                .enumerate()
                .map(|(at, choice)| SelectOption::new(at.to_string(), choice.label))
                .collect();
            let current = choices
                .iter()
                .position(|choice| choice.value.json() == value)
                .map(|at| at.to_string());
            let choice = Choice::Setting(one.id);
            Select::options(format!("set-{}", one.id), options)
                .label(one.label)
                .current(current.as_deref())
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
                    if let Some(main) = app.main_mut() {
                        main.close_choice();
                    }
                    if let Some(chosen) = at.parse::<usize>().ok().and_then(|at| choices.get(at)) {
                        app.set_setting(one, chosen.value.json());
                    }
                })
                .build(&look.kit, layer)
        }
        // Drawn by the pages that have them, until one of the table needs them.
        Control::Number { .. } | Control::Text { .. } => el(),
    };
    let about = preferences::about(one, main.device());
    marked(
        look,
        main,
        one.id,
        setting(look, title_of(one), &about, back, vec![control]),
    )
}

/// The arrow that takes a setting back to what it is when never set.
fn back(look: &Look, one: &'static Setting) -> El {
    el().key(format!("reset-{}", one.id))
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .role("button")
        .focusable(true)
        .label(one.reset)
        .help(one.reset)
        .hover_fill(look.hover)
        .child(icon(&icons::RESET, 12.0).color(look.muted))
        .on_press(move |app: &mut App| app.set_setting(one, one.default.json()))
}

fn search_text(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.preferences.search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// The arrows move over what was found, Escape empties the field before it closes the page.
fn search_key(app: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Down => main.move_setting(true),
        Key::Up => main.move_setting(false),
        Key::Escape if !main.preferences.search.text.is_empty() => main.clear_search(),
        _ => return false,
    }
    true
}

/// The field at the head of the pages' list.
pub(crate) fn search_field(look: &Look, main: &Main) -> El {
    let field = TextInput::new(&main.preferences.search)
        .label("Search settings")
        .placeholder("Search settings")
        .width(None)
        .height(32.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.search_typed();
            }
        })
        .on_submit(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_found_setting(tx);
            }
        })
        .on_edit(search_text)
        .build(&look.kit)
        .key("settings-search")
        .on_key_preview(search_key);
    col().key("settings-search-box").pb(10.0).child(field)
}

fn result(look: &Look, item: &'static Item, active: bool) -> El {
    let page = page_of(&item.page).map_or("", crate::app::settings::Page::name);
    let found = col()
        .key(format!("found-{}", item.id))
        .role("button")
        .focusable(true)
        .label(format!("{}, {page}", item.title))
        .checked(active)
        .px(10.0)
        .py(6.0)
        .gap(2.0)
        .radius(8.0)
        .child(text(item.title.clone()).font(TITLE).color(look.text).wrap())
        .child(text(page).font(TINY).color(look.faint))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_setting(&item.id, tx);
            }
        });
    if active {
        found.fill(look.hover)
    } else {
        found.hover_fill(look.hover)
    }
}

/// What the search has found; none while nothing is searched for.
pub(crate) fn results(look: &Look, main: &Main) -> Option<El> {
    if main.preferences.search.text.trim().is_empty() {
        return None;
    }
    let found = main.found_settings();
    let active = main.active_setting(found.len());
    let empty = found.is_empty().then(|| {
        row()
            .key("no-settings")
            .role("status")
            .px(10.0)
            .py(12.0)
            .child(text("No settings found").font(SMALL).color(look.muted))
    });
    let rows = found
        .iter()
        .enumerate()
        .map(|(at, item)| result(look, item, at == active));
    Some(
        col()
            .key("settings-results")
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .gap(2.0)
            .children(empty)
            .children(rows),
    )
}

//! The general, chat, thread and diff settings, for whom they hold, and finding one: what is drawn.

use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Select, SelectOption, TextArea, TextInput};
use serde_json::Value;
use talia_native_client::browser_settings;
use talia_native_client::preferences::{self, Control, Held, Item, Setting, TABLE};
use talia_native_client::shell::groups::Mode;
use talia_native_parts::switch::Switch;

use crate::alerts_view;
use crate::app::preferences::{SCOPED_PAGES, page_with};
use crate::app::settings::{Choice, Page};
use crate::app::settings_scope::{Of, Offered};
use crate::app::{App, Main, Screen};
use crate::browser_settings_view;
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::prose::Prose as _;
use crate::settings_page::{card, heading, setting_noted, switch};
use crate::window_frame_view;

/// Notifications, then the sidebar's and the questions' settings, as the web app's General.
pub(crate) fn general(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let notifications = alerts_view::settings(look, app, main, layer);
    let sidebar = section(look, main, layer, "general", "Sidebar", Vec::new());
    // The question about quitting stands last, as in the web app.
    let quit = window_frame_view::confirmation(look, app, main, layer);
    let asked = section_then(look, main, layer, "general", "Confirmations", vec![quit]);
    let display = section(look, main, layer, "general", "Display", Vec::new());
    col()
        .key("settings-general")
        .gap(16.0)
        .child(notifications)
        .child(sidebar)
        .child(asked)
        .child(display)
}

pub(crate) fn chat(look: &Look, _app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    page(look, main, layer, "chat")
}

pub(crate) fn diffs(look: &Look, _app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    page(look, main, layer, "diffs")
}

/// The sections of the table's settings of one page.
pub(crate) fn page(look: &Look, main: &Main, layer: &mut Vec<El>, web: &str) -> El {
    let entries: Vec<&Setting> = TABLE.iter().filter(|one| one.page == web).collect();
    let sections: Vec<El> = entries
        .chunk_by(|a, b| a.section == b.section)
        .map(|entries| section(look, main, layer, web, entries[0].section, Vec::new()))
        .collect();
    col()
        .key(format!("settings-{web}"))
        .gap(16.0)
        .children(sections)
}

/// A heading and its card: the rows given, then the table's rows of that section of a page.
pub(crate) fn section(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    web: &str,
    name: &str,
    rows: Vec<El>,
) -> El {
    let table = table_rows(look, main, layer, web, name);
    titled(look, name, rows.into_iter().chain(table).collect())
}

/// [`section`], with the given rows after the table's.
fn section_then(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    web: &str,
    name: &str,
    rows: Vec<El>,
) -> El {
    let table = table_rows(look, main, layer, web, name);
    titled(look, name, table.into_iter().chain(rows).collect())
}

/// The table's rows of that section of a page.
fn table_rows(look: &Look, main: &Main, layer: &mut Vec<El>, web: &str, name: &str) -> Vec<El> {
    let shown = |one: &&Setting| {
        let holds = |key| preferences::setting(key);
        one.page == web
            && one.section == name
            && browser_settings::offered(one.id)
            && one.with.and_then(holds).is_none_or(|other| {
                !matches!(main.setting_value(other), Value::Null | Value::Bool(false))
            })
    };
    let mut rows: Vec<El> = TABLE
        .iter()
        .filter(shown)
        .map(|one| entry(look, main, layer, one))
        .collect();
    rows.extend(browser_settings_view::after(look, main, web, name));
    rows
}

fn titled(look: &Look, name: &str, rows: Vec<El>) -> El {
    col()
        .key(format!("section-{name}"))
        .gap(10.0)
        .child(heading(look, name))
        .child(card(look, rows))
}

/// The picker of a project in the head of the pages that have one. For all servers it has the
/// projects of all of them; it is the sheet's own, for the page may go to another server with it.
pub(crate) fn scope_picker(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    layer: &mut Vec<El>,
) -> Option<El> {
    if !SCOPED_PAGES.contains(&page) {
        return None;
    }
    let projects = app.settings_projects();
    let named = |title: &str| projects.iter().filter(|one| one.title == title).count();
    // By its own id, which only another server's copy could have too.
    let same = |id: &str| projects.iter().filter(|one| one.of.project == id).count();
    let id = |one: &Offered| {
        if same(&one.of.project) > 1 {
            format!("{}/{}", one.of.server, one.of.project)
        } else {
            one.of.project.clone()
        }
    };
    let all = std::iter::once(SelectOption::new("", "All projects"));
    let each = projects.iter().map(|one| {
        let option = SelectOption::new(id(one), one.title.clone());
        if named(&one.title) > 1 {
            option.detail(one.detail.clone())
        } else {
            option
        }
    });
    let options: Vec<_> = all.chain(each).collect();
    let current = projects.iter().find(|one| one.current).map(id);
    let subject = { main.settings_about() }.and_then(|machine| app.server_screen(machine));
    let gone = current.is_none() && subject.unwrap_or(main).settings_scope().is_some();
    let chosen: Vec<(String, Of)> = projects
        .iter()
        .map(|one| (id(one), one.of.clone()))
        .collect();
    let mut select = Select::options("settings-scope", options)
        .label("Settings for")
        .current(Some(current.as_deref().unwrap_or_default()))
        .open(main.choosing() == Some(Choice::Scope))
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_choice(Choice::Scope);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
        })
        .on_choose(move |app: &mut App, id, _| {
            if let Some(main) = app.main_mut() {
                main.close_choice();
            }
            let of = chosen.iter().find(|(one, _)| one == id);
            app.choose_settings_project(of.map(|(_, of)| of.clone()));
        });
    if gone {
        select = select.current_label(Some("Unavailable selection".to_owned()));
    }
    Some(select.build(&look.kit, layer))
}

/// What a row says of where its value comes from, when that is worth saying.
pub(crate) fn source(look: &Look, main: &Main, key: &str) -> Option<El> {
    let settings = main.held_settings();
    let words = match main.settings_scope() {
        Some(project) if preferences::scoped(key) => {
            if preferences::overridden(&settings, project, key) {
                "Set for this project".to_owned()
            } else {
                "Same as all projects".to_owned()
            }
        }
        Some(_) => return None,
        None => match preferences::overriding(&settings, key) {
            0 => return differs(look, main, key),
            1 => "1 project override".to_owned(),
            count => format!("{count} project overrides"),
        },
    };
    let words = text(words).font(TINY).color(look.faint);
    Some(noted(Some(words), said_differs(look, main, key)))
}

/// Where a setting is not on every server what it is here, and the button that makes it so. None
/// where it is the same, or the page is about one server.
pub(crate) fn differs(look: &Look, main: &Main, key: &str) -> Option<El> {
    let said = said_differs(look, main, key)?;
    Some(noted(None, Some(said)))
}

/// The two lines a row can have under its words. The box is there with either, so that the button
/// is the same one when the other line comes or goes.
fn noted(from: Option<El>, differs: Option<El>) -> El {
    let from = from.map(|from| from.key("from"));
    col().key("note").gap(3.0).children(from).children(differs)
}

fn said_differs(look: &Look, main: &Main, key: &str) -> Option<El> {
    let varied = main.differs_on(key)?;
    // Pressed: the line says so until the servers have answered, and the button is not there to
    // be pressed again.
    if main.handed_out(key) {
        let names: Vec<String> = varied.on.iter().map(|one| one.name.clone()).collect();
        let saving = format!("Saving on {}…", listed(&names));
        let saving = text(saving).font(TINY).color(look.muted);
        return Some(row().key("differs").gap(6.0).items_center().child(saving));
    }
    let there: Vec<String> = { varied.on.iter() }
        .map(|one| format!("{} ({})", one.name, shortened(&one.value)))
        .collect();
    let said = format!("Different on {}", listed(&there));
    let key = key.to_owned();
    let button = Button::new("Use this everywhere")
        .variant(ButtonVariant::Ghost)
        .control_size(ControlSize::Small);
    let id = format!("everywhere-{key}");
    let button = button.on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.use_everywhere(&key);
        }
    });
    let button = varied.aligns.then(|| button.build(&look.kit).key(id));
    Some(
        row()
            .key("differs")
            .gap(6.0)
            .items_center()
            .flex_wrap()
            .child(text(said).font(TINY).color(look.muted).wrap())
            .children(button),
    )
}

/// The first line of a value, which may be instructions of any length.
fn shortened(value: &str) -> String {
    const MOST: usize = 40;
    let line = value.lines().next().unwrap_or_default();
    let mut short: String = line.chars().take(MOST).collect();
    if short.len() < value.len() {
        short.push('…');
    }
    short
}

/// A switch of the servers', and whether it counts as on. Where it is not the same on all that the
/// page is about its knob stands in the middle, and the first press turns it on everywhere
/// (`ScopedSwitch.tsx`).
pub(crate) fn switch_of(look: &Look, main: &Main, key: &str, on: bool) -> (El, bool) {
    let mixed = main.is_mixed(key);
    let on = on && !mixed;
    (Switch::new(on).mixed(mixed).build(look.paint()), on)
}

/// On a page about all servers, a part that is of the shown one alone says so.
pub(crate) fn only_here(look: &Look, main: &Main, what: &str) -> Option<El> {
    (!main.settings_go_to().is_empty()).then(|| {
        text(format!("{what} {} only.", main.machine_name()))
            .key("only-here")
            .font(SMALL)
            .color(look.muted)
            .wrap()
    })
}

/// `a`, `a and b`, `a, b and c`.
pub(crate) fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// In a project, a setting that only all projects share: said instead of its control.
pub(crate) fn shared(look: &Look, main: &Main, key: &str) -> Option<El> {
    (main.settings_scope().is_some() && !preferences::scoped(key)).then(|| {
        text("Set for all projects")
            .key(format!("shared-{key}"))
            .font(SMALL)
            .color(look.faint)
    })
}

/// The arrow of a row that draws itself: in a project it leads back to what all projects have,
/// else to the default when `changed`.
pub(crate) fn way_back(
    look: &Look,
    main: &Main,
    id: &str,
    (key, label): (&'static str, &'static str),
    changed: bool,
    reset: impl Fn(&mut Main) + Clone + 'static,
) -> Option<El> {
    let settings = main.held_settings();
    match main.settings_scope() {
        Some(project) if preferences::scoped(key) => {
            preferences::overridden(&settings, project, key)
                .then(|| arrow(look, id, label, move |main| main.inherit(key)))
        }
        Some(_) => None,
        None => changed.then(|| arrow(look, id, label, reset)),
    }
}

/// [`marked`] around a row that has a key of its own, which it keeps.
pub(crate) fn around(look: &Look, main: &Main, id: &str, row: El) -> El {
    marked(look, main, id, col().child(row))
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
    let server = one.held == Held::Server;
    // A row that hangs on its own key has its arrow on the row above.
    let changed = !preferences::is_default(one, &value) && one.with != Some(one.key)
        || one.key == browser_settings::ENGINE
            && main.device().value(browser_settings::CUSTOM_URL).as_str() > Some("");
    // The writing style's arrow also stands for its own instructions, drawn under it.
    let instructed = one.id == "source-control-writing-style" && {
        let kept = main.setting_value(&preferences::INSTRUCTIONS);
        !preferences::is_default(&preferences::INSTRUCTIONS, &kept)
    };
    let changed = changed || instructed;
    let settings = main.held_settings();
    let back = match main.settings_scope() {
        Some(project) if server && preferences::scoped(one.key) => {
            preferences::overridden(&settings, project, one.key)
        }
        Some(_) if server => false,
        _ => changed,
    };
    // A row with no words for its arrow has none, as in the web app.
    let back = (back && !one.reset.is_empty())
        .then(|| arrow(look, one.id, one.reset, move |main| main.take_back(one)));
    let elsewhere = server.then(|| shared(look, main, one.key)).flatten();
    let control = match elsewhere {
        Some(said) => Some(said),
        None => control(look, main, layer, one, &value),
    };
    let about = preferences::about_value(one, &value, main.device());
    let note = server.then(|| source(look, main, one.key)).flatten();
    // Several lines stand under the row's words, over its whole width.
    let long = matches!(one.control, Control::Text { long: true, .. });
    let (control, under) = if long
        && main
            .settings_scope()
            .is_none_or(|_| preferences::scoped(one.key))
    {
        (None, control)
    } else {
        (control, None)
    };
    let words = setting_noted(
        look,
        title_of(one),
        &about,
        note,
        back,
        control.into_iter().collect(),
    );
    let row = match under {
        Some(field) => col()
            .child(words)
            .child(col().px(16.0).pb(14.0).child(field)),
        None => words,
    };
    marked(look, main, one.id, row)
}

pub(crate) fn control(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    one: &'static Setting,
    value: &Value,
) -> Option<El> {
    let key = format!("set-{}", one.id);
    Some(match one.control {
        Control::Switch => {
            let (switch, on) = switch_of(look, main, one.key, *value == true);
            switch
                .key(key)
                .label(one.label)
                .on_press(move |app: &mut App| app.set_setting(one, (!on).into()))
        }
        Control::Grouping => {
            let on = value.as_str() != Some(Mode::Separate.id());
            switch(look, on)
                .key(key)
                .label(one.label)
                .on_press(move |app: &mut App| {
                    if let Some(main) = app.main_mut() {
                        main.set_project_grouping(!on);
                    }
                })
        }
        Control::Nullable { on: given } => {
            let (switch, on) = switch_of(look, main, one.key, !value.is_null());
            switch
                .key(key)
                .label(one.label)
                .on_press(move |app: &mut App| {
                    let next = if on { Value::Null } else { given.json() };
                    app.set_setting(one, next);
                })
        }
        Control::Select(choices) => {
            let options: Vec<SelectOption> = choices
                .iter()
                .enumerate()
                .map(|(at, choice)| SelectOption::new(at.to_string(), choice.label))
                .collect();
            let current = choices
                .iter()
                .position(|choice| choice.value.json() == *value)
                .map(|at| at.to_string());
            let choice = Choice::Setting(one.id);
            Select::options(key, options)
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
        Control::Number { unit, .. } => {
            let field = TextInput::new(main.setting_field(one.id)?)
                .label(one.label)
                .width(Some(64.0))
                .text_style(SMALL)
                .on_edit(move |app: &mut App| typed(app, one.id))
                .on_change(move |app: &mut App, _: &mut Tx| touched(app, one))
                .on_submit(move |app: &mut App, _: &mut Tx| commit(app, one))
                .on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
                    reverted(app, one, event)
                })
                .build(&look.kit)
                .key(key)
                // The editor inside takes the focus, not the field's box.
                .on_focus_within_change(move |app: &mut App, within, _: &mut Tx| {
                    if !within {
                        commit(app, one);
                    }
                });
            row()
                .gap(8.0)
                .items_center()
                .child(field)
                .child(text(unit).font(SMALL).color(look.muted))
        }
        Control::Text {
            placeholder,
            long: false,
        } => TextInput::new(main.setting_field(one.id)?)
            .label(one.label)
            .placeholder(placeholder)
            .width(Some(240.0))
            .text_style(SMALL)
            .on_edit(move |app: &mut App| typed(app, one.id))
            .on_change(move |app: &mut App, _: &mut Tx| touched(app, one))
            .on_submit(move |app: &mut App, _: &mut Tx| commit(app, one))
            .build(&look.kit)
            .key(key)
            .on_focus_within_change(move |app: &mut App, within, _: &mut Tx| {
                if !within {
                    commit(app, one);
                }
            }),
        Control::Text {
            placeholder,
            long: true,
        } => TextArea::new(main.setting_field(one.id)?)
            .label(one.label)
            .placeholder(placeholder)
            .width(None)
            .rows(4)
            .on_edit(move |app: &mut App| typed(app, one.id))
            .on_change(move |app: &mut App, _: &mut Tx| touched(app, one))
            .build(&look.kit)
            .prose()
            .key(key)
            .on_focus_within_change(move |app: &mut App, within, _: &mut Tx| {
                if !within {
                    commit(app, one);
                }
            }),
    })
}

fn typed<'a>(app: &'a mut App, id: &'static str) -> &'a mut TextEdit {
    app.field(|main| Some(main.setting_field_mut(id)))
}

fn touched(app: &mut App, one: &'static Setting) {
    if let Some(main) = app.main_mut() {
        main.setting_typed(one.id);
    }
}

fn commit(app: &mut App, one: &'static Setting) {
    if let Some(main) = app.main_mut() {
        main.commit_setting(one);
    }
}

/// Escape in a text saves what was typed and closes the page, as leaving a field does. A number is
/// taken back and the page stays: the days until a thread settles as in the web app
/// (`AutoSettleDaysInput`), and how many skipped runs are kept because the rest is deleted.
fn reverted(app: &mut App, one: &'static Setting, event: &KeyEvent) -> bool {
    event.key == Key::Escape
        && app
            .main_mut()
            .is_some_and(|main| main.revert_setting(one.id))
}

/// The arrow that takes a setting back.
fn arrow(
    look: &Look,
    id: &str,
    label: &'static str,
    press: impl Fn(&mut Main) + Clone + 'static,
) -> El {
    el().key(format!("reset-{id}"))
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label)
        .help(label)
        .hover_fill(look.hover)
        .child(icon(&icons::RESET, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
                // What this device keeps may change how the app looks.
                let device = main.device().clone();
                app.restyle(&device);
            }
        })
}

fn search_text(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.preferences.search,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// The arrows move over what was found, Escape empties the field before it closes the page.
fn search_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    match event.key {
        Key::Down => main.move_setting(true),
        Key::Up => main.move_setting(false),
        Key::Escape if !main.preferences.search.text.is_empty() => main.clear_search(),
        // The sidebar goes back to its strip of signs.
        Key::Escape if main.preferences.search_wide => {
            main.preferences.search_wide = false;
            tx.focus("settings-search-open", false);
        }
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

/// In the strip of signs: opens the sidebar with its search field.
pub(crate) fn search_sign(look: &Look) -> El {
    let sign = row()
        .key("settings-search-open")
        .h(32.0)
        .radius(8.0)
        .items_center()
        .justify_center()
        .role("button")
        .focusable(true)
        .label("Search settings")
        .help("Search settings")
        .hover_fill(look.hover)
        .child(icon(&icons::SEARCH, 15.0).color(look.muted))
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.preferences.search_wide = true;
                tx.focus("settings-search", false);
            }
        });
    col().key("settings-search-sign").pb(10.0).child(sign)
}

fn result(look: &Look, item: &'static Item, active: bool) -> El {
    let page = page_with(item).map_or("", crate::app::settings::Page::name);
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

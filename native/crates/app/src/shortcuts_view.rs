//! Every default key, keys that were changed, and switching between recent threads: what is drawn.

use std::collections::HashMap;

use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Menu, MenuItem, TextInput};
use talia_native_client::shortcuts::page::{self, Row, Source};

use crate::app::shortcuts::settings::{CAPTURE, Edit};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM};
use crate::settings_page::{card, heading};

const SEARCH: &str = "keybinding-search";
const WHEN: &str = "keybinding-when";
const PICK: &str = "keybinding-command-search";
const NEW: &str = "keybinding-new";

const KEYS_WIDTH: f32 = 128.0;
const WHEN_WIDTH: f32 = 160.0;
const END_WIDTH: f32 = 64.0;
/// Under this the table has the command on a line of its own and no head, as the web app's
/// (`@max-lg/keybindings`).
const TABLE_WIDTH: f32 = 512.0;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn search_text(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => main.binding_search_mut(),
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn when_text(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.binding_edit_mut() {
            Some(edit) => &mut edit.when,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn pick_text(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.binding_edit_mut().and_then(|e| e.picking.as_mut()) {
            Some(search) => search,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

pub(crate) fn page(look: &Look, main: &Main, column: f32, layer: &mut Vec<El>) -> El {
    let stacked = column < TABLE_WIDTH;
    let rows = main.binding_rows();
    let query = main.binding_search().text.trim().to_owned();
    let mac = cfg!(target_os = "macos");
    let found = page::matching(&rows, &query, mac);
    let edit = main.binding_edit();
    let adding = edit
        .filter(|edit| edit.row.is_none())
        .map(|edit| new_line(look, main, edit, &rows, stacked));
    let mut seen: HashMap<String, usize> = HashMap::new();
    let lines = found.iter().map(|line| {
        let id = line.id();
        let times = seen.entry(id.clone()).or_default();
        let key = format!("binding-{id}-{times}");
        *times += 1;
        entry(look, main, layer, line, &rows, stacked).key(key)
    });
    let table: Vec<El> = (!stacked)
        .then(|| head(look))
        .into_iter()
        .chain(adding)
        .chain(lines)
        .collect();
    let nothing = found.is_empty() && !query.is_empty();
    col()
        .key("keybindings")
        .gap(12.0)
        .child(toolbar(look, main))
        .child(heading(look, "Shortcuts"))
        .child(card(look, table).key("keybinding-table"))
        .children(nothing.then(|| {
            text(format!("No keybindings match “{query}”."))
                .role("status")
                .font(SMALL)
                .color(look.muted)
                .wrap()
        }))
}

fn toolbar(look: &Look, main: &Main) -> El {
    let search = TextInput::new(main.binding_search())
        .label("Search keybindings")
        .placeholder("Search keybindings")
        .width(None)
        .height(32.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(search_text)
        // Escape clears the words, and only from an empty field leaves the settings.
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let mut cleared = false;
            act(app, |main| {
                if event.key == Key::Escape && !main.binding_search().text.is_empty() {
                    main.clear_binding_search();
                    cleared = true;
                }
            });
            cleared
        })
        .build(&look.kit)
        .key(SEARCH);
    let file = main.server_config().value()["keybindingsConfigPath"]
        .as_str()
        .filter(|path| !path.is_empty())
        .map(str::to_owned);
    let open = Button::new("Open keybindings.json")
        .icon(&icons::FILE)
        .variant(ButtonVariant::Neutral)
        // As in the web app: off where there is no editor to open it with.
        .disabled(file.is_none() || main.preferred_editor().is_none())
        .on_press(move |app: &mut App| {
            if let Some(path) = &file {
                act(app, |main| {
                    main.open_path(path, None, "Unable to open keybindings file");
                });
            }
        })
        .build(&look.kit)
        .key("keybinding-file")
        .press_on_return();
    let adding = main.binding_edit().is_some_and(|edit| edit.row.is_none());
    let add = Button::new("Add keybinding")
        .icon(&icons::PLUS)
        .variant(ButtonVariant::Neutral)
        .disabled(adding)
        .on_press(|app: &mut App, tx: &mut Tx| {
            act(app, Main::add_binding);
            tx.focus(PICK, false);
        })
        .build(&look.kit)
        .key("keybinding-add")
        .press_on_return();
    row()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(col().grow(1.0).min_w(160.0).child(search))
        .child(open)
        .child(add)
}

fn head(look: &Look) -> El {
    let cell = |words: &str| text(words.to_owned()).font(TINY_MEDIUM).color(look.faint);
    row()
        .key("keybinding-head")
        .h(30.0)
        .px(16.0)
        .gap(12.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).child(cell("Command")))
        .child(col().w(KEYS_WIDTH).child(cell("Keys")))
        .child(col().w(WHEN_WIDTH).child(cell("When")))
        .child(el().w(END_WIDTH))
}

fn name(look: &Look, command: &str, source: Source) -> El {
    let badge = (source != Source::Default).then(|| {
        row()
            .h(18.0)
            .px(6.0)
            .radius(5.0)
            .center()
            .fill(look.hover)
            .child(text(source.name()).font(TINY).color(look.muted))
    });
    row()
        .grow(1.0)
        .min_w(0.0)
        .gap(6.0)
        .items_center()
        .child(
            text(page::label(command))
                .font(SMALL)
                .color(look.text)
                .truncate(),
        )
        .children(badge)
}

/// A part of a line that is pressed to change it.
fn pressable(look: &Look, key: &'static str, label: String) -> El {
    row()
        .key(key)
        .h(28.0)
        .min_w(0.0)
        .px(6.0)
        .gap(3.0)
        .radius(6.0)
        .items_center()
        .role("button")
        .focusable(true)
        .label(label)
        .hover_fill(look.hover)
}

/// The keys of a binding, each in its own cap, or "Unassigned".
fn caps(look: &Look, line: &Row) -> Vec<El> {
    let bound = line.binding.as_ref().filter(|_| !line.unassigned);
    let Some(rule) = bound else {
        return vec![text("Unassigned").font(SMALL).color(look.muted)];
    };
    page::caps(&rule.shortcut, cfg!(target_os = "macos"))
        .into_iter()
        .map(|cap| {
            row()
                .h(20.0)
                .min_w(20.0)
                .px(5.0)
                .radius(5.0)
                .center()
                .border(1.0, look.line)
                .fill(look.panel)
                .child(text(cap).font(TINY).color(look.muted))
        })
        .collect()
}

fn warning(look: &Look, commands: &[String]) -> Option<El> {
    let first = commands.first()?;
    let named = commands.iter().take(3).map(String::as_str);
    let words = match commands.len() {
        1 => format!("Conflicts with {first}."),
        2 | 3 => format!("Conflicts with {}.", named.collect::<Vec<_>>().join(", ")),
        _ => format!(
            "Conflicts with {}, and more.",
            named.collect::<Vec<_>>().join(", ")
        ),
    };
    let words =
        format!("{words} The most recent matching binding wins when both conditions can apply.");
    Some(
        el().key("conflict")
            .size(20.0, 20.0)
            .center()
            .role("img")
            .label(words.clone())
            .help(words)
            .child(icon(&icons::WARNING, 14.0).color(look.waiting)),
    )
}

/// One line at rest, or being changed.
fn entry(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    line: &Row,
    rows: &[Row],
    stacked: bool,
) -> El {
    let id = line.id();
    let edit = main
        .binding_edit()
        .filter(|edit| edit.row.as_deref() == Some(id.as_str()));
    let frame = if stacked { col() } else { row() };
    let frame = frame
        .role("group")
        .label(page::label(&line.command))
        .min_h(40.0)
        .px(16.0)
        .py(4.0);
    // The two halves of a stacked line share it.
    let part = move |width: f32| {
        let part = col();
        if stacked {
            part.grow(1.0).min_w(0.0)
        } else {
            part.w(width)
        }
    };
    let command = page::label(&line.command);
    let keys = match edit {
        Some(edit) => capture(look, edit, &command),
        None => {
            let shown = match line.binding.as_ref().filter(|_| !line.unassigned) {
                Some(rule) => page::shown(&rule.shortcut, cfg!(target_os = "macos")),
                None => "Unassigned".to_owned(),
            };
            let label = format!("Edit shortcut for {command}: {shown}");
            let line_id = id.clone();
            pressable(look, "keys", label)
                .children(caps(look, line))
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    act(app, |main| main.change_binding(&line_id, false));
                    tx.focus(CAPTURE, false);
                })
                .press_on_return()
        }
    };
    let changed = edit.is_some() && main.binding_changed();
    let condition = if line.unassigned && !changed {
        part(WHEN_WIDTH).child(
            text("No keyboard shortcut assigned. Click Unassigned to set one.")
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
    } else if let Some(edit) = edit.filter(|edit| edit.asking_when) {
        part(WHEN_WIDTH).child(field(look, edit, &command))
    } else {
        let when = edit.map_or(line.when.as_str(), |edit| &*edit.when.text);
        let words = if when.is_empty() { "Always" } else { when };
        let line_id = id.clone();
        part(WHEN_WIDTH).items_start().child(
            pressable(look, "when", format!("Edit when clause for {command}"))
                .max_w(WHEN_WIDTH)
                .max_w_full()
                .child(
                    text(words.to_owned())
                        .font(TINY)
                        .color(if when.is_empty() {
                            look.faint
                        } else {
                            look.muted
                        })
                        .truncate(),
                )
                .on_press(move |app: &mut App, tx: &mut Tx| {
                    act(app, |main| main.change_binding(&line_id, true));
                    tx.focus(WHEN, false);
                })
                .press_on_return(),
        )
    };
    let conflicts = match edit {
        Some(edit) => {
            let when = edit.condition().map(|node| page::words(node.as_ref()));
            let when = when.unwrap_or_else(|_| line.when.clone());
            let mac = cfg!(target_os = "macos");
            page::conflicts(rows, Some(&id), &edit.key, &when, mac)
        }
        None => line.conflicts.clone(),
    };
    let last = if changed {
        Some(save(look, main))
    } else {
        menu(look, main, layer, line)
    };
    let end = row()
        .w(END_WIDTH)
        .gap(4.0)
        .justify_end()
        .items_center()
        .children(warning(look, &conflicts))
        .children(last);
    let title = name(look, &line.command, line.source);
    let keys = part(KEYS_WIDTH).items_start().child(keys);
    // One tree at both widths: what records keys or is typed in keeps its place.
    let values = row()
        .gap(12.0)
        .items_center()
        .children([keys, condition, end]);
    if stacked {
        frame.child(title.h(28.0)).child(values)
    } else {
        frame.gap(12.0).items_center().child(title).child(values)
    }
}

/// Where the keys of the line are recorded.
fn capture(look: &Look, edit: &Edit, command: &str) -> El {
    let (words, color) = if edit.recording {
        ("Press shortcut".to_owned(), look.faint)
    } else if edit.key.is_empty() {
        ("Unassigned".to_owned(), look.faint)
    } else {
        (edit.key.clone(), look.text)
    };
    let border = if edit.recording { look.link } else { look.line };
    row()
        .key(CAPTURE)
        .w_full()
        .h(28.0)
        .px(8.0)
        .radius(6.0)
        .border(1.0, border)
        .items_center()
        .role("button")
        .focusable(true)
        // While it records it is on: another press has nothing to add.
        .checked(edit.recording)
        .label(format!("Keybinding for {command}: {words}"))
        .child(text(words).font(TINY).color(color).truncate())
        .on_press(|app: &mut App, tx: &mut Tx| {
            act(app, |main| {
                if let Some(edit) = main.binding_edit_mut() {
                    edit.recording = true;
                }
            });
            tx.focus(CAPTURE, false);
        })
        .on_focus_change(|app: &mut App, focused: bool, _: &mut Tx| {
            if !focused {
                act(app, |main| {
                    if let Some(edit) = main.binding_edit_mut() {
                        edit.recording = false;
                    }
                });
            }
        })
}

/// The condition's field, with what is wrong with it under it.
fn field(look: &Look, edit: &Edit, command: &str) -> El {
    let input = TextInput::new(&edit.when)
        .label(format!("When expression for {command}"))
        .placeholder("Always")
        .width(None)
        .height(28.0)
        .text_style(TINY)
        .on_edit(when_text)
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            act(app, Main::cancel_binding);
            true
        })
        .on_submit(|app: &mut App, _: &mut Tx| act(app, Main::save_binding))
        .build(&look.kit)
        .key(WHEN);
    let problem = match edit.condition() {
        Err(why) => Some(why.to_owned()),
        Ok(node) => {
            let unknown = page::unknown(node.as_ref());
            match unknown.as_slice() {
                [] => None,
                [one] => Some(format!("Unknown condition: {one}")),
                more => Some(format!("Unknown conditions: {}", more.join(", "))),
            }
        }
    };
    let color = if edit.condition().is_err() {
        look.failed
    } else {
        look.waiting
    };
    col()
        .w_full()
        .gap(3.0)
        .child(input)
        .children(problem.map(|words| text(words).role("alert").font(TINY).color(color).wrap()))
}

fn save(look: &Look, main: &Main) -> El {
    let words = if main.saving_binding().is_some() {
        "Saving"
    } else {
        "Save"
    };
    Button::new(words)
        .variant(ButtonVariant::Contrast)
        .disabled(!main.binding_can_be_saved())
        .on_press(|app: &mut App| act(app, Main::save_binding))
        .build(&look.kit)
        .key("keybinding-save")
        .press_on_return()
}

/// What else can be done with a line: none when there is nothing.
fn menu(look: &Look, main: &Main, layer: &mut Vec<El>, line: &Row) -> Option<El> {
    let id = line.id();
    let reset = line.source == Source::Custom && line.default_key.is_some();
    let unassign = line.source == Source::Default && line.binding.is_some();
    let remove = line.source != Source::Default && !line.unassigned;
    if !reset && !unassign && !remove {
        return None;
    }
    let label = format!("Actions for {}", page::label(&line.command));
    let busy = main.saving_binding() == Some(line.command.as_str());
    let trigger = el()
        .key("more")
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label.clone())
        .child(icon(&icons::DOTS, 14.0).color(look.muted));
    if busy {
        return Some(trigger.aria_disabled(true).opacity(0.45));
    }
    let open = main.binding_menu() == Some(id.as_str());
    let (toggled, first, second, third) = (id.clone(), id.clone(), id.clone(), id.clone());
    let mut menu = Menu::new(format!("binding-menu-{id}"))
        .label(label)
        .trigger(trigger.hover_fill(look.hover))
        .open(open)
        .on_toggle(move |app: &mut App| act(app, |main| main.toggle_binding_menu(&toggled)))
        .on_close(|app: &mut App| act(app, Main::close_binding_menu));
    if reset {
        menu = menu.item(
            MenuItem::new("Reset to default")
                .on_select(move |app: &mut App| act(app, |main| main.reset_binding(&first))),
        );
    }
    if unassign {
        menu = menu.item(
            MenuItem::new("Unassign")
                .on_select(move |app: &mut App| act(app, |main| main.unassign_binding(&second))),
        );
    }
    if remove {
        menu = menu.item(
            MenuItem::new("Remove")
                .on_select(move |app: &mut App| act(app, |main| main.remove_binding(&third))),
        );
    }
    Some(menu.build(&look.kit, layer))
}

/// The line of a new binding: its command, then its keys and its condition.
fn new_line(look: &Look, main: &Main, edit: &Edit, rows: &[Row], stacked: bool) -> El {
    let command = if edit.command.is_empty() {
        "Command".to_owned()
    } else {
        page::label(&edit.command)
    };
    let choose = pressable(look, "new-command", "Command".to_owned())
        .border(1.0, look.line)
        .child(
            text(command.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted))
        .on_press(|app: &mut App, tx: &mut Tx| {
            act(app, |main| {
                if let Some(edit) = main.binding_edit_mut() {
                    edit.picking = match edit.picking {
                        Some(_) => None,
                        None => Some(TextEdit::default()),
                    };
                }
            });
            tx.focus(PICK, false);
        })
        .press_on_return();
    let mac = cfg!(target_os = "macos");
    let when = edit.condition().map(|node| page::words(node.as_ref()));
    let conflicts = page::conflicts(rows, None, &edit.key, &when.unwrap_or_default(), mac);
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Neutral)
        .on_press(|app: &mut App| act(app, Main::cancel_binding))
        .build(&look.kit)
        .key("keybinding-cancel")
        .press_on_return();
    // The list of commands comes and goes before it.
    let values = row().key("keybinding-values").gap(12.0).items_center();
    let values = if stacked { values.flex_wrap() } else { values };
    let values = values
        .child(col().w(KEYS_WIDTH).child(capture(look, edit, &command)))
        .child(
            col()
                .grow(1.0)
                .min_w(if stacked { WHEN_WIDTH } else { 0.0 })
                .child(field(look, edit, &command)),
        )
        .children(warning(look, &conflicts))
        .child(save(look, main))
        .child(cancel);
    col()
        .key(NEW)
        .role("group")
        .label("New keybinding")
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .child(row().child(choose))
        .children(
            edit.picking
                .as_ref()
                .map(|search| picker(look, rows, search)),
        )
        .child(values)
}

/// The commands a new binding can be for, under a search.
fn picker(look: &Look, rows: &[Row], search: &TextEdit) -> El {
    let rules: Vec<_> = rows.iter().filter_map(|row| row.binding.clone()).collect();
    let query = search.text.trim().to_lowercase();
    let found: Vec<String> = page::options(&rules)
        .into_iter()
        .filter(|command| {
            page::label(command).to_lowercase().contains(&query)
                || command.to_lowercase().contains(&query)
        })
        .collect();
    let input = TextInput::new(search)
        .label("Search commands")
        .placeholder("Search")
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(pick_text)
        .build(&look.kit)
        .key(PICK);
    // Escape closes the list, and Return takes the first that is found.
    let first = found.first().cloned();
    let input = input.on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
        match (&event.key, &first) {
            (Key::Escape, _) => act(app, |main| {
                if let Some(edit) = main.binding_edit_mut() {
                    edit.picking = None;
                }
            }),
            (Key::Enter, Some(command)) => act(app, |main| main.pick_binding_command(command)),
            _ => return false,
        }
        true
    });
    let none = found.is_empty().then(|| {
        row()
            .h(28.0)
            .px(8.0)
            .items_center()
            .child(text("No results found.").font(SMALL).color(look.muted))
    });
    let options = found.into_iter().map(|command| {
        let label = page::label(&command);
        row()
            .key(format!("command-{command}"))
            .h(28.0)
            .px(8.0)
            .radius(6.0)
            .items_center()
            .role("button")
            .focusable(true)
            .label(label.clone())
            .hover_fill(look.hover)
            .child(text(label).font(SMALL).color(look.text).truncate())
            .on_press(move |app: &mut App| act(app, |main| main.pick_binding_command(&command)))
            .press_on_return()
    });
    col()
        .key("keybinding-commands")
        .gap(6.0)
        .child(input)
        .child(
            col()
                .key("keybinding-command-list")
                .max_h(196.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(none)
                .children(options),
        )
}

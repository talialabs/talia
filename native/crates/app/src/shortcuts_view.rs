//! Every default key, keys that were changed, and switching between recent threads: what is drawn.

use std::collections::HashMap;

use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem, TextInput};
use talia_native_client::shortcuts::page::{self, Row, Source};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::shortcuts::settings::{CAPTURE, Edit};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::settings_page::{card, heading};
use crate::shortcuts_when_view;

const SEARCH: &str = "keybinding-search";
const WHEN: &str = "keybinding-when";
const PICK: &str = "keybinding-command-search";
const NEW: &str = "keybinding-new";

/// The field that keys are recorded in (`w-44`).
const KEYS_WIDTH: f32 = 176.0;
const WHEN_WIDTH: f32 = 160.0;
/// Where the keys leave the words less than this they go under them.
const WORDS_WIDTH: f32 = 200.0;

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn search_text(app: &mut App) -> &mut TextEdit {
    app.field(|main| Some(main.binding_search_mut()))
}

fn when_text(app: &mut App) -> &mut TextEdit {
    app.field(|main| main.binding_edit_mut().map(|edit| &mut edit.when))
}

fn pick_text(app: &mut App) -> &mut TextEdit {
    app.field(|main| main.binding_edit_mut()?.picking.as_mut())
}

pub(crate) fn page(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let rows = main.binding_rows();
    let query = main.binding_search().text.trim().to_owned();
    let mac = cfg!(target_os = "macos");
    let found = page::matching(&rows, &query, mac);
    let edit = main.binding_edit();
    let adding = edit.filter(|edit| edit.row.is_none()).map(|edit| {
        let line = new_line(look, main, layer, edit, &rows);
        card(look, vec![line]).key("keybinding-adding")
    });
    let mut seen: HashMap<String, usize> = HashMap::new();
    let sought = { main.marked_setting() }
        .and_then(|id| id.strip_prefix(talia_native_client::preferences::KEYBINDING));
    let mut line = |line: &Row| {
        let id = line.id();
        let times = seen.entry(id.clone()).or_default();
        let key = format!("binding-{id}-{times}");
        *times += 1;
        let drawn = entry(look, main, layer, line, &rows).key(key);
        // Its first line, when a search led to it.
        if *times == 1 && sought == Some(line.command.as_str()) {
            drawn.fill(look.hover)
        } else {
            drawn
        }
    };
    // Each by its name: a search takes whole parts away.
    let parts: Vec<El> = page::parted(&found)
        .into_iter()
        .map(|(name, lines)| {
            let lines = lines.into_iter().map(&mut line).collect();
            col()
                .key(format!("keybinding-part-{name}"))
                .role("group")
                .label(name)
                .gap(8.0)
                .child(heading(look, name))
                .child(card(look, lines))
        })
        .collect();
    let nothing = parts.is_empty().then(|| {
        text("No keybindings match your search.")
            .key("keybindings-none")
            .role("status")
            .font(SMALL)
            .color(look.muted)
            .wrap()
    });
    col()
        .key("keybindings")
        .gap(16.0)
        .child(toolbar(look, main))
        .children(adding)
        .child(col().key("keybinding-table").gap(24.0).children(parts))
        .children(nothing)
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
    // As in the web app: off where there is no editor to open it with.
    let closed = file.is_none() || main.preferred_editor().is_none();
    let open = IconButton::new(&icons::FILE, "Open keybindings.json")
        .size(Square::Lg)
        .icon_size(14.0)
        .variant(Variant::Outline)
        .unavailable(closed)
        .help("Open keybindings.json")
        .build(look.paint())
        .key("keybinding-file")
        .on_press(move |app: &mut App| {
            if let Some(path) = &file {
                act(app, |main| {
                    main.open_path(path, None, "Unable to open keybindings file");
                });
            }
        })
        .press_on_return();
    let adding = main.binding_edit().is_some_and(|edit| edit.row.is_none());
    let add = Button::new("Add keybinding")
        .icon(&icons::PLUS)
        .size(Size::Xs)
        .variant(Variant::Secondary)
        .disabled(adding)
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            act(app, Main::add_binding);
            tx.focus(PICK, false);
        })
        .key("keybinding-add")
        .press_on_return();
    row()
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(col().grow(1.0).min_w(160.0).child(search))
        .child(add)
        .child(open)
}

fn name(look: &Look, command: &str, source: Source) -> El {
    let badge = (source != Source::Default).then(|| {
        row()
            .h(18.0)
            .px(6.0)
            .radius(values::BADGE)
            .center()
            .fill(look.hover)
            .child(text(source.name()).font(TINY).color(look.muted))
    });
    row()
        .key("name")
        .h(20.0)
        .min_w(0.0)
        .gap(8.0)
        .items_center()
        .child(
            text(page::label(command))
                .font(TITLE)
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

/// One line at rest, or being changed: the command with its condition under it, and its keys at
/// the right.
fn entry(look: &Look, main: &Main, layer: &mut Vec<El>, line: &Row, rows: &[Row]) -> El {
    let id = line.id();
    let edit = main
        .binding_edit()
        .filter(|edit| edit.row.as_deref() == Some(id.as_str()));
    let command = page::label(&line.command);
    let keys = match edit {
        Some(edit) => col()
            .key("recorder")
            .w(KEYS_WIDTH)
            .child(capture(look, edit, &command)),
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
        text("No keyboard shortcut assigned. Click Unassigned to set one.")
            .key("unassigned")
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap()
    } else {
        when_line(look, layer, line, edit, &command)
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
    row()
        .role("group")
        .label(command)
        .px(16.0)
        .py(10.0)
        .gap(16.0)
        .items_center()
        .flex_wrap()
        .child(
            col()
                .grow(1.0)
                .min_w(WORDS_WIDTH)
                .gap(2.0)
                .child(name(look, &line.command, line.source))
                .child(condition),
        )
        .child(
            row()
                .key("values")
                .gap(6.0)
                .items_center()
                .children(warning(look, &conflicts))
                .children(last)
                .child(keys),
        )
}

/// "When", and the condition: pressed to change it, or its field.
fn when_line(
    look: &Look,
    layer: &mut Vec<El>,
    line: &Row,
    edit: Option<&Edit>,
    command: &str,
) -> El {
    let control = if let Some(edit) = edit.filter(|edit| edit.asking_when) {
        col()
            .key("when-field")
            .grow(1.0)
            .min_w(0.0)
            .gap(6.0)
            .child(field(look, edit, command))
            .child(shortcuts_when_view::menus(look, layer, edit))
    } else {
        let when = edit.map_or(line.when.as_str(), |edit| &*edit.when.text);
        let (words, color) = if when.is_empty() {
            ("Always", look.faint)
        } else {
            (when, look.muted)
        };
        let id = line.id();
        pressable(look, "when", format!("Edit when clause for {command}"))
            .h(24.0)
            .shrink()
            .child(text(words.to_owned()).font(TINY).color(color).truncate())
            .child(icon(&icons::CHEVRON_DOWN, 10.0).color(look.faint))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                act(app, |main| main.change_binding(&id, true));
                tx.focus(WHEN, false);
            })
            .press_on_return()
    };
    // Beside the field, not half way down its menus.
    let open = edit.is_some_and(|edit| edit.asking_when);
    let name = row()
        .h(if open { 28.0 } else { 24.0 })
        .items_center()
        .child(text("When").font(TINY).color(look.faint));
    let line = row().key("condition").min_h(24.0).min_w(0.0).gap(4.0);
    let line = if open {
        line.items_start()
    } else {
        line.items_center()
    };
    line.child(name).child(control)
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
        .variant(Variant::Default)
        .size(Size::Xs)
        .disabled(!main.binding_can_be_saved())
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::save_binding))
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
    let trigger = IconButton::new(&icons::DOTS, label.clone())
        .size(Square::Xs)
        .icon_size(14.0)
        .unavailable(busy)
        .build(look.paint())
        .key("more");
    if busy {
        return Some(trigger);
    }
    let open = main.binding_menu() == Some(id.as_str());
    let (toggled, first, second, third) = (id.clone(), id.clone(), id.clone(), id.clone());
    let mut menu = Menu::new(format!("binding-menu-{id}"))
        .label(label)
        .trigger(trigger)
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
fn new_line(look: &Look, main: &Main, layer: &mut Vec<El>, edit: &Edit, rows: &[Row]) -> El {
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
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| act(app, Main::cancel_binding))
        .key("keybinding-cancel")
        .press_on_return();
    // The list of commands comes and goes before it.
    let values = row()
        .key("keybinding-values")
        .gap(12.0)
        .items_center()
        .flex_wrap()
        .child(col().w(KEYS_WIDTH).child(capture(look, edit, &command)))
        .child(
            col()
                .grow(1.0)
                .min_w(WHEN_WIDTH)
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
        .child(shortcuts_when_view::menus(look, layer, edit))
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

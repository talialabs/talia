//! Groups of threads: their headings in the list, their entries in a row's menu, and the window
//! that adds a thread to one, renames it or takes its threads out.

use std::sync::Arc;

use rune::{Color, El, PayloadHover, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, Menu, MenuEntry, MenuItem, TextInput};
use talia_native_client::glance::{self, Link, Mark};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_groups::drag::Marker;
use talia_native_client::thread_groups::{self, Group, Part};
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::wake_label;
use talia_native_parts::fold;

use crate::app::drag::Over;
use crate::app::one_list::Listed;
use crate::app::thread_group_actions::Place;
use crate::app::thread_groups::Beside;
use crate::app::thread_groups::{Asks, Grouping, Head};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::sidebar::{ThreadDrag, draggable, drop_line, takes_place};
use crate::{composer, glance_view, group_icon_view, icons};

/// The height of a group's heading in the list.
pub(crate) const HEADING: f32 = 36.0;
/// How far the threads of a group stand in from its heading.
const INDENT: f32 = 20.0;

/// The key of a heading: a group has one in each part of the list that shows it.
pub(crate) fn key(part: Part, group: &str) -> String {
    format!("group-{}-{group}", part.name())
}

/// A line of the list, set in under its group's heading where it is in one.
pub(crate) fn member(look: &Look, line: El, member: bool, tint: Option<Color>) -> El {
    if !member {
        return line;
    }
    let line = match tint {
        Some(tint) => line.fill(tint),
        None => line,
    };
    let rail = el()
        .absolute(8.0, 0.0)
        .w(1.0)
        .h_full()
        .fill(look.muted.alpha(0.25));
    line.pl(INDENT).child(rail)
}

/// Lower is more urgent; a status left out leaves the heading its count (`HEADING_STATUS_RANK`).
pub(crate) fn rank(mark: Mark) -> Option<u8> {
    match mark {
        Mark::Input => Some(0),
        Mark::Approval | Mark::NeedsYou => Some(1),
        Mark::Request | Mark::Limited => Some(2),
        Mark::Failed => Some(3),
        Mark::SettingUp | Mark::Goal | Mark::Working => Some(4),
        Mark::Waiting => Some(5),
        Mark::Done => Some(6),
        Mark::Connecting | Mark::Reconnecting | Mark::Offline | Mark::Woke => None,
    }
}

/// A group's heading without its menu: its name, and what its threads say together. A press folds
/// the group.
fn title(app: &App, look: &Look, head: &Arc<Head>, threads: &[Listed]) -> El {
    let name = &head.group.name;
    let members = || head.rows.iter().filter_map(|&at| threads.get(at));
    let count = members().count();
    let pulls = thread_groups::pull_requests(members().map(|it| &*it.row));
    // Closed, the heading says what its most urgent thread does.
    let status = head.closed.then(|| {
        let marks = members().filter_map(|it| {
            let main = app.server_screen(&it.server)?;
            let mark = glance::shown(&it.row, Link::of(&main.view.connection)).mark?;
            Some((rank(mark)?, mark))
        });
        marks.min_by_key(|(rank, _)| *rank).map(|(_, mark)| mark)
    });
    let status = status.flatten();
    // Snoozed, when all of them wake at once.
    let wakes = {
        let mut until = members().map(|it| it.row.snooze.as_ref().map(|snooze| snooze.until));
        let first = until.next().flatten();
        first.filter(|first| head.part == Part::Snoozed && until.all(|one| one == Some(*first)))
    };
    let said = match status {
        Some(mark) => format!("{name}, {count}, {}", mark.words()),
        None => format!("{name}, {count}"),
    };
    let part = head.part;
    let turned = Arc::clone(head);
    let group = head.group.clone();
    let menu_open = app.group_menu_open(head.part, &head.group.id);
    row()
        .key(key(head.part, &head.group.id))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(said)
        .expanded(!head.closed)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| app.turn_group(&turned))
        .on_secondary_press(move |app: &mut App, _, _: &mut Tx| {
            app.set_group_menu(Some((part, group.clone())));
        })
        .child(fold::chevron(
            &icons::CHEVRON,
            12.0,
            look.muted,
            !head.closed,
        ))
        .children({
            let icon = head.group.icon.as_ref();
            icon.and_then(|icon| group_icon_view::glyph(look, icon, 16.0))
        })
        .child(
            text(name.clone())
                .font(SMALL_MEDIUM)
                .color(if head.open_here {
                    look.text
                } else {
                    look.muted
                })
                .truncate()
                .grow(1.0)
                .min_w(0.0),
        )
        .children(wakes.map(|until| {
            row()
                .gap(4.0)
                .items_center()
                .child(icon(&icons::ALARM, 12.0).color(look.working))
                .child(
                    text(wake_label(until, app.now))
                        .font(TINY)
                        .color(look.working),
                )
        }))
        .children((pulls > 0).then(|| {
            row()
                .gap(2.0)
                .items_center()
                .label(format!("Pull requests: {pulls}"))
                .child(icon(&icons::PULL_REQUEST, 12.0).color(look.muted))
                .child(text(pulls.to_string()).font(TINY).color(look.muted))
        }))
        .child({
            let end = el().key("group-count").min_w(12.0).center();
            let end = end.child(match status {
                Some(mark) => glance_view::sign_of(look, mark),
                None => text(count.to_string()).font(TINY).color(look.muted),
            });
            if menu_open {
                end.opacity(0.0)
            } else {
                end.group_opacity(1.0, 0.0)
            }
        })
}

/// A group on the pointer: its heading, and the rows that go with it.
fn lifted_group(app: &App, head: &Arc<Head>, threads: &[Listed], dark: bool) -> El {
    let look = app.look(dark);
    let rows = { head.rows.iter() }
        .filter(|_| !head.closed)
        .filter_map(|&at| threads.get(at))
        .filter_map(|it| crate::sidebar::carried_row(app, &it.server, &it.row.id, dark))
        .map(|row| {
            let place = col().h(crate::folders_view::OUTLINE).pb(1.0).child(row);
            member(look, place, true, None)
        });
    col()
        .key("lifted")
        .w_full()
        .radius(8.0)
        .fill(look.raised)
        .box_shadow(look.raised_shadow)
        .child(
            row()
                .h(HEADING - 4.0)
                .child(title(app, look, head, threads)),
        )
        .children(rows)
}

/// A group's heading, with its menu.
pub(crate) fn heading(app: &App, head: &Arc<Head>, threads: &Arc<[Listed]>, dark: bool) -> El {
    let look = &app.look(dark);
    let menu_open = app.group_menu_open(head.part, &head.group.id);
    let toggle = title(app, look, head, threads);
    let tinted = (app.main()).is_some_and(|main| main.device().on("sidebarThreadGroupTint"));
    let icon = head.group.icon.as_ref().filter(|_| tinted);
    let line = row().h(HEADING).pt(4.0).gap(2.0).items_center();
    // A heading of the pinned or the active block takes its group along when dragged, and
    // takes what is dragged over it.
    let arranged = matches!(head.part, Part::Pinned | Part::Active);
    let (lifted, dropped) = if arranged {
        app.dragged_heading(head.part, &head.group.id)
    } else {
        (false, None)
    };
    let toggle = if arranged {
        let (head, threads) = (Arc::clone(head), Arc::clone(threads));
        draggable(toggle, carried(&head), dark)
            .drag_preview(move |app: &App| lifted_group(app, &head, &threads, dark))
    } else {
        toggle
    };
    let line = match icon.filter(|_| !lifted) {
        Some(icon) => match group_icon_view::tint(look, icon) {
            Some(tint) => line.fill(tint),
            None => line,
        },
        None => line,
    };
    let line = if lifted { line.opacity(0.5) } else { line };
    // The menu's button lies over the count, and shows under the pointer or with the keyboard.
    let dots = menu(app, look, head.part, &head.group).build_trigger(&look.kit);
    let over = row()
        .absolute(0.0, 4.0)
        .w_full()
        .h(HEADING - 4.0)
        .pr(4.0)
        .items_center()
        .justify_end()
        .child(if menu_open {
            dots
        } else {
            dots.group_opacity(0.0, 1.0)
        });
    let line = line
        .hover_group()
        .child(toggle)
        .child(over)
        .children(dropped.map(|dropped| drop_line(look, &dropped, HEADING)));
    if arranged {
        takes_group_row(line, head)
    } else if head.part == Part::Settled {
        takes_place(line, Marker::SettledHeader)
    } else {
        line
    }
}

pub(crate) fn carried(head: &Head) -> ThreadDrag {
    ThreadDrag {
        server: "".into(),
        thread: String::new(),
        heading: Some((head.part, head.group.id.clone())),
    }
}

/// A heading's place in the list, where what is dragged can be let go.
fn takes_group_row(line: El, head: &Head) -> El {
    let (part, hovered) = (head.part, head.group.id.clone());
    let dropped = hovered.clone();
    line.on_payload_hover(move |app: &mut App, hover: &PayloadHover, tx: &mut Tx| {
        app.carry_over(hover.point().is_some(), tx);
        let over = hover.point().map(|point| Over {
            server: "",
            thread: "",
            heading: Some((part, &hovered)),
            marker: None,
            below: false,
            y: point.y,
        });
        app.aim_row(over);
    })
    .on_payload_drop_as(move |app: &mut App, _: &ThreadDrag, point, _: &mut Tx| {
        app.drop_row(Over {
            server: "",
            thread: "",
            heading: Some((part, &dropped)),
            marker: None,
            below: false,
            y: point.y,
        });
    })
}

/// "New thread in group", then what is done to every thread under the heading.
fn for_all(app: &App, mut menu: Menu, part: Part, group: &Group) -> Menu {
    let (beside, presets) = app.group_list();
    let places = app.group_places(&group.id);
    let start = |place: &Place, words: String| {
        let (server, project) = (Arc::clone(&place.server), place.project.clone());
        let group = group.clone();
        MenuItem::new(words).on_select_tx(move |app: &mut App, tx: &mut Tx| {
            app.new_thread_in_group(&server, &project, group.clone(), tx);
            composer::focus_shown(app, tx);
        })
    };
    let item = match &places[..] {
        [one] => start(one, "New thread in group".to_owned()),
        [] => MenuItem::new("New thread in group").aria_disabled(true),
        many => {
            let entries = many.iter().map(|place| {
                let item = start(place, place.label.clone())
                    .key(format!("group-start-{}-{}", place.server, place.project));
                MenuEntry::item(match &place.machine {
                    Some(machine) => item.shortcut(machine.clone()),
                    None => item,
                })
            });
            MenuItem::new("New thread in group")
                .submenu(entries.collect(), beside == Some(Beside::Places))
                .on_submenu(|app: &mut App, open| app.show_group_list(Beside::Places, open))
        }
    };
    menu = menu.item(item.key("group-new-thread")).separator();

    let act = |words: &str, key: &str, action: RowAction| {
        let id = group.id.clone();
        MenuItem::new(words)
            .key(key)
            .on_select(move |app: &mut App| app.act_on_group(part, &id, action))
    };
    let whole = app.pins_group_in_short();
    menu = match part {
        Part::Pinned if whole => {
            let group = group.clone();
            menu.item(MenuItem::new("Unpin group").key("group-pin").on_select(
                move |app: &mut App| {
                    app.set_group_menu(None);
                    if app.asks_before_unpinning() {
                        app.ask_group(Asks::Unpin(group.clone()));
                    } else {
                        app.unpin_group_in_short(&group.id);
                    }
                },
            ))
        }
        Part::Active if whole => {
            let id = group.id.clone();
            menu.item(MenuItem::new("Pin group").key("group-pin").on_select(
                move |app: &mut App| {
                    app.set_group_menu(None);
                    app.pin_group_in_short(&id);
                },
            ))
        }
        Part::Pinned => menu.item(act("Unpin group", "group-pin", RowAction::Unpin)),
        Part::Active => menu.item(act("Pin group", "group-pin", RowAction::Pin)),
        Part::Snoozed | Part::Settled => menu,
    };
    menu = if part == Part::Settled {
        menu.item(act("Reopen group", "group-settle", RowAction::Unsettle))
    } else {
        menu.item(act("Settle group", "group-settle", RowAction::Settle))
    };
    if part == Part::Snoozed {
        return menu
            .item(act("Wake group", "group-wake", RowAction::Wake))
            .separator();
    }
    let threads = app.heading_threads(part, &group.id);
    let mut times: Vec<MenuEntry> = { presets.iter() }
        .map(|preset| {
            let (id, preset) = (group.id.clone(), preset.clone());
            let (label, when) = (preset.label.clone(), preset.when.clone());
            let item = MenuItem::new(label)
                .on_select(move |app: &mut App| app.snooze_group(part, &id, &preset));
            MenuEntry::item(if when.is_empty() {
                item
            } else {
                item.shortcut(when)
            })
        })
        .collect();
    let id = group.id.clone();
    if !times.is_empty() {
        times.push(MenuEntry::Separator);
    }
    times.push(MenuEntry::item(MenuItem::new("Custom…").on_select(
        move |app: &mut App| app.snooze_group_custom(part, &id),
    )));
    let all = threads.iter().all(|(_, row)| row.can_snooze(app.now));
    let snooze = MenuItem::new("Snooze group")
        .key("group-snooze")
        .aria_disabled(!all)
        .submenu(times, all && beside == Some(Beside::Times))
        .on_submenu(|app: &mut App, open| app.show_group_list(Beside::Times, open));
    menu.item(snooze).separator()
}

pub(crate) fn menu(app: &App, look: &Look, part: Part, group: &Group) -> Menu {
    let label = format!("Group actions for {}", group.name);
    let trigger = el()
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .label(label.clone())
        .hover_fill(look.hover)
        .child(icon(&icons::DOTS, 14.0).color(look.muted));
    let id = group.id.clone();
    let (edited, dissolved, shown) = (group.clone(), group.clone(), group.clone());
    let open = app.group_menu_open(part, &id);
    let mut menu = Menu::new(format!("{}-menu", key(part, &group.id)))
        .label(label)
        .trigger(trigger)
        .open(open);
    if open {
        menu = for_all(app, menu, part, group);
    }
    menu.item(
        MenuItem::new("Edit group")
            .key("group-edit")
            .on_select(move |app: &mut App| {
                app.set_group_menu(None);
                app.ask_group(Asks::Rename(edited.clone()));
            }),
    )
    .item(
        MenuItem::new("Ungroup threads")
            .key("group-dissolve")
            .on_select(move |app: &mut App| {
                app.set_group_menu(None);
                app.ask_group(Asks::Dissolve(dissolved.clone()));
            }),
    )
    .on_toggle(move |app: &mut App| {
        let open = app.group_menu_open(part, &id);
        app.set_group_menu((!open).then(|| (part, shown.clone())));
    })
    .on_close(|app: &mut App| app.set_group_menu(None))
}

/// The open menu of a heading, over the window.
pub(crate) fn menus(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if let Some((part, group)) = app.group_menu(main) {
        let look = app.look(dark);
        menu(app, look, part, group).build_overlay(&look.kit, layer);
    }
}

/// What the row's menu has for groups, first under "Organize" (`thread_menu_view::organize`):
/// nothing where the server has groups off.
pub fn menu_items(main: &Main, server: &Arc<str>, row: &ThreadRow, key: &str) -> Vec<MenuItem> {
    if !thread_groups::enabled(main.server_config().value()) {
        return Vec::new();
    }
    let was = row.group.as_deref().map(|member| member.group.clone());
    let remove = was.is_some().then(|| {
        let (server, thread) = (Arc::clone(server), row.id.clone());
        MenuItem::new("Remove from group")
            .key(format!("{key}-RemoveFromGroup"))
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                close_menu(app, &server);
                app.set_group(&server, &thread, None);
                composer::focus_shown(app, tx);
            })
    });
    let words = if was.is_some() {
        "Move to group…"
    } else {
        "Add to group…"
    };
    let (server, thread) = (Arc::clone(server), row.id.clone());
    let add = MenuItem::new(words)
        .key(format!("{key}-AddToGroup"))
        .on_select_tx(move |app: &mut App, _: &mut Tx| {
            close_menu(app, &server);
            app.ask_group(Asks::Add(vec![Grouping {
                server: Arc::clone(&server),
                thread: thread.clone(),
                was: was.clone(),
            }]));
        });
    std::iter::once(add).chain(remove).collect()
}

fn close_menu(app: &mut App, server: &str) {
    if let Some(main) = app.server_mut(server) {
        main.close_row_menu();
    }
}

fn button(
    look: &Look,
    key: &str,
    label: &str,
    variant: ButtonVariant,
    usable: bool,
    press: fn(&mut App),
) -> El {
    Button::new(label)
        .variant(variant)
        .disabled(!usable)
        .on_press(press)
        .build(&look.kit)
        .key(key.to_owned())
        .press_on_return()
}

/// What the window needs besides the list of icons for the whole dialog of a group to stand in it.
const BESIDE_ICONS: f32 = 530.0;

/// The window, while one is open.
pub fn dialog(app: &App, main: &Main, dark: bool, height: f32, layer: &mut Vec<El>) {
    let Some(dialog) = app.group_dialog() else {
        return;
    };
    let look = &app.look(dark);
    let busy = dialog.busy();
    let (offered, named) = app.offered_groups(main);
    let of_group;
    let (title, said, yes) = match &dialog.asks {
        Asks::Unpin(group) => {
            of_group = format!("Unpin group \"{}\"?", group.name);
            (
                &*of_group,
                Some("This will move the group's threads out of your pinned section."),
                "Unpin group",
            )
        }
        Asks::Add(_) if named.is_some() => ("Add to group", None, "Add to group"),
        Asks::Add(_) => ("Add to group", None, "Create group"),
        Asks::Rename(_) => (
            "Edit group",
            Some("Change the group's name, icon, and color."),
            "Save",
        ),
        Asks::Dissolve(_) => (
            "Ungroup threads",
            Some("Threads stay in their current lists."),
            "Ungroup threads",
        ),
    };
    let writes = !matches!(dialog.asks, Asks::Dissolve(_) | Asks::Unpin(_));
    let picked = dialog
        .icon
        .as_ref()
        .is_none_or(|edit| edit.chosen().is_some());
    let usable = !busy && (!writes || picked && thread_groups::name(&dialog.name.text).is_some());
    let number = dialog.number;
    let edits = matches!(dialog.asks, Asks::Rename(_));
    let field = writes.then(|| {
        let field = TextInput::new(&dialog.name)
            .label(if edits { "Name" } else { "Group name" })
            .placeholder("Group name")
            .width(None)
            .height(30.0)
            .text_style(SMALL)
            .on_edit(App::group_name)
            .on_submit(|app: &mut App, _: &mut Tx| app.submit_group())
            .build(&look.kit)
            // Another window's field is another: it takes the keyboard when it opens.
            .key(format!("thread-group-name-{number}"))
            .autofocus();
        if !edits {
            return field;
        }
        let name = text("Name").font(TINY).color(look.muted);
        col().gap(6.0).child(name).child(field)
    });
    let editor = match (&dialog.asks, &dialog.icon) {
        (Asks::Rename(of), Some(edit)) => {
            let members = app.grouping_rows(main).filter(|(_, row)| {
                let group = row.group.as_deref().filter(|_| row.listed);
                group.is_some_and(|it| it.group.id == of.id)
            });
            let typed = thread_groups::name(&dialog.name.text);
            let name = typed.as_deref().unwrap_or(&of.name);
            Some(group_icon_view::editor(
                look,
                edit,
                name,
                members.count(),
                height - BESIDE_ICONS,
            ))
        }
        _ => None,
    };
    let groups = offered.into_iter().map(|group| {
        let key = format!("thread-group-{}", group.id);
        let mark = group_icon_view::offered(look, group.icon.as_ref());
        let offer = Button::new(group.name.clone())
            .variant(ButtonVariant::Ghost)
            .disabled(busy)
            .on_press(move |app: &mut App| app.apply_group(Some(group.clone())))
            .build(&look.kit)
            .key(key.clone())
            .press_on_return();
        // By the left edge, as the web app has the names.
        row()
            .key(format!("{key}-line"))
            .gap(8.0)
            .items_center()
            .child(mark)
            .child(offer)
    });
    let cancel = button(
        look,
        "thread-group-cancel",
        "Cancel",
        ButtonVariant::Neutral,
        !busy,
        App::close_group_dialog,
    );
    let confirm = button(
        look,
        "thread-group-confirm",
        yes,
        ButtonVariant::Submit,
        usable,
        App::submit_group,
    );
    let close = el()
        .key("thread-group-close")
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Close")
        .hover_fill(look.hover)
        .child(icon(&icons::CLOSE, 14.0).color(look.muted))
        .on_press(App::close_group_dialog);
    let card = col()
        .key("thread-group-dialog")
        .role("dialog")
        .label(title)
        .w(if dialog.icon.is_some() { 544.0 } else { 420.0 })
        .max_w_full()
        .padding(20.0)
        .gap(10.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, App::close_group_dialog)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(icon(&icons::LIST_TREE, 16.0).color(look.text))
                .child(text(title).font(TITLE).color(look.text)),
        )
        .children(said.map(|said| text(said).font(SMALL.lh(18.0)).color(look.muted).wrap()))
        .children(field)
        .children(editor)
        .child(col().key("thread-group-offered").children(groups))
        .child(
            row()
                .key("thread-group-buttons")
                .gap(8.0)
                .pt(6.0)
                .child(el().grow(1.0))
                // Without a field the keyboard starts on the button that says no.
                .child(if writes { cancel } else { cancel.autofocus() })
                .child(confirm),
        )
        // In the corner, and last for the keyboard.
        .child(
            row()
                .key("thread-group-corner")
                .absolute(0.0, 0.0)
                .w_full()
                .justify_end()
                .pt(8.0)
                .pr(8.0)
                .child(close),
        );
    layer.push(
        col()
            .key("thread-group-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .px(24.0)
            .pt(96.0)
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    );
}

//! Groups of threads: their entries in a row's menu, and the window that adds a thread to one,
//! renames it or takes its threads out.

use std::sync::Arc;

use rune::{Color, El, Tx, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, MenuEntry, MenuItem, TextInput};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread_groups;

use crate::app::thread_groups::Asks;
use crate::app::threads::menu::Submenu;
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};
use crate::{composer, icons};

/// What the row's menu has under "Organize": nothing where the server has groups off. With one
/// entry it stands by itself, as the web app's menu has it.
pub fn menu_entry(
    main: &Main,
    server: &Arc<str>,
    row: &ThreadRow,
    open: Option<Submenu>,
    key: &str,
) -> Option<MenuItem> {
    if !thread_groups::enabled(main.server_config().value()) {
        return None;
    }
    let was = row.group.as_deref().map(|member| member.group.clone());
    let add = {
        let (server, thread, was) = (Arc::clone(server), row.id.clone(), was.clone());
        let words = if was.is_some() {
            "Move to group…"
        } else {
            "Add to group…"
        };
        MenuItem::new(words)
            .key(format!("{key}-AddToGroup"))
            .on_select_tx(move |app: &mut App, _: &mut Tx| {
                close_menu(app, &server);
                app.ask_group(Asks::Add {
                    server: Arc::clone(&server),
                    thread: thread.clone(),
                    was: was.clone(),
                });
            })
    };
    if was.is_none() {
        return Some(add);
    }
    let remove = {
        let (server, thread) = (Arc::clone(server), row.id.clone());
        MenuItem::new("Remove from group")
            .key(format!("{key}-RemoveFromGroup"))
            .on_select_tx(move |app: &mut App, tx: &mut Tx| {
                close_menu(app, &server);
                app.set_group(&server, &thread, None);
                composer::focus_shown(app, tx);
            })
    };
    let of = Arc::clone(server);
    let list = vec![MenuEntry::item(add), MenuEntry::item(remove)];
    Some(
        MenuItem::new("Organize")
            .key(format!("{key}-Organize"))
            .submenu(list, open == Some(Submenu::Organize))
            .on_submenu(move |app: &mut App, open| {
                if let Some(main) = app.server_mut(&of) {
                    main.show_submenu(Submenu::Organize, open);
                }
            }),
    )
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

/// The window, while one is open.
pub fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(dialog) = app.group_dialog() else {
        return;
    };
    let look = &app.look(dark);
    let busy = dialog.busy();
    let (offered, named) = app.offered_groups(main);
    let (title, said, yes) = match &dialog.asks {
        Asks::Add { .. } if named.is_some() => ("Add to group", None, "Add to group"),
        Asks::Add { .. } => ("Add to group", None, "Create group"),
        Asks::Rename(_) => ("Edit group", Some("Change the group's name."), "Save"),
        Asks::Dissolve(_) => (
            "Ungroup threads",
            Some("Threads stay in their current lists."),
            "Ungroup threads",
        ),
    };
    let writes = !matches!(dialog.asks, Asks::Dissolve(_));
    let usable = !busy && (!writes || thread_groups::name(&dialog.name.text).is_some());
    let number = dialog.number;
    let field = writes.then(|| {
        let field = TextInput::new(&dialog.name)
            .label("Group name")
            .placeholder("Group name")
            .width(None)
            .height(30.0)
            .text_style(SMALL)
            .on_edit(App::group_name)
            .on_submit(|app: &mut App, _: &mut Tx| app.submit_group())
            .build(&look.kit)
            // Another window's field is another: it takes the keyboard when it opens.
            .key(format!("thread-group-name-{number}"));
        field.autofocus()
    });
    let groups = offered.into_iter().map(|group| {
        let key = format!("thread-group-{}", group.id);
        Button::new(group.name.clone())
            .variant(ButtonVariant::Ghost)
            .disabled(busy)
            .on_press(move |app: &mut App| app.apply_group(Some(group.clone())))
            .build(&look.kit)
            .key(key)
            .press_on_return()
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
    let card = col()
        .key("thread-group-dialog")
        .role("dialog")
        .label(title)
        .w(420.0)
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
        .child(col().key("thread-group-offered").children(groups))
        .child(
            row()
                .gap(8.0)
                .pt(6.0)
                .child(el().grow(1.0))
                // Without a field the keyboard starts on the button that says no.
                .child(if writes { cancel } else { cancel.autofocus() })
                .child(confirm),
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

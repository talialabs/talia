//! Archived threads: seeing, searching, unarchiving and deleting them: what is drawn. The web app's
//! "Archive" page (`ArchivedThreadsPanel.tsx`). A row does not open its thread: the web app shows an
//! archived thread nowhere, until it is unarchived.

use rune::{El, Icon, Key, KeyEvent, PointerPress, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem, TextInput};
use talia_native_client::archive::{Entry, Group};
use talia_native_client::issues::ago;
use talia_native_client::time::Millis;

use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::settings_page::card;

pub const SEARCH: &str = "archive-search";
const MENU: &str = "archive-menu";

fn act(app: &mut App, change: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn search_text(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => main.archive.search_text(),
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

pub(crate) fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    menu(look, main, layer);
    let problem = main.archive_problem().map(|words| {
        text(words.to_owned())
            .key("archive-problem")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    let body = if main.has_archived() {
        list(look, app, main)
    } else if main.archive.groups().is_some() {
        nothing(look)
    } else if let Some(why) = main.archive.error().filter(|_| !main.archive.loading()) {
        failed(look, why)
    } else {
        col().key("archive-loading").items_center().py(40.0).child(
            text("Loading archived threads")
                .role("status")
                .font(SMALL)
                .color(look.muted),
        )
    };
    col().gap(12.0).children(problem).child(body)
}

fn failed(look: &Look, why: &str) -> El {
    let title = row()
        .gap(8.0)
        .items_center()
        .child(icon(&icons::ARCHIVE, 14.0).color(look.muted))
        .child(
            text("Could not load archived threads")
                .font(SMALL_MEDIUM)
                .color(look.text),
        );
    let said = col()
        .padding(16.0)
        .gap(4.0)
        .role("alert")
        .child(title)
        .child(text(why.to_owned()).font(TINY).color(look.muted).wrap());
    card(look, vec![said]).key("archive-failed")
}

fn tile(look: &Look, sign: &'static Icon, title: &str, about: &str) -> El {
    col()
        .w(200.0)
        .padding(14.0)
        .gap(6.0)
        .radius(12.0)
        .border(1.0, look.line)
        .child(icon(sign, 16.0).color(look.muted))
        .child(text(title.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(text(about.to_owned()).font(TINY).color(look.muted).wrap())
}

/// Nothing is archived: what archives a thread.
fn nothing(look: &Look) -> El {
    col()
        .key("archive-empty")
        .items_center()
        .pt(76.0)
        .gap(8.0)
        .child(icon(&icons::ARCHIVE, 24.0).color(look.muted))
        .child(text("No archived threads").font(TITLE).color(look.text))
        .child(
            text("Threads you archive stay searchable here and can be restored at any time.")
                .font(SMALL)
                .color(look.muted)
                .wrap(),
        )
        .child(
            row()
                .pt(12.0)
                .gap(12.0)
                .child(tile(
                    look,
                    &icons::ARCHIVE,
                    "Archive a thread",
                    "From its menu in the sidebar.",
                ))
                .child(tile(
                    look,
                    &icons::CHECK,
                    "Settled threads",
                    "Cleared from Settled.",
                )),
        )
}

fn list(look: &Look, app: &App, main: &Main) -> El {
    let search = TextInput::new(main.archive.search())
        .label("Search archived threads")
        .placeholder("Search archived threads")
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
                if event.key == Key::Escape && !main.archive.search().text.is_empty() {
                    main.clear_archive_search();
                    cleared = true;
                }
            });
            cleared
        })
        .build(&look.kit)
        .key(SEARCH)
        .fill(look.raised)
        .radius(8.0);
    let found = main.archived();
    let content = if found.is_empty() {
        col()
            .key("archive-no-matches")
            .role("status")
            .items_center()
            .py(40.0)
            .gap(8.0)
            .child(icon(&icons::SEARCH, 16.0).color(look.faint))
            .child(
                text(format!(
                    "No archived threads match “{}”.",
                    main.archive.search().text.trim()
                ))
                .font(SMALL)
                .color(look.muted)
                .wrap(),
            )
            .child(
                row()
                    .key("archive-clear")
                    .role("button")
                    .focusable(true)
                    .label("Clear search")
                    .h(26.0)
                    .px(8.0)
                    .radius(7.0)
                    .center()
                    .hover_fill(look.hover)
                    .child(text("Clear search").font(TINY).color(look.text))
                    .on_press(|app: &mut App| act(app, Main::clear_archive_search))
                    .press_on_return(),
            )
    } else {
        col()
            .key("archive-groups")
            .gap(20.0)
            .children(found.iter().map(|one| group(look, main, one, app.now)))
    };
    col()
        .key("archive-list")
        .gap(12.0)
        .child(search)
        .child(content)
}

fn group(look: &Look, main: &Main, group: &Group, now: Millis) -> El {
    let title = row()
        .h(24.0)
        .gap(8.0)
        .items_center()
        .child(icon(&icons::FOLDER, 14.0).color(look.muted))
        .child(
            text(group.title.clone())
                .role("heading")
                .font(TITLE)
                .color(look.muted)
                .truncate(),
        );
    let rows = group.threads.iter();
    let rows = rows.map(|entry| thread(look, main, entry, now)).collect();
    col()
        .key(format!("archived-project-{}", group.project))
        .gap(8.0)
        .child(title)
        .child(card(look, rows))
}

fn button(
    look: &Look,
    key: String,
    sign: &'static Icon,
    words: &str,
    title: &str,
    busy: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    let color = if words == "Delete" {
        look.failed
    } else {
        look.text
    };
    let button = row()
        .key(key)
        .size(28.0, 28.0)
        .radius(8.0)
        .border(1.0, look.line)
        .center()
        .role("button")
        .focusable(true)
        .label(format!("{words} {title}"))
        .help(words)
        .child(icon(sign, 14.0).color(color));
    if busy {
        return button.aria_disabled(true).opacity(0.45);
    }
    button
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| act(app, &press))
        .press_on_return()
}

fn thread(look: &Look, main: &Main, entry: &Entry, now: Millis) -> El {
    let (id, title) = (&entry.row.id, &entry.row.title);
    let busy = main.archive_busy(id);
    let messages = entry.messages.map(|count| {
        let word = if count == 1 { "message" } else { "messages" };
        text(format!("{count} {word}")).font(TINY).color(look.muted)
    });
    let when = el()
        .help(format!("Created {}", ago(&entry.created_at, now)))
        .child(
            text(format!("Archived {}", ago(&entry.archived_at, now)))
                .font(TINY)
                .color(look.muted),
        );
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(
            text(title.clone())
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate(),
        )
        .child(row().gap(8.0).child(when).children(messages));
    let (unarchive, delete, menu) = (id.clone(), id.clone(), id.clone());
    row()
        .key(format!("archived-{id}"))
        .role("group")
        .label(title.clone())
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .items_center()
        .child(words)
        .child(button(
            look,
            format!("unarchive-{id}"),
            &icons::ARCHIVE_RESTORE,
            "Unarchive",
            title,
            busy,
            move |main| main.unarchive(&unarchive),
        ))
        .child(button(
            look,
            format!("delete-archived-{id}"),
            &icons::TRASH,
            "Delete",
            title,
            busy,
            move |main| main.delete_archived(&delete),
        ))
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            act(app, |main| {
                if !main.archive_busy(&menu) {
                    main.open_archive_menu(&menu, at);
                }
            });
        })
}

/// The row's two buttons as a menu, at the point that was right-clicked.
fn menu(look: &Look, main: &Main, layer: &mut Vec<El>) {
    let Some((entry, at)) = main.archive_menu() else {
        return;
    };
    let (unarchive, delete) = (entry.row.id.clone(), entry.row.id.clone());
    Menu::new(MENU)
        .label(format!("Actions for {}", entry.row.title))
        .at(at.x, at.y)
        .open(true)
        .on_close(|app: &mut App| act(app, Main::close_archive_menu))
        .item(
            MenuItem::new("Unarchive")
                .on_select(move |app: &mut App| act(app, |main| main.unarchive(&unarchive))),
        )
        .item(
            MenuItem::new("Delete")
                .on_select(move |app: &mut App| act(app, |main| main.delete_archived(&delete))),
        )
        .build_overlay(&look.kit, layer);
}

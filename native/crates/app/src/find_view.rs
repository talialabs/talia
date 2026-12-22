//! The sidebar while its field is searched: the rows found, with the words that were found in them.
//! After `SidebarSearchResultRow` and `ThreadSearchMatchExcerpt`.

use rune::{El, Key, KeyEvent, ScrollSpec, Span, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::find::{self, Match};
use talia_native_client::time::age;
use talia_native_client::wire::Project;

use crate::app::find::Found;
use crate::app::{App, Main, Screen};
use crate::look::{BODY, Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::{composer, icons, sidebar};

/// The button of the project filter.
pub const SCOPE: &str = "project-scope";

/// The key of the search field.
pub const FIELD: &str = "search";

/// Brings the keyboard to the sidebar's search, showing the sidebar if it is put away.
pub fn focus_search(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.sidebar_hidden = false;
        tx.focus_when_shown(FIELD, false);
    }
}

/// The field was edited.
pub fn changed(app: &mut App, tx: &mut Tx) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| main.search_changed(now)) {
        tx.wake_at_unix_key(crate::app::find::WAKE, due);
    }
}

/// Return, the arrows and Escape in the field. True when the key is taken.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    let Some(main) = app.main_mut() else {
        return false;
    };
    if mods.cmd || mods.alt || mods.shift {
        return false;
    }
    let searching = !main.thread_query().is_empty();
    match event.key {
        Key::Escape => {
            if searching {
                main.clear_search();
            } else {
                composer::focus(tx);
            }
            true
        }
        Key::Down | Key::Up if searching => {
            if let Some(id) = main.search_move(event.key == Key::Down) {
                tx.scroll_into_view(row_key(&id));
            }
            true
        }
        Key::Enter if searching => {
            main.open_highlighted();
            show(main, tx);
            true
        }
        _ => false,
    }
}

/// After a result was opened: brings the found message into sight.
fn show(main: &mut Main, tx: &mut Tx) {
    if let Some(found) = main.take_found() {
        tx.scroll_center(found);
    }
}

fn row_key(thread: &str) -> String {
    format!("found:{thread}")
}

/// The button beside the search that filters the list by project (`SidebarProjectScopeMenu`).
pub fn scope_button(look: &Look, main: &Main) -> El {
    let scoped = main.scoped_projects();
    let name = if scoped.is_empty() {
        "Projects".to_owned()
    } else {
        let names: Vec<&str> = scoped.iter().map(|one| one.title.as_str()).collect();
        format!("Projects: {}", names.join(", "))
    };
    let sign = match scoped[..] {
        [] => icon(&icons::FOLDER, 16.0).color(look.muted),
        [one] => sidebar::badge(look, &one.title),
        [first, second, ..] => row()
            .gap(1.0)
            .child(sidebar::badge(look, &first.title))
            .child(sidebar::badge(look, &second.title)),
    };
    el().key(SCOPE)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .role("button")
        .label(name)
        .expanded(main.find.menu)
        .hover_fill(look.hover)
        .child(sign)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_scope_menu();
            }
        })
}

fn menu_query(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.find.menu_query,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn close(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.find.menu = false;
    }
}

/// A line of the project list.
fn choice(look: &Look, key: String, label: &str, sign: El, on: Option<bool>) -> El {
    let line = row()
        .key(key)
        .role(if on.is_some() {
            "menuitemcheckbox"
        } else {
            "menuitem"
        })
        .focusable(true)
        .label(label.to_owned())
        .h(30.0)
        .px(8.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .child(sign)
        .child(
            text(label.to_owned())
                .font(TINY_MEDIUM)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        );
    match on {
        Some(on) => line.checked(on).child(
            el().w(14.0)
                .children(on.then(|| icon(&icons::CHECK, 14.0).color(look.text))),
        ),
        None => line,
    }
}

/// Picks one project, or with Shift adds it to the ones picked or takes it out.
fn pick(app: &mut App, tx: &mut Tx, id: &str) {
    let now = app.time();
    let toggle = tx.mods().shift;
    if !toggle {
        close(app);
    }
    let Some(main) = app.main_mut() else { return };
    let due = if toggle {
        main.toggle_scope(id, now)
    } else {
        main.set_scope(vec![id.to_owned()], now)
    };
    if let Some(due) = due {
        tx.wake_at_unix_key(crate::app::find::WAKE, due);
    }
}

fn project_line(look: &Look, main: &Main, project: &Project) -> El {
    let id = project.id.clone();
    let on = main.scoped_projects().iter().any(|one| one.id == id);
    let sign = sidebar::badge(look, &project.title);
    choice(look, format!("scope:{id}"), &project.title, sign, Some(on))
        .on_press(move |app: &mut App, tx: &mut Tx| pick(app, tx, &id))
}

/// The list of the projects, under the button.
pub fn scope_menu(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    if !main.find.menu || main.sidebar_hidden {
        return;
    }
    let look = app.look(dark);
    let field = TextInput::new(&main.find.menu_query)
        .label("Search projects")
        .placeholder("Search projects...")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(menu_query)
        .build(&look.kit)
        .key("scope-search")
        .radius(7.0)
        .autofocus()
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape {
                close(app);
            }
            escape
        });
    let query = find::fold(&main.find.menu_query.text);
    let mut lines = vec![field];
    if query.is_empty() {
        let add = icon(&icons::FOLDER_PLUS, 16.0).color(look.muted);
        lines.push(
            choice(look, "scope-add".into(), "Add project", add, None).on_press(|app: &mut App| {
                close(app);
                if let Some(main) = app.main_mut() {
                    main.open_add_project();
                }
            }),
        );
        let all = main.scoped_projects().is_empty();
        let folder = icon(&icons::FOLDER, 16.0).color(look.muted);
        lines.push(
            choice(look, "scope-all".into(), "All projects", folder, Some(all)).on_press(
                |app: &mut App, tx: &mut Tx| {
                    close(app);
                    let now = app.time();
                    if let Some(due) = app.main_mut().and_then(|main| main.set_scope(vec![], now)) {
                        tx.wake_at_unix_key(crate::app::find::WAKE, due);
                    }
                },
            ),
        );
    }
    let found: Vec<El> = { main.view.shell.projects.iter() }
        .filter(|project| find::fold(&project.title).contains(&query))
        .map(|project| project_line(look, main, project))
        .collect();
    if found.is_empty() && !query.is_empty() {
        lines.push(
            col()
                .key("scope-none")
                .px(8.0)
                .py(6.0)
                .child(text("No matching projects.").font(TINY).color(look.muted)),
        );
    }
    lines.extend(found);
    let scrim = el()
        .key("scope-scrim")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .anchored_backdrop(SCOPE)
        .on_press(close);
    let list = col()
        .key("scope-menu")
        .role("menu")
        .label("Projects")
        .anchored(SCOPE, rune::Side::Bottom, rune::Align::Start, 4.0)
        .w(240.0)
        .max_h(360.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(4.0)
        .py(4.0)
        .gap(1.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.edge)
        .box_shadow(look.raised_shadow)
        .children(lines);
    layer.push(scrim);
    layer.push(list);
}

/// What stands where the filter or the server leaves no thread to list (`showEmptyState`).
pub fn no_threads(look: &Look, main: &Main) -> El {
    let scoped = main.scoped_projects();
    let settled = main.view.shell.threads.iter().any(|thread| {
        thread.section == talia_native_client::shell::Section::Settled
            && main.in_scope(&thread.project_id)
    });
    let words = if main.view.shell.projects.is_empty() {
        "No projects yet".to_owned()
    } else {
        match scoped[..] {
            [] => "No threads yet".to_owned(),
            [one] if settled => format!("No active threads in {}", one.title),
            [one] => format!("No threads in {} yet", one.title),
            _ if settled => "No active threads in these projects".to_owned(),
            _ => "No threads in these projects yet".to_owned(),
        }
    };
    col()
        .key("no-threads")
        .padding(8.0)
        .gap(4.0)
        .child(text(words).font(SMALL).color(look.muted).wrap())
        .children(main.view.shell.projects.is_empty().then(|| {
            text("Add one to see its threads here.")
                .font(SMALL)
                .color(look.faint)
                .wrap()
        }))
}

/// The row of the thread that a search result led to.
pub fn mark(look: &Look, row: El) -> El {
    // The outer box takes the row's own key from the list that holds it.
    let tinted = col()
        .key("found-message")
        .radius(10.0)
        .fill(look.hover)
        .child(row);
    col().child(tinted)
}

/// The list in place of the threads.
pub fn results(app: &App, main: &Main, dark: bool) -> El {
    let look = app.look(dark);
    let results = main.search_results();
    if results.rows.is_empty() {
        return col()
            .key("search-empty")
            .role("status")
            .pt(24.0)
            .px(8.0)
            .center()
            .child(
                text(results.empty.words())
                    .font(SMALL)
                    .color(look.muted)
                    .wrap(),
            );
    }
    let highlighted = main.highlighted(&results.rows);
    let rows = results.rows.iter().enumerate().map(|(index, found)| {
        let chosen = main.thread_id() == Some(&found.thread.id);
        let lit = index == highlighted || chosen;
        result(
            look,
            app,
            found,
            &results.hit_query,
            lit,
            index == highlighted,
        )
    });
    col()
        .key("search-results")
        .role("listbox")
        .label("Thread search results")
        .gap(1.0)
        .children(rows)
}

fn result(look: &Look, app: &App, found: &Found, query: &str, lit: bool, next: bool) -> El {
    let thread = &found.thread;
    let id = thread.id.clone();
    let title = row()
        .gap(10.0)
        .items_center()
        .child(
            text(thread.title.as_str())
                .font(if lit { TITLE } else { BODY })
                .color(if lit { look.title } else { look.muted })
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
        .child(text(age(thread.at, app.now)).font(TINY).color(look.faint));
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .child(title)
        .children(found.hit.as_ref().map(|hit| excerpt(look, hit, query)));
    let line = row()
        .key(row_key(&id))
        .role("option")
        .checked(next)
        .label(format!("{}, {}", thread.title, thread.project))
        .min_h(36.0)
        .px(10.0)
        .py(4.0)
        .gap(6.0)
        .items_center()
        .radius(8.0)
        .child(sidebar::badge(look, &thread.project))
        .child(words)
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.open_found(&id);
                // The field keeps the keyboard, as in the web app.
                show(main, tx);
            }
        });
    if lit {
        line.fill(look.card)
    } else {
        line.hover_fill(look.hover)
    }
}

/// Who said it, and the words around the ones searched for, which are marked.
pub(crate) fn excerpt(look: &Look, hit: &Match, query: &str) -> El {
    let (who, ink) = if hit.from_user() {
        ("You:", look.working)
    } else {
        ("Agent:", look.done)
    };
    let marks: Vec<Span> = find::highlight(&hit.snippet, query)
        .into_iter()
        .map(|range| {
            Span::new(range.start, range.end)
                .weight(600.0)
                .color(look.title)
                .bg(look.hover, 1.0)
        })
        .collect();
    row()
        .gap(4.0)
        .items_center()
        .child(text(who).font(TINY).color(ink))
        .child(
            text(hit.snippet.as_str())
                .spans(marks)
                .font(TINY)
                .color(look.muted)
                .grow(1.0)
                .min_w(0.0)
                .truncate(),
        )
}

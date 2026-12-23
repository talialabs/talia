//! The sidebar while its field is searched: the rows found, with the words that were found in them.
//! After `SidebarSearchResultRow` and `ThreadSearchMatchExcerpt`.

use std::sync::Arc;

use rune::{El, Key, KeyEvent, ScrollSpec, Span, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::find::{self, Match};
use talia_native_client::time::age;
use talia_native_client::wire::Project;

use crate::app::find::FoundAt;
use crate::app::{App, Main, Screen};
use crate::look::{BODY, Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::{icons, sidebar};

/// The button of the project filter.
pub const SCOPE: &str = "project-list";

/// The key of the search field.
pub const FIELD: &str = "search";

/// The field was edited.
pub fn changed(app: &mut App, tx: &mut Tx) {
    let now = app.time();
    if let Some(due) = app.main_mut().and_then(|main| main.search_changed(now)) {
        tx.wake_at_unix_key(crate::app::find::WAKE, due);
    }
}

/// After a result was opened: brings the found message into sight.
pub(crate) fn show(main: &mut Main, tx: &mut Tx) {
    if let Some(found) = main.take_found() {
        tx.scroll_center(found);
    }
}

pub(crate) fn row_key(thread: &str) -> String {
    format!("found:{thread}")
}

/// The button beside the search that filters the list by project (`SidebarProjectScopeMenu`).
pub fn scope_button(app: &App, look: &Look, main: &Main) -> El {
    let scoped = app.scoped(main);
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
        .expanded(main.places.menu)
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
        main.close_projects();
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
fn pick(app: &mut App, tx: &mut Tx, server: &str, id: &str) {
    let now = app.time();
    let toggle = tx.mods().shift;
    if !toggle {
        close(app);
    }
    let due = if toggle {
        let main = app.server_mut(server);
        main.and_then(|main| main.toggle_scope(id, now))
    } else {
        app.set_scope_everywhere(Some((server, id)))
    };
    if let Some(due) = due {
        tx.wake_at_unix_key(crate::app::find::WAKE, due);
    }
}

/// A server whose projects are listed: `name` once there is more than one.
struct Of<'a> {
    server: &'a str,
    screen: &'a Main,
    shown: bool,
    name: Option<&'a str>,
}

fn project_line(look: &Look, of: &Of, project: &Project) -> El {
    let id = project.id.clone();
    let on = of.screen.scoped_projects().iter().any(|one| one.id == id);
    let sign = sidebar::badge(look, &project.title);
    let server: Arc<str> = Arc::from(of.server);
    // The keys of the shown server's lines are the plain ones.
    let line = if of.shown {
        id.clone()
    } else {
        format!("{server}:{id}")
    };
    let settings = {
        let (id, server) = (id.clone(), Arc::clone(&server));
        el().key(format!("manage:{line}"))
            .size(22.0, 22.0)
            .radius(5.0)
            .center()
            .role("button")
            .label(format!("Project settings for {}", project.title))
            .hover_fill(look.hover)
            .child(icon(&icons::SETTINGS, 14.0).color(look.muted))
            .on_press(move |app: &mut App, tx: &mut Tx| {
                if server.as_ref() != app.shown_server() {
                    close(app);
                }
                app.open_there(&server, tx, |main| main.edit_project(&id));
            })
    };
    let mut choice = choice(
        look,
        format!("scope:{line}"),
        &project.title,
        sign,
        Some(on),
    );
    if let Some(name) = of.name {
        choice = choice.label(format!("{} on {name}", project.title)).child(
            text(name.to_owned())
                .font(TINY)
                .color(look.faint)
                .max_w(96.0)
                .truncate(),
        );
    }
    choice
        .child(settings)
        .on_press(move |app: &mut App, tx: &mut Tx| pick(app, tx, &server, &id))
}

/// The list of the projects, under the button (`SidebarProjectScopeMenu`).
pub fn scope_menu(app: &App, main: &Main, dark: bool) -> Option<El> {
    if !main.places.menu || main.sidebar_hidden {
        return None;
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
    let mut lines = Vec::new();
    if query.is_empty() {
        let add = icon(&icons::FOLDER_PLUS, 16.0).color(look.muted);
        lines.push(
            choice(look, "add-project".into(), "Add project", add, None).on_press(
                |app: &mut App| {
                    close(app);
                    if let Some(main) = app.main_mut() {
                        main.open_add_project();
                    }
                },
            ),
        );
        let all = !app.narrowed(main);
        let folder = icon(&icons::FOLDER, 16.0).color(look.muted);
        lines.push(
            choice(look, "scope-all".into(), "All projects", folder, Some(all)).on_press(
                |app: &mut App, tx: &mut Tx| {
                    close(app);
                    if let Some(due) = app.set_scope_everywhere(None) {
                        tx.wake_at_unix_key(crate::app::find::WAKE, due);
                    }
                },
            ),
        );
    }
    let several = app.every_screen(main).nth(1).is_some();
    let found: Vec<El> = app
        .every_screen(main)
        .enumerate()
        .flat_map(|(at, (server, screen))| {
            let of = Of {
                server,
                screen,
                shown: at == 0,
                name: several.then_some(screen.environment.as_str()),
            };
            { screen.view.shell.projects.iter() }
                .filter(|project| find::fold(&project.title).contains(&query))
                .map(|project| project_line(look, &of, project))
                .collect::<Vec<_>>()
        })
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
    let list = col()
        .key("scope-rows")
        .max_h(320.0)
        .min_h(0.0)
        .gap(1.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(lines);
    Some(
        col()
            .key("project-list-menu")
            .role("menu")
            .label("Projects")
            .anchored_fit(SCOPE, rune::Side::Bottom, rune::Align::Start, 4.0)
            .w(264.0)
            .px(4.0)
            .py(4.0)
            .gap(1.0)
            .radius(10.0)
            .fill(look.raised)
            .border(1.0, look.line)
            .box_shadow(look.raised_shadow)
            .hit()
            .modal(true, close)
            .child(field)
            .child(list),
    )
}

/// What stands where the filter or the server leaves no thread to list (`showEmptyState`).
pub fn no_threads(app: &App, look: &Look, main: &Main) -> El {
    let scoped = app.scoped(main);
    let narrowed = !scoped.is_empty();
    let settled = app.every_screen(main).any(|(_, screen)| {
        screen.view.shell.threads.iter().any(|thread| {
            thread.section == talia_native_client::shell::Section::Settled
                && screen.lists(&thread.project_id, narrowed)
        })
    });
    let none = app
        .every_screen(main)
        .all(|(_, screen)| screen.view.shell.projects.is_empty());
    let words = if none {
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
        .children(none.then(|| {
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
    let (found, empty) = app.search_results(main);
    if found.is_empty() {
        return col()
            .key("search-empty")
            .role("status")
            .pt(24.0)
            .px(8.0)
            .center()
            .child(text(empty.words()).font(SMALL).color(look.muted).wrap());
    }
    let highlighted = app.found_result(main);
    // With more than one server a row says whose it is.
    let several = app.every_screen(main).nth(1).is_some();
    let rows = found.iter().map(|row| {
        let chosen = !row.there && main.thread_id() == Some(&row.found.thread.id);
        let next = highlighted.as_ref() == Some(&row.key);
        let server = several.then(|| app.server_screen(&row.server));
        let server = server.flatten().map(|screen| screen.environment.as_str());
        result(look, app, row, server, next || chosen, next)
    });
    col()
        .key("search-results")
        .role("listbox")
        .label("Thread search results")
        .gap(1.0)
        .children(rows)
}

fn result(
    look: &Look,
    app: &App,
    row_of: &FoundAt,
    server: Option<&str>,
    lit: bool,
    next: bool,
) -> El {
    let FoundAt {
        found, hit_query, ..
    } = row_of;
    let thread = &found.thread;
    let id = thread.id.clone();
    let at = Arc::clone(&row_of.server);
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
        .children(server.map(|label| {
            text(label.to_owned())
                .font(TINY)
                .color(look.faint)
                .truncate()
        }))
        .children(found.hit.as_ref().map(|hit| excerpt(look, hit, hit_query)));
    let line = row()
        .key(row_key(&row_of.key))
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
            app.open_there(&at, tx, |main| main.open_result(&id));
            // The field keeps the keyboard, as in the web app.
            if let Some(main) = app.main_mut() {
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

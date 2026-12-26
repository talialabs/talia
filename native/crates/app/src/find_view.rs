//! The sidebar while its field is searched: the rows found, with the words that were found in them.
//! After `SidebarSearchResultRow` and `ThreadSearchMatchExcerpt`.

use std::collections::HashMap;
use std::sync::Arc;

use rune::{
    El, Key, KeyEvent, PointerPress, ScrollSpec, Span, TextEdit, Tx, col, el, icon, row, text,
};
use rune_kit::TextInput;
use talia_native_client::find::{self, Match};
use talia_native_client::settings::Machine;
use talia_native_client::shell::groups::Member;
use talia_native_client::time::age;

use crate::app::find::FoundAt;
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{BODY, Look, SMALL, TINY, TINY_MEDIUM, TITLE};
use crate::project_setup_view::icon;
use crate::{composer, glance_view, sidebar, tidy_view};

/// The button of the project filter.
pub const SCOPE: &str = "project-list";

/// The key of the search field.
pub const FIELD: &str = "search";

/// The cross in the field.
pub const CLEAR: &str = "clear-search";

/// The field was edited.
pub fn changed(app: &mut App, tx: &mut Tx) {
    // Other words start with none lit.
    app.choose_search(None);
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
    let scoped = app.scoped_titles(main);
    let name = if scoped.is_empty() {
        "Projects".to_owned()
    } else {
        format!("Projects: {}", scoped.join(", "))
    };
    let sign = match &scoped[..] {
        [] => icon(&icons::FOLDER, 16.0).color(look.muted),
        [one] => icon::named(look, main, one, 16.0),
        [first, second, ..] => row()
            .gap(1.0)
            .child(icon::named(look, main, first, 16.0))
            .child(icon::named(look, main, second, 16.0)),
    };
    el().key(SCOPE)
        .size(28.0, 28.0)
        .radius(7.0)
        .center()
        .role("button")
        .help(name.clone())
        .label(name)
        .expanded(main.places.menu)
        .focusable(true)
        .press_on_return()
        .keyboard_focus_only()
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
pub(crate) fn choice(look: &Look, key: String, label: &str, sign: El, on: Option<bool>) -> El {
    let line = row()
        .key(key)
        .role(if on.is_some() {
            "menuitemcheckbox"
        } else {
            "menuitem"
        })
        .focusable(true)
        .preserve_focus_on_press(true)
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

/// A server and a project of it.
pub(crate) type ProjectOf = (Arc<str>, String);

/// A line of the list of projects: a project, or with several servers those of one repository.
pub(crate) struct Line {
    pub name: String,
    /// The one its key and its settings are.
    pub stands: ProjectOf,
    pub members: Vec<ProjectOf>,
    /// Of those on other machines, once the list has the projects of more than one server: the
    /// first one's sign, and what is said of them all.
    pub away: Option<(Machine, String)>,
}

pub(crate) fn project_lines(app: &App, main: &Main) -> Vec<Line> {
    if !app.several_servers() {
        let server: Arc<str> = Arc::from(app.shown_server());
        let projects = main.projects_in_order(&main.view.shell.projects);
        return projects
            .into_iter()
            .map(|project| Line {
                name: project.title.clone(),
                stands: (Arc::clone(&server), project.id.clone()),
                members: vec![(Arc::clone(&server), project.id.clone())],
                away: None,
            })
            .collect();
    }
    let of = |one: Member| (Arc::from(one.server), one.project.id.clone());
    let groups = app.project_groups(main);
    // Signs are for a list of more than one server's projects (`projectGroupsSpanEnvironments`).
    let mut all = groups.iter().flat_map(|group| &group.members);
    let spans = all
        .next()
        .is_some_and(|first| all.any(|one| one.server != first.server));
    // This machine's own, where the web app has the server that sent its page: asked once each.
    let mut here = HashMap::new();
    groups
        .into_iter()
        .map(|group| {
            let mut others: Vec<(&str, Machine)> = Vec::new();
            let mut away = 0;
            for member in group.members.iter().filter(|_| spans) {
                let Some(screen) = app.server_screen(member.server) else {
                    continue;
                };
                let mine = here.entry(member.server);
                if *mine.or_insert_with(|| screen.has_these_files()) {
                    continue;
                }
                away += 1;
                let kind = screen.drawn_config().machine();
                others.push((&screen.environment, kind));
            }
            others.sort_by_key(|&(name, _)| name);
            others.dedup_by_key(|&mut (name, _)| name);
            let names: Vec<&str> = others.iter().map(|&(name, _)| name).collect();
            let on = if away < group.members.len() {
                "Also on"
            } else {
                "On"
            };
            let sign = others.first().map(|&(_, kind)| kind);
            Line {
                stands: of(group.representative),
                members: group.members.iter().map(|&one| of(one)).collect(),
                away: sign.map(|kind| (kind, format!("{on} {}", names.join(", ")))),
                name: group.label,
            }
        })
        .collect()
}

/// Picks a line's projects, or with Shift (`more`) adds them to the ones picked or takes them out.
fn pick(app: &mut App, tx: &mut Tx, members: &[ProjectOf], on: bool, more: bool) {
    // Another list is read from its start.
    tx.scroll_into_view(sidebar::LIST_TOP);
    let now = app.time();
    let due = if more {
        let mut due = None;
        for (at, (server, _)) in members.iter().enumerate() {
            if members[..at].iter().any(|(known, _)| known == server) {
                continue;
            }
            let projects: Vec<&str> = { members.iter() }
                .filter(|(of, _)| of == server)
                .map(|(_, id)| id.as_str())
                .collect();
            let main = app.server_mut(server);
            let next = main.and_then(|main| main.toggle_scope(&projects, !on, now));
            due = due.into_iter().chain(next).min();
        }
        due
    } else {
        close(app);
        app.set_scope_everywhere(members)
    };
    if let Some(due) = due {
        tx.wake_at_unix_key(crate::app::find::WAKE, due);
    }
}

/// The key of a line. Those of the shown server have the plain ones.
pub(crate) fn line_key(app: &App, line: &Line) -> String {
    let (server, id) = &line.stands;
    if **server == *app.shown_server() {
        id.clone()
    } else {
        format!("{server}:{id}")
    }
}

fn is_on(app: &App, members: &[ProjectOf]) -> bool {
    members.iter().any(|(server, id)| {
        let screen = app.server_screen(server);
        screen.is_some_and(|screen| screen.scoped_projects().iter().any(|one| one.id == *id))
    })
}

fn project_line(app: &App, look: &Look, line: Line) -> El {
    let key = line_key(app, &line);
    let Line {
        name,
        stands: (server, id),
        members,
        away,
    } = line;
    let on = is_on(app, &members);
    let sign = match app.server_screen(&server) {
        Some(screen) => icon::of(look, screen, &id, 16.0),
        None => el().size(16.0, 16.0),
    };
    let (name_of_pin, pins) = (name.clone(), members.clone());
    let settings = el()
        .key(format!("manage:{key}"))
        .size(22.0, 22.0)
        .radius(5.0)
        .center()
        .role("button")
        .focusable(true)
        .preserve_focus_on_press(true)
        .label(format!("Project settings for {name}"))
        .hover_fill(look.hover)
        .child(icon(&icons::SETTINGS, 14.0).color(look.muted))
        .on_press(move |app: &mut App| {
            close(app);
            app.open_project_page_on(&server, &id);
        });
    let mut choice = choice(look, format!("scope:{key}"), &name, sign, Some(on));
    // A sign and no words: the project's name needs the room.
    if let Some((kind, words)) = away {
        choice = choice
            .label(format!("{name}, {words}"))
            .child(glance_view::machine(look, kind).help(words));
    }
    let pin = tidy_view::project_pin(app, look, &name_of_pin, &pins);
    choice.hover_group().children(pin).child(settings).on_press(
        move |app: &mut App, tx: &mut Tx| {
            let more = tx.mods().shift;
            pick(app, tx, &members, on, more);
        },
    )
}

/// A line of the list under the button.
enum Offer {
    Add,
    All,
    Of(Line),
}

impl Offer {
    fn key(&self, app: &App) -> String {
        match self {
            Self::Add => "add-project".into(),
            Self::All => "scope-all".into(),
            Self::Of(line) => format!("scope:{}", line_key(app, line)),
        }
    }

    /// Does what a press of it does; `more` is Shift.
    fn take(&self, app: &mut App, tx: &mut Tx, more: bool) {
        match self {
            Self::Add => {
                close(app);
                // The project's thread comes in their place.
                app.leave_settings_for();
                app.add_project();
            }
            Self::All => {
                close(app);
                every_project(app, tx);
            }
            Self::Of(line) => {
                let on = is_on(app, &line.members);
                pick(app, tx, &line.members, on, more);
            }
        }
    }

    fn drawn(self, app: &App, look: &Look, main: &Main) -> El {
        let key = self.key(app);
        let line = match self {
            Self::Of(line) => return project_line(app, look, line),
            Self::Add => {
                let add = icon(&icons::FOLDER_PLUS, 16.0).color(look.muted);
                choice(look, key, "Add project", add, None)
            }
            Self::All => {
                let folder = icon(&icons::FOLDER, 16.0).color(look.muted);
                let all = !app.narrowed(main);
                choice(look, key, "All projects", folder, Some(all))
            }
        };
        line.on_press(move |app: &mut App, tx: &mut Tx| {
            let more = tx.mods().shift;
            self.take(app, tx, more);
        })
    }
}

/// What the list offers for the words in its field.
fn offered(app: &App, main: &Main) -> Vec<Offer> {
    let query = find::fold(&main.find.menu_query.text);
    let mut listed = project_lines(app, main);
    // Those of a machine that is filtered out are not offered, nor are archived ones.
    for line in &mut listed {
        line.members.retain(|(server, id)| {
            !main.hides(server)
                && app.server_screen(server).is_some_and(|screen| {
                    let mut projects = screen.view.shell.projects.iter();
                    projects.any(|one| one.id == *id && !one.archived)
                })
        });
    }
    listed.retain(|line| !line.members.is_empty());
    listed.sort_by_key(|line| !tidy_view::pinned(app, &line.members));
    listed.retain(|line| find::fold(&line.name).contains(&query));
    let first = [Offer::Add, Offer::All].into_iter();
    first
        .filter(|_| query.is_empty())
        .chain(listed.into_iter().map(Offer::Of))
        .collect()
}

/// The line Return takes: where the arrows stand, else the first of what was searched for, else the
/// one project that is chosen (`autoHighlight` and `initialSelectedIndex` of the web app's).
fn lit(app: &App, main: &Main, offers: &[Offer]) -> Option<usize> {
    let held = main.find.menu_lit.as_deref();
    if let Some(held) = held {
        return offers.iter().position(|offer| offer.key(app) == held);
    }
    if !find::fold(&main.find.menu_query.text).is_empty() {
        return (!offers.is_empty()).then_some(0);
    }
    let chosen = |offer: &Offer| matches!(offer, Offer::Of(line) if is_on(app, &line.members));
    offers.iter().position(chosen)
}

/// The keys of the list's field. With Shift, Return adds a project to those chosen or takes it out,
/// as a press does.
fn menu_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        close(app);
        return true;
    }
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt || !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some(main) = app.main() else {
        return false;
    };
    let offers = offered(app, main);
    let at = lit(app, main, &offers);
    if event.key == Key::Enter {
        if let Some(offer) = at.and_then(|at| offers.get(at)) {
            offer.take(app, tx, mods.shift);
        }
        return true;
    }
    if mods.shift || offers.is_empty() {
        return false;
    }
    let to = crate::new_thread::next(at, event.key == Key::Down, offers.len());
    let key = offers[to].key(app);
    tx.scroll_into_view_in(MENU, key.clone());
    if let Some(main) = app.main_mut() {
        main.find.menu_lit = Some(key);
    }
    true
}

const MENU: &str = "project-list-menu";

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
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.find.menu_lit = None;
            }
        })
        .build(&look.kit)
        .key("scope-search")
        .radius(7.0)
        .autofocus()
        .on_key_preview(menu_key);
    let offers = offered(app, main);
    let lit = lit(app, main, &offers);
    let mut lines: Vec<El> = (offers.into_iter().enumerate())
        .map(|(at, offer)| {
            let line = offer.drawn(app, look, main);
            // What Return takes.
            let line = if lit == Some(at) {
                line.fill(look.hover)
            } else {
                line
            };
            line.a11y_selected(lit == Some(at))
        })
        .collect();
    if lines.is_empty() {
        lines.push(
            col()
                .key("scope-none")
                .px(8.0)
                .py(6.0)
                .child(text("No matching projects.").font(TINY).color(look.muted)),
        );
    }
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
            .key(MENU)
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
            // A press on a row leaves the caret in the search field.
            .preserve_focus_on_press(true)
            .child(field)
            .child(list)
            .children(tidy_view::machine_filter(app, look, main)),
    )
}

/// Ends the filter by project, on every server.
fn every_project(app: &mut App, tx: &mut Tx) {
    if let Some(due) = app.set_scope_everywhere(&[]) {
        tx.wake_at_unix_key(crate::app::find::WAKE, due);
    }
}

/// What stands where the filter or the server leaves no thread to list (`showEmptyState`).
pub fn no_threads(app: &App, look: &Look, main: &Main) -> El {
    let scoped = app.scoped_titles(main);
    let narrowed = app.narrowed(main);
    let settled = app.every_screen(main).any(|(_, screen)| {
        screen.view.shell.threads.iter().any(|thread| {
            thread.section == talia_native_client::shell::Section::Settled
                && screen.lists(&thread.project_id, narrowed)
        })
    });
    let none = app
        .every_screen(main)
        .all(|(_, screen)| screen.view.shell.projects.is_empty());
    let filtered = !main.hidden_servers().is_empty();
    let words = if none {
        "No projects yet".to_owned()
    } else {
        match &scoped[..] {
            [] if filtered => "No threads in the selected environments".to_owned(),
            [] => "No threads yet".to_owned(),
            [one] if settled => format!("No active threads in {one}"),
            [one] => format!("No threads in {one} yet"),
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
        .children((!none && !scoped.is_empty()).then(|| {
            tidy_view::offer(
                look,
                "show-all-projects",
                "Show all projects",
                every_project,
            )
        }))
        .children((!none && filtered && scoped.is_empty()).then(|| tidy_view::show_all(look)))
}

/// The row of the thread that a search result or a quote led to, with so much light on it, of 255.
/// Its box stays when the light has gone, so that nothing in the row is made anew.
pub fn mark(look: &Look, row: El, light: u8) -> El {
    let strongest = look.hover;
    let fill = strongest.alpha(strongest.a * f32::from(light) / 255.0);
    // The outer box takes the row's own key from the list that holds it.
    let tinted = col()
        .key("found-message")
        .radius(10.0)
        .fill(fill)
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
    let (menu_of, menu_on) = (id.clone(), Arc::clone(&at));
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
        // Its own server's: two servers may have a project of one id.
        .children(
            app.server_screen(&row_of.server)
                .map(|main| icon::of(look, main, &thread.project_id, 16.0)),
        )
        .child(words)
        .on_secondary_press(move |app: &mut App, at: PointerPress, _: &mut Tx| {
            app.close_thread_card();
            app.row_menu_on(&menu_on, |main, now| {
                main.open_found_menu(&menu_of, at, now)
            });
        })
        .on_press(move |app: &mut App, tx: &mut Tx| {
            app.remember_search();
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

const CLEAR_SEARCHES: &str = "clear-searches";

pub(crate) fn recent_key(at: usize) -> String {
    format!("recent:{at}")
}

/// The last searches, in place of the threads, and the button that forgets them.
pub fn recents(app: &App, words: &[String], dark: bool) -> El {
    let look = app.look(dark);
    let chosen = app.searches.chosen();
    let count = words.len();
    let rows = words.iter().enumerate().map(|(at, words)| {
        let lit = chosen == Some(words.as_str());
        let (over, pressed) = (words.clone(), words.clone());
        let line = row()
            .key(recent_key(at))
            .role("option")
            .checked(lit)
            .label(words.clone())
            .focusable(true)
            .press_on_return()
            // A press leaves the caret in the field.
            .preserve_focus_on_press(true)
            .on_key_preview(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| {
                let on = at + 1 == count && event.key == Key::Down;
                if on {
                    tx.focus(CLEAR_SEARCHES, true);
                }
                on
            })
            .min_h(32.0)
            .px(10.0)
            .py(4.0)
            .gap(8.0)
            .items_center()
            .radius(8.0)
            .child(
                text(words.as_str())
                    .font(BODY)
                    .color(if lit { look.title } else { look.muted })
                    .grow(1.0)
                    .min_w(0.0)
                    .truncate(),
            )
            .child(icon(&icons::ARROW_UP_LEFT, 14.0).color(if lit {
                look.muted
            } else {
                look.faint
            }))
            .on_hover_change(move |app: &mut App, on: bool, _: &mut Tx| {
                if on {
                    app.choose_search(Some(over.clone()));
                }
            })
            .on_press(move |app: &mut App, tx: &mut Tx| {
                app.search_again(&pressed, tx);
                tx.focus_when_shown(FIELD, false);
            });
        if lit {
            line.fill(look.card)
        } else {
            line.hover_fill(look.hover)
        }
    });
    let clear = row()
        .key(CLEAR_SEARCHES)
        .role("button")
        .label("Clear search history")
        .focusable(true)
        // A stop of Tab of its own, and one more step of the arrows.
        .focus_group_item(false)
        .on_key_preview(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let on = event.key == Key::Up && count > 0;
            if on {
                tx.focus(recent_key(count - 1), true);
            }
            on
        })
        .press_on_return()
        .preserve_focus_on_press(true)
        .mt(8.0)
        .px(10.0)
        .py(4.0)
        .radius(6.0)
        .hover_fill(look.hover)
        .child(
            text("Clear search history")
                .font(TINY)
                .color(look.faint)
                .wrap()
                .min_w(0.0),
        )
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.forget_searches();
            if let Some(main) = app.main_mut() {
                main.end_search();
            }
            tx.focus_when_shown(FIELD, false);
        });
    col()
        .key("recent-searches")
        // The arrows go from line to line.
        .focus_group()
        .on_focus_within_change(|app: &mut App, within: bool, _: &mut Tx| {
            app.search_list_focus(within);
        })
        .on_key_preview(|app: &mut App, event: &KeyEvent, tx: &mut Tx| {
            let escape = event.key == Key::Escape;
            if escape {
                composer::focus_shown(app, tx);
            }
            escape
        })
        .child(
            col()
                .role("listbox")
                .label("Recent searches")
                .gap(1.0)
                .children(rows),
        )
        .child(col().items_start().child(clear))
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

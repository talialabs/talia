//! What stands over the message field of a new thread: "What should we build in …?", whose project
//! is a button with one list of every machine's projects (`DraftHeroHeadline.tsx`).

use std::sync::Arc;

use rune::{Align, El, Key, KeyEvent, ScrollSpec, Side, TextStyle, Tx, col, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::{find, starts, thread_groups};

use crate::app::threads::{Draft, Menu};
use crate::app::{App, Main};
use crate::find_view::{Line, line_key, project_lines};
use crate::look::{COLUMN_PAD, Look, SMALL, SMALL_MEDIUM, TINY};
use crate::palette_view::keys_of;
use crate::project_setup_view::icon as project_icon;
use crate::{ask, composer, glance_view, icons, new_thread, pane_view, starts_view, tidy_view};

/// The button with the project's name.
pub(crate) const PICKER: &str = "draft-project";
/// The search over its list.
pub(crate) const SEARCH: &str = "draft-project-search";
/// The last row of the list.
const ADD: &str = "draft-add-project";
/// Starts without a project, under the heading.
const NONE: &str = "no-project";

const LARGE: TextStyle = TextStyle::new(28.0, 400.0);
const LARGE_NAME: TextStyle = TextStyle::new(28.0, 500.0);
const MIDDLE: TextStyle = TextStyle::new(22.0, 400.0);
const MIDDLE_NAME: TextStyle = TextStyle::new(16.0, 500.0);
/// The width of a letter as a part of its height, on the broad side: whether the whole sentence
/// goes on one line is estimated, and one that does not has its own form.
const LETTER: f32 = 0.54;
const IN: &str = "What should we build in";

/// `room`: how wide the pane is.
pub(crate) fn view(app: &App, look: &Look, main: &Main, draft: &Draft, room: f32) -> El {
    let without = main.draft_is_scratch();
    let name = project_name(app, main, draft);
    let there = !name.is_empty();
    let picks = !offered(app, main, draft, "").is_empty();
    let picker = |style: TextStyle| {
        let (words, title) = match (without, there) {
            (true, _) => (starts::NO_PROJECT.to_owned(), None),
            (false, true) => (name.clone(), Some(name.clone())),
            (false, false) if picks => ("Choose a project".to_owned(), None),
            (false, false) => ("Add a project".to_owned(), None),
        };
        // It stands in the same row whatever form the sentence has, which changes with the room.
        let picker = self::picker(look, main, words, title, picks, style);
        row()
            .key("draft-picks")
            .min_w(0.0)
            .max_w_full()
            .child(picker)
    };
    let sentence = |words: String, style: TextStyle| text(words).font(style).color(look.title);
    let heading = if without {
        col().child(sentence("What should we work on?".into(), LARGE))
    } else if there {
        let letters = IN.chars().count() + name.chars().count() + 4;
        let fits = letters as f32 * LARGE.size * LETTER <= room - 2.0 * COLUMN_PAD;
        if fits {
            let line = row()
                .items_center()
                .justify_center()
                .gap(7.0)
                .child(sentence(IN.into(), LARGE));
            let end = sentence("?".into(), LARGE);
            line.child(picker(LARGE_NAME).child(end))
        } else {
            col()
                .items_center()
                .gap(6.0)
                .child(sentence("What should we build?".into(), MIDDLE))
                .child(picker(MIDDLE_NAME))
        }
    } else {
        row()
            .items_center()
            .justify_center()
            .gap(7.0)
            .child(picker(LARGE_NAME))
            .child(sentence("to start".into(), LARGE))
    };
    let said = match (without, there) {
        (true, _) => "What should we work on?".to_owned(),
        (false, true) => format!("{IN} {name}?"),
        (false, false) if picks => "Choose a project to start".to_owned(),
        (false, false) => "Add a project to start".to_owned(),
    };
    let under = if without {
        Some(picker(SMALL_MEDIUM))
    } else {
        let away = app.scratch_is_away();
        (away || app.scratch_server().is_some()).then(|| start_without(look, main, away))
    };
    // Where the groups are off the thread starts in none.
    let on = thread_groups::enabled(main.server_config().value());
    let group = draft.row.group.as_ref().filter(|_| on).map(|member| {
        row()
            .key("in-group")
            .max_w_full()
            .pt(8.0)
            .gap(6.0)
            .items_center()
            .justify_center()
            .child(icon(&icons::LIST_TREE, 16.0).color(look.muted))
            .child(
                text(format!("In group {}", member.group.name))
                    .font(SMALL)
                    .color(look.muted)
                    .truncate(),
            )
    });
    col()
        .key("draft-heading")
        .items_center()
        .px(COLUMN_PAD)
        .pb(20.0)
        .child(
            heading
                .key("draft-sentence")
                .role("heading")
                .label(said)
                .max_w_full(),
        )
        .children(under.map(|under| {
            row()
                .key("draft-without")
                .h(24.0)
                .mt(8.0)
                .max_w_full()
                .items_center()
                .justify_center()
                .child(under)
        }))
        .children(group)
}

/// What the lists of projects call the one of the new thread; empty where it is gone.
fn project_name(app: &App, main: &Main, draft: &Draft) -> String {
    let id = draft.row.project_id.as_str();
    let names = app.project_names(main);
    let mut projects = main.view.shell.projects.iter();
    names.title(app.shown_server(), id).map_or_else(
        || {
            let own = projects.find(|one| one.id == id);
            own.map(|one| one.title.clone()).unwrap_or_default()
        },
        str::to_owned,
    )
}

/// The name as a button. With no project anywhere it adds one.
fn picker(
    look: &Look,
    main: &Main,
    words: String,
    title: Option<String>,
    picks: bool,
    style: TextStyle,
) -> El {
    let open = main.draft_menu() == Some(Menu::Project);
    let name = text(words.clone())
        .font(style)
        .color(look.title)
        .min_w(0.0)
        .truncate();
    let name = match title {
        Some(title) => name.help_when_truncated(title),
        None => name,
    };
    let button = row()
        .key(PICKER)
        .role("button")
        .focusable(true)
        .press_on_return()
        .label(words)
        .expanded(open)
        .min_w(0.0)
        .max_w_full()
        .px(4.0)
        .gap(4.0)
        .items_center()
        .radius(8.0)
        .hover_fill(look.hover)
        .child(name)
        .child(icon(&icons::CHEVRON_DOWN, (style.size * 0.55).max(11.0)).color(look.muted))
        .on_press(move |app: &mut App, tx: &mut Tx| {
            if picks {
                open_list(app, tx);
            } else {
                app.add_project();
            }
        });
    pane_view::opens(main, starts_view::mark_of(Menu::Project), button)
}

/// `away`: it cannot be pressed until the server is back.
fn start_without(look: &Look, main: &Main, away: bool) -> El {
    let button = row()
        .key(NONE)
        .role("button")
        .focusable(true)
        .press_on_return()
        .label("Start without a project")
        .px(6.0)
        .h(24.0)
        .radius(6.0)
        .items_center()
        .child(
            text("or start without a project")
                .font(SMALL)
                .color(look.muted),
        );
    if away {
        let button = button.aria_disabled(true).opacity(0.5);
        return ask::reached(button).help(composer::RECONNECTING);
    }
    let button = button
        .hover_fill(look.hover)
        .on_press(|app: &mut App, tx: &mut Tx| {
            app.go_without_project(tx);
            composer::focus_shown(app, tx);
        });
    match keys_of(main, "chat.newWithoutProject") {
        Some(keys) => button.help(keys),
        None => button,
    }
}

fn open_list(app: &mut App, tx: &mut Tx) {
    // The rows keep the places they have now: a pin moves none while the list is open.
    let held = match app.main().and_then(|main| Some((main, main.new_draft()?))) {
        Some((main, draft)) => {
            let rows = sorted(app, main, draft).into_iter();
            rows.map(|line| line_key(app, &line)).collect()
        }
        None => return,
    };
    let Some(main) = app.main_mut() else { return };
    main.open_draft_menu(Menu::Project);
    main.starts.projects = held;
    pane_view::focus_now(main, tx, SEARCH, false);
}

/// The lines a thread can be started from (`pickableProjectGroups`): the one the new thread is in
/// before the pinned ones, and those before the rest.
fn sorted(app: &App, main: &Main, draft: &Draft) -> Vec<Line> {
    let mut lines = project_lines(app, main);
    for line in &mut lines {
        line.members.retain(|(server, id)| {
            app.server_screen(server).is_some_and(|screen| {
                let mut projects = screen.view.shell.projects.iter();
                projects.any(|one| one.id == *id && !one.archived && !screen.is_scratch(one))
            })
        });
    }
    lines.retain(|line| !line.members.is_empty());
    lines.sort_by_key(|line| {
        (
            !is_current(app, draft, line),
            !tidy_view::pinned(app, &line.members),
        )
    });
    lines
}

fn is_current(app: &App, draft: &Draft, line: &Line) -> bool {
    let shown = app.shown_server();
    let mut members = line.members.iter();
    members.any(|(server, id)| **server == *shown && *id == draft.row.project_id)
}

/// The same as they stand in the open list, for the words in its field.
fn offered(app: &App, main: &Main, draft: &Draft, typed: &str) -> Vec<Line> {
    let query = find::fold(typed);
    let mut lines = sorted(app, main, draft);
    let held = &main.starts.projects;
    if main.threads.menu == Some(Menu::Project) {
        lines.sort_by_cached_key(|line| {
            let key = line_key(app, line);
            let at = held.iter().position(|one| *one == key);
            at.unwrap_or(held.len())
        });
    }
    lines.retain(|line| find::fold(&line.name).contains(&query));
    lines
}

fn row_key(app: &App, line: &Line) -> String {
    format!("project:{}", line_key(app, line))
}

/// The keys of the rows, "Add project" the last while nothing is searched for.
fn keys(app: &App, main: &Main, lines: &[Line]) -> Vec<String> {
    let add = find::fold(&main.starts.search.text).is_empty();
    let rows = lines.iter().map(|line| row_key(app, line));
    rows.chain(add.then(|| ADD.to_owned())).collect()
}

/// The row Return takes: where the arrows stand, else the first (`autoHighlight`), which is the
/// chosen one while nothing is searched for.
fn lit(main: &Main, keys: &[String]) -> Option<usize> {
    let held = main.starts.lit.as_ref();
    let held = held.and_then(|held| keys.iter().position(|key| key == held));
    held.or((!keys.is_empty()).then_some(0))
}

fn close(app: &mut App, tx: &mut Tx) {
    if let Some(main) = app.main_mut() {
        main.threads.menu = None;
        composer::focus(main, tx);
    }
}

/// Does what a press of the row does.
fn take(app: &mut App, key: &str, tx: &mut Tx) {
    if key == ADD {
        close(app, tx);
        app.add_project();
        return;
    }
    let target = app.main().and_then(|main| {
        let draft = main.new_draft()?;
        let lines = offered(app, main, draft, "");
        let line = lines.into_iter().find(|line| row_key(app, line) == key)?;
        (!is_current(app, draft, &line)).then(|| target(app, line))
    });
    match target {
        // The one it is in already.
        None => close(app, tx),
        Some((server, project)) => app.choose_project_on(&server, &project, tx),
    }
}

/// Where a new thread of the line goes: to the machine it is on, else to the checkout that stands
/// for the line (`buildSidebarProjectPickerEntries`).
fn target(app: &App, line: Line) -> (Arc<str>, String) {
    let shown = app.shown_server();
    let here = line.members.iter().find(|(server, _)| **server == *shown);
    let stands = { line.members.iter() }.find(|one| **one == line.stands);
    let found = here.or(stands).or(line.members.first()).cloned();
    found.unwrap_or(line.stands)
}

fn list_key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        close(app, tx);
        return true;
    }
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt || mods.shift {
        return false;
    }
    if !matches!(event.key, Key::Up | Key::Down | Key::Enter) {
        return false;
    }
    let Some((main, draft)) = app.main().and_then(|main| Some((main, main.new_draft()?))) else {
        return false;
    };
    let keys = keys(
        app,
        main,
        &offered(app, main, draft, &main.starts.search.text),
    );
    let Some(at) = lit(main, &keys) else {
        return true;
    };
    if event.key == Key::Enter {
        if !tx.key_repeat() {
            take(app, &keys[at], tx);
        }
        return true;
    }
    let next = &keys[new_thread::next(Some(at), event.key == Key::Down, keys.len())];
    tx.scroll_into_view(next.clone());
    if let Some(main) = app.main_mut() {
        main.starts.lit = Some(next.clone());
    }
    true
}

impl App {
    /// The keys of a row's pin (`thread.pin`) in the open list: those of the lit project. False
    /// where the list is not open.
    pub(crate) fn pin_lit_project(&mut self, tx: &Tx) -> bool {
        let Some(main) = self.main() else {
            return false;
        };
        let open = main.threads.menu == Some(Menu::Project);
        let Some(draft) = main.new_draft().filter(|_| open) else {
            return false;
        };
        let lines = offered(self, main, draft, &main.starts.search.text);
        let keys = keys(self, main, &lines);
        let line = lit(main, &keys).and_then(|at| lines.into_iter().nth(at));
        if let Some(line) = line.filter(|_| !tx.key_repeat()) {
            tidy_view::toggle_pins(self, &line.members);
        }
        true
    }
}

fn project_row(app: &App, look: &Look, main: &Main, line: Line, on: bool) -> El {
    let key = row_key(app, &line);
    let (server, id) = &line.stands;
    let sign = project_icon::on(app, look, server, id, 16.0);
    let said = match &line.away {
        Some((_, where_)) => format!("{}, {where_}", line.name),
        None => line.name.clone(),
    };
    let pin = tidy_view::project_pin(app, look, &line.name, &line.members);
    let pressed = key.clone();
    starts_view::line(look, main, key, said, Some(on))
        .h(32.0)
        .hover_group()
        .child(sign)
        .child(
            text(line.name.clone())
                .font(SMALL)
                .color(look.text)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .help_when_truncated(line.name.clone()),
        )
        .children(pin)
        .children(
            line.away
                .map(|(kind, words)| glance_view::machine(look, kind).help(words)),
        )
        .on_press(move |app: &mut App, tx: &mut Tx| take(app, &pressed, tx))
}

/// The open list, over everything the pane has.
pub(crate) fn list(app: &App, look: &Look, main: &Main, draft: &Draft) -> Option<[El; 2]> {
    if main.draft_menu() != Some(Menu::Project) {
        return None;
    }
    let field = TextInput::new(&main.starts.search)
        .label("Search projects")
        .placeholder("Search projects...")
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(14.0)
        .on_edit(starts_view::query)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.starts.lit = None;
            }
        })
        .build(&look.kit)
        .key(SEARCH)
        .radius(7.0)
        .on_key_preview(list_key);
    let lines = offered(app, main, draft, &main.starts.search.text);
    let keys = keys(app, main, &lines);
    let lit = lit(main, &keys);
    let mut rows: Vec<El> = { lines.into_iter() }
        .map(|line| {
            let on = is_current(app, draft, &line);
            project_row(app, look, main, line, on)
        })
        .collect();
    if rows.len() < keys.len() {
        rows.push(
            starts_view::line(look, main, ADD.to_owned(), "Add project".into(), None)
                .h(32.0)
                .child(icon(&icons::FOLDER_PLUS, 16.0).color(look.muted))
                .child(text("Add project").font(SMALL).color(look.text))
                .on_press(|app: &mut App, tx: &mut Tx| take(app, ADD, tx)),
        );
    }
    let rows = { rows.into_iter().enumerate() }.map(|(at, line)| {
        if lit == Some(at) {
            line.fill(look.hover)
        } else {
            line
        }
    });
    let none = keys.is_empty().then(|| {
        row()
            .key("projects-none")
            .role("status")
            .label("No matching projects.")
            .h(32.0)
            .px(8.0)
            .items_center()
            .child(text("No matching projects.").font(TINY).color(look.muted))
    });
    let scroller = col()
        .key("projects")
        .role("list")
        .label("Projects")
        .mt(4.0)
        .max_h(320.0)
        // In a low window it is as high as what the card has left, and scrolls.
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .children(none);
    let stands = starts_view::Stands {
        side: Side::Bottom,
        align: Align::Center,
        width: 288.0,
        opener: PICKER,
    };
    Some(starts_view::float(
        look,
        main,
        Menu::Project,
        "Projects",
        stands,
        |frame| frame.child(field).child(scroller),
    ))
}

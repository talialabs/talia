//! For whom a page of the settings is, as a sentence over it: "Applying settings for [project] on
//! [machine] in [checkout]" (`SettingsScopeSentence.tsx`). Each part is a menu, with a search where
//! it is long. What is chosen stays on the next pages (`app/settings_scope.rs`). The pages that are
//! not of one machine are about "All environments" until one is picked: what is changed there is
//! changed on every connected server (`app/everywhere.rs`).

use rune::{El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::TextInput;
use talia_native_client::find;

use crate::app::everywhere::SHARED;
use crate::app::preferences::SCOPED_PAGES;
use crate::app::settings::{Choice, Page};
use crate::app::settings_machine::ONE_MACHINE;
use crate::app::settings_scope::Of;
use crate::app::{App, Main, Screen, pins};
use crate::glance_view;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::project_setup_view::icon as project_icon;

/// The id of "All environments", which no server has.
const ALL: &str = "all";
/// A menu with more lines than this has a search.
const SHORT: usize = 6;

/// A part of the sentence that is chosen.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Project,
    Machine,
    Checkout,
}

impl Part {
    fn key(self) -> &'static str {
        match self {
            Self::Project => "settings-scope",
            Self::Machine => "settings-machine",
            Self::Checkout => "settings-checkout",
        }
    }

    fn choice(self) -> Choice {
        match self {
            Self::Project => Choice::Scope,
            Self::Machine => Choice::Setting("settings-machine"),
            Self::Checkout => Choice::Setting("settings-checkout"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Project => "Project scope",
            Self::Machine => "Environment scope",
            Self::Checkout => "Checkout scope",
        }
    }

    fn search(self) -> &'static str {
        match self {
            Self::Project => "Search projects",
            Self::Machine => "Search environments",
            Self::Checkout => "Search checkouts",
        }
    }
}

/// The sign before a name.
#[derive(Clone)]
enum Sign {
    None,
    Drawn(&'static Icon),
    Project(Of),
}

/// What a line of a menu makes of the settings.
#[derive(Clone)]
enum Goes {
    Projects(Option<Of>),
    Checkout(Of),
    Everywhere,
    Machine(String),
}

#[derive(Clone)]
struct Line {
    id: String,
    name: String,
    detail: String,
    sign: Sign,
    away: bool,
    /// It has no page to show.
    disabled: bool,
    chosen: bool,
    goes: Goes,
}

/// A line with nothing said of it yet.
fn line(id: &str, name: &str, sign: Sign, goes: Goes) -> Line {
    Line {
        id: id.to_owned(),
        name: name.to_owned(),
        detail: String::new(),
        sign,
        away: false,
        disabled: false,
        chosen: false,
        goes,
    }
}

/// The lines of a part's menu, the one for all of them first.
fn lines(app: &App, main: &Main, page: Page, part: Part) -> Vec<Line> {
    match part {
        Part::Project => {
            let projects = app.settings_projects();
            // By its own id, which only another server's could have too.
            let same = |id: &str| projects.iter().filter(|one| one.of.project == id).count();
            let each: Vec<Line> = { projects.iter() }
                .map(|one| {
                    let id = if same(&one.of.project) > 1 {
                        format!("{}/{}", one.of.server, one.of.project)
                    } else {
                        one.of.project.clone()
                    };
                    let sign = Sign::Project(one.of.clone());
                    Line {
                        detail: one.detail.clone(),
                        chosen: one.current,
                        ..line(&id, &one.title, sign, Goes::Projects(Some(one.of.clone())))
                    }
                })
                .collect();
            let mut all = line("", "All projects", Sign::None, Goes::Projects(None));
            all.chosen = subject(app, main).settings_scope().is_none();
            [all].into_iter().chain(each).collect()
        }
        Part::Machine => {
            let shared = SHARED.contains(&page);
            let everywhere = shared && !main.everywhere.alone;
            let about = main.settings_about();
            let current = about.or(app.machines.current.as_deref());
            let mut listed = app.settings_machines(SCOPED_PAGES.contains(&page));
            pins::pinned_first(&mut listed, &main.pinned_machines(), |one| {
                &one.environment_id
            });
            let known = &app.machines.known;
            let same = |label: &str| known.iter().filter(|one| one.label == label).count() > 1;
            let all = shared.then(|| {
                let left_out = app.settings_left_out();
                Line {
                    // What is changed for all is not changed there.
                    detail: match left_out[..] {
                        [] => String::new(),
                        [one] => format!("Without {one}, which is offline"),
                        _ => format!("Without {}, which are offline", left_out.join(", ")),
                    },
                    chosen: everywhere,
                    ..line(
                        ALL,
                        "All environments",
                        Sign::Drawn(&icons::LAYERS),
                        Goes::Everywhere,
                    )
                }
            });
            let each = listed.into_iter().map(|one| {
                let id = &one.environment_id;
                let screen = app.server_screen(id);
                let kind = screen.map(|main| main.drawn_config().machine());
                let sign = glance_view::machine_sign(kind.unwrap_or_default());
                let shown = crate::ssh_view::address(&one.origin);
                let address = shown.split("://").last().unwrap_or_default();
                Line {
                    detail: if same(&one.label) {
                        shown.to_owned()
                    } else {
                        address.trim_end_matches('/').to_owned()
                    },
                    away: app.is_away(id),
                    disabled: screen.is_none(),
                    chosen: !everywhere && current == Some(id),
                    ..line(id, &one.label, Sign::Drawn(sign), Goes::Machine(id.clone()))
                }
            });
            all.into_iter().chain(each).collect()
        }
        Part::Checkout => checkout_lines(app, main, page),
    }
}

/// The checkouts of the shown project. The list of tasks can be for all of them, as it is until
/// one is chosen; every other page is about one.
fn checkout_lines(app: &App, main: &Main, page: Page) -> Vec<Line> {
    let all_of_them = page == Page::Scheduled;
    let checkouts = app.settings_checkouts();
    // As the list of tasks has it: one of another machine is not offered and does not narrow.
    let only = main
        .chosen_checkout()
        .filter(|of| checkouts.iter().any(|one| one.of.server == of.server));
    let all = (all_of_them && !checkouts.is_empty()).then(|| {
        let shown = checkouts.iter().find(|one| one.current);
        let of = shown.map(|one| one.of.clone());
        Line {
            chosen: only.is_none(),
            ..line(
                "all-checkouts",
                "All checkouts",
                Sign::Drawn(&icons::FOLDER),
                Goes::Projects(of),
            )
        }
    });
    let each = checkouts.into_iter().map(|one| Line {
        chosen: if all_of_them {
            only == Some(&one.of)
        } else {
            one.current
        },
        detail: one.folder,
        ..line(
            &one.of.project.clone(),
            &one.name,
            Sign::Drawn(&icons::FOLDER),
            Goes::Checkout(one.of),
        )
    });
    all.into_iter().chain(each).collect()
}

/// The server a page is drawn from.
fn subject<'a>(app: &'a App, main: &'a Main) -> &'a Main {
    { main.settings_about() }
        .and_then(|machine| app.server_screen(machine))
        .unwrap_or(main)
}

/// Those of the lines that fit what is searched for.
fn found(main: &Main, lines: Vec<Line>) -> Vec<Line> {
    let query = find::fold(main.settings.scope_query.text.trim());
    let fits = |line: &Line| find::fold(&format!("{} {}", line.name, line.detail)).contains(&query);
    lines.into_iter().filter(fits).collect()
}

/// The line that Return takes: where the arrows stand, else the first of what was searched for,
/// else the chosen one.
fn lit(main: &Main, lines: &[Line]) -> Option<usize> {
    if let Some(held) = &main.settings.scope_lit {
        return lines.iter().position(|line| line.id == *held);
    }
    if !main.settings.scope_query.text.trim().is_empty() {
        return lines.iter().position(|line| !line.disabled);
    }
    lines.iter().position(|line| line.chosen)
}

fn close(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.close_choice();
        main.settings.scope_query.replace_text("");
        main.settings.scope_lit = None;
    }
}

fn take(app: &mut App, page: Page, part: Part, line: Line, tx: &mut Tx) {
    if line.disabled {
        return;
    }
    close(app);
    match line.goes {
        Goes::Projects(of) => app.choose_settings_project(of),
        Goes::Checkout(of) => app.choose_settings_checkout(of, page),
        Goes::Everywhere => app.open_settings_everywhere(page),
        Goes::Machine(id) => app.open_settings_of(&id, page),
    }
    tx.focus(format!("{}-trigger", part.key()), false);
}

/// The keys of an open menu, which its search has or else the menu itself.
fn menu_key(app: &mut App, page: Page, part: Part, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    if mods.cmd || mods.ctrl || mods.alt || mods.shift {
        return false;
    }
    if event.key == Key::Escape {
        close(app);
        tx.focus(format!("{}-trigger", part.key()), false);
        return true;
    }
    let Some(main) = app.main() else {
        return false;
    };
    let lines = found(main, lines(app, main, page, part));
    let at = lit(main, &lines);
    let count = lines.len();
    match event.key {
        Key::Enter => {
            if let Some(line) = at.and_then(|at| lines.get(at)) {
                take(app, page, part, line.clone(), tx);
            }
            true
        }
        Key::Up | Key::Down => {
            let down = event.key == Key::Down;
            // Round the list, past what cannot be chosen.
            let from = at.unwrap_or(if down { count.saturating_sub(1) } else { 0 });
            let step = |by: usize| (from + if down { by } else { count - by }) % count;
            let next = (1..=count).map(step).find(|at| !lines[*at].disabled);
            if let Some(next) = next {
                let id = lines[next].id.clone();
                let key = format!("{}-option-{id}", part.key());
                tx.scroll_into_view_in(format!("{}-rows", part.key()), key);
                if let Some(main) = app.main_mut() {
                    main.settings.scope_lit = Some(id);
                }
            }
            true
        }
        _ => false,
    }
}

fn query(app: &mut App) -> &mut TextEdit {
    match &mut app.screen {
        Screen::Main(main) => &mut main.settings.scope_query,
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

fn sign(look: &Look, app: &App, sign: &Sign) -> Option<El> {
    match sign {
        Sign::None => None,
        Sign::Drawn(drawn) => Some(icon(drawn, 14.0).color(look.muted)),
        Sign::Project(of) => Some(match app.server_screen(&of.server) {
            Some(screen) => project_icon::of(look, screen, &of.project, 14.0),
            None => el().size(14.0, 14.0),
        }),
    }
}

/// A part of the sentence: what is chosen, and its menu while that is open.
fn part(look: &Look, app: &App, main: &Main, page: Page, part: Part, layer: &mut Vec<El>) -> El {
    let all = lines(app, main, page, part);
    let open = main.choosing() == Some(part.choice());
    let chosen = all.iter().find(|line| line.chosen);
    let label = match (chosen, part) {
        (Some(line), _) => line.name.clone(),
        (None, Part::Project) => "Unavailable project".to_owned(),
        (None, Part::Machine) => "Unavailable environment".to_owned(),
        (None, Part::Checkout) => "Unavailable checkout".to_owned(),
    };
    let drawn = chosen.and_then(|line| sign(look, app, &line.sign));
    let away = chosen.is_some_and(|line| line.away);
    if open {
        layer.push(menu(look, app, main, page, part, all));
    }
    row()
        .key(format!("{}-trigger", part.key()))
        .role("combobox")
        .focusable(true)
        .press_on_return()
        .expanded(open)
        .label(format!("{}: {label}", part.name()))
        .h(28.0)
        .min_w(0.0)
        .max_w(288.0)
        .px(8.0)
        .gap(6.0)
        .radius(7.0)
        .items_center()
        .border(1.0, look.line)
        .hover_fill(look.hover)
        .children(drawn)
        .child(
            text(label)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .min_w(0.0)
                .truncate(),
        )
        .children(away.then(|| text("Offline").font(TINY).color(look.muted)))
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(look.muted))
        .on_press(move |app: &mut App| {
            let open = { app.main() }.is_some_and(|main| main.choosing() == Some(part.choice()));
            close(app);
            if let Some(main) = app.main_mut().filter(|_| !open) {
                main.toggle_choice(part.choice());
            }
        })
}

fn menu(look: &Look, app: &App, main: &Main, page: Page, part: Part, all: Vec<Line>) -> El {
    let searched = all.len() > SHORT + 1;
    let shown = found(main, all);
    let lit = lit(main, &shown);
    let rows: Vec<El> = { shown.into_iter().enumerate() }
        .map(|(at, line)| {
            let drawn = option(look, app, part, &line);
            let drawn = if lit == Some(at) {
                drawn.fill(look.hover)
            } else {
                drawn
            };
            drawn.on_press(move |app: &mut App, tx: &mut Tx| {
                take(app, page, part, line.clone(), tx);
            })
        })
        .collect();
    let none = rows.is_empty().then(|| {
        let words = text("No matches found.").font(TINY).color(look.muted);
        col().key("none").px(8.0).py(6.0).child(words)
    });
    let key =
        move |app: &mut App, event: &KeyEvent, tx: &mut Tx| menu_key(app, page, part, event, tx);
    let field = searched.then(|| {
        TextInput::new(&main.settings.scope_query)
            .label(part.search())
            .placeholder(part.search())
            .width(None)
            .height(28.0)
            .text_style(SMALL)
            .leading_icon(&icons::SEARCH)
            .leading_icon_size(14.0)
            .on_edit(query)
            .on_change(|app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.settings.scope_lit = None;
                }
            })
            .build(&look.kit)
            .key(format!("{}-search", part.key()))
            .radius(7.0)
            .autofocus()
            .on_key_preview(key)
    });
    let list = col()
        .key(format!("{}-rows", part.key()))
        .role("listbox")
        .label(part.name())
        .max_h(320.0)
        .min_h(0.0)
        .gap(1.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .children(none);
    // Without a search the list itself has the keyboard.
    let list = if searched {
        list
    } else {
        list.focusable(true).autofocus().on_key(key)
    };
    col()
        .key(format!("{}-content", part.key()))
        .anchored_fit(
            format!("{}-trigger", part.key()),
            rune::Side::Bottom,
            rune::Align::Start,
            4.0,
        )
        .w(304.0)
        .padding(4.0)
        .gap(4.0)
        .radius(10.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .hit()
        .modal(true, close)
        .preserve_focus_on_press(true)
        .children(field)
        .child(list)
}

fn option(look: &Look, app: &App, part: Part, line: &Line) -> El {
    let faint = |color: rune::Color| {
        if line.disabled {
            color.alpha(0.5)
        } else {
            color
        }
    };
    let mut said = line.name.clone();
    for more in [line.detail.as_str(), if line.away { "Offline" } else { "" }] {
        if !more.is_empty() {
            said = format!("{said}, {more}");
        }
    }
    let detail = (!line.detail.is_empty()).then(|| {
        text(line.detail.clone())
            .font(TINY)
            .color(faint(look.muted))
            .truncate()
    });
    row()
        .key(format!("{}-option-{}", part.key(), line.id))
        .role("option")
        .label(said)
        .disabled(line.disabled)
        .a11y_selected(line.chosen)
        .preserve_focus_on_press(true)
        .min_h(30.0)
        .px(8.0)
        .py(4.0)
        .gap(8.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .children(sign(look, app, &line.sign))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(line.name.clone())
                        .font(SMALL)
                        .color(faint(look.text))
                        .truncate(),
                )
                .children(detail),
        )
        .children({ line.away }.then(|| text("Offline").font(TINY).color(look.muted)))
        .children({ line.chosen }.then(|| icon(&icons::CHECK, 14.0).color(look.text)))
}

/// Whether the settings are for less than all projects on all machines.
fn narrowed(app: &App, main: &Main) -> bool {
    main.everywhere.alone && app.machines.known.len() > 1
        || subject(app, main).settings_scope().is_some()
}

/// The sentence over `page`; none where there is nothing to choose. Over the list of pages it
/// stands when something is chosen, and over what a search found (`found`).
pub(crate) fn sentence(
    look: &Look,
    app: &App,
    main: &Main,
    page: Page,
    found: bool,
    layer: &mut Vec<El>,
) -> Option<El> {
    if page == Page::Home && !found && !narrowed(app, main) {
        return None;
    }
    let shared = SHARED.contains(&page);
    let machines = (shared || ONE_MACHINE.contains(&page)) && app.machines.known.len() > 1;
    let projects = SCOPED_PAGES.contains(&page);
    if !machines && !projects {
        return None;
    }
    let everywhere = shared && !main.everywhere.alone;
    let checkouts = projects && !app.settings_checkouts().is_empty();
    let word = |words: &'static str| text(words).font(SMALL).color(look.muted);
    let mut said = Vec::new();
    let mut group = |key: &str, words: &'static str, menu: El| {
        said.push(
            row()
                .key(key.to_owned())
                .min_w(0.0)
                .gap(6.0)
                .items_center()
                .child(word(words))
                .child(menu),
        );
    };
    if projects {
        let menu = part(look, app, main, page, Part::Project, layer);
        group("for", "Applying settings for", menu);
    }
    if machines {
        let words = match (projects, everywhere) {
            (true, true) => "across",
            (true, false) => "on",
            (false, true) => "Applying settings across",
            (false, false) => "Applying settings on",
        };
        let menu = part(look, app, main, page, Part::Machine, layer);
        group("on", words, menu);
    }
    if checkouts {
        group(
            "in",
            "in",
            part(look, app, main, page, Part::Checkout, layer),
        );
    }
    Some(
        row()
            .key("settings-for")
            .role("group")
            .label("Who the settings are for")
            .w_full()
            .px(16.0)
            .gap(6.0)
            .items_center()
            .flex_wrap()
            .children(said),
    )
}

/// What stands on a page about one machine that is away: nothing can be changed there now
/// (`SettingsScopeBoundary`).
pub(crate) fn away(look: &Look, app: &App, main: &Main, page: Page) -> Option<El> {
    let one = ONE_MACHINE.contains(&page) && !SHARED.contains(&page);
    let one = one || SHARED.contains(&page) && main.everywhere.alone;
    if page == Page::Home || !one || app.machines.known.len() < 2 {
        return None;
    }
    let id = main.settings_about().or(app.machines.current.as_deref())?;
    // What is being written stays in sight until the machine is back.
    let about = subject(app, main);
    let writes = about.writing_in_settings() || about.has_typed_settings();
    if !app.is_away(id) || writes || about.has_typed_voice() {
        return None;
    }
    let machine = app
        .machines
        .known
        .iter()
        .find(|one| one.environment_id == id)?;
    Some(
        text(format!(
            "Reconnect {} to change its settings.",
            machine.label
        ))
        .key("settings-machine-away")
        .role("status")
        .font(SMALL)
        .color(look.muted)
        .px(16.0)
        .wrap(),
    )
}

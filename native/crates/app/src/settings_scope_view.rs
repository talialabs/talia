//! For whom a page of the settings is, as a sentence over it: "Applying settings for [project] on
//! [machine] in [checkout]" (`SettingsScopeSentence.tsx`). Each part is a menu, with a search where
//! it is long. What is chosen stays on the next pages (`app/settings_scope.rs`). The pages that are
//! not of one machine are about "All environments" until one is picked: what is changed there is
//! changed on every connected server (`app/everywhere.rs`).

use rune::{Align, El, Icon, Side, Tx, icon, row, text};
use talia_native_client::find::lists;
use talia_native_parts::menu::{self as parts_menu, Row};
use talia_native_parts::popover::At;
use talia_native_parts::searched::{Choice, Fits, Search, Searched, option_key};
use talia_native_parts::values::MENU_PAD;

use crate::app::everywhere::SHARED;
use crate::app::preferences::SCOPED_PAGES;
use crate::app::settings::{Choice as Open, Page};
use crate::app::settings_machine::ONE_MACHINE;
use crate::app::settings_scope::Of;
use crate::app::{App, Main, Screen, pins};
use crate::floats::scrim;
use crate::glance_view;
use crate::icons;
use crate::left::{Left, Opener};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY};
use crate::project_setup_view::icon as project_icon;

/// The id of "All environments", which no server has.
const ALL: &str = "all";
/// A menu with more lines than this has a search.
const SHORT: usize = 6;
/// The width of a list with a search (`w-80`), of one without (`w-72` and the edge and the room of a
/// menu around it), and the most that this one takes of the window.
const WIDE: f32 = 320.0;
const FEW: f32 = 288.0 + 2.0 * (MENU_PAD + 1.0);
const HIGH: f32 = 320.0;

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

    fn button(self) -> &'static str {
        match self {
            Self::Project => "settings-scope-trigger",
            Self::Machine => "settings-machine-trigger",
            Self::Checkout => "settings-checkout-trigger",
        }
    }

    fn list(self) -> &'static str {
        match self {
            Self::Project => "settings-scope-content",
            Self::Machine => "settings-machine-content",
            Self::Checkout => "settings-checkout-content",
        }
    }

    fn beside(self) -> &'static str {
        match self {
            Self::Project => "settings-scope-scrim",
            Self::Machine => "settings-machine-scrim",
            Self::Checkout => "settings-checkout-scrim",
        }
    }

    fn choice(self) -> Open {
        match self {
            Self::Project => Open::Scope,
            Self::Machine => Open::Setting("settings-machine"),
            Self::Checkout => Open::Setting("settings-checkout"),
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

fn close(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.close_choice();
        main.settings.scope_search = Search::default();
    }
}

/// Closes it and gives the keyboard back to its button.
fn close_back(app: &mut App, part: Part, tx: &mut Tx) {
    close(app);
    let button = part.button();
    if tx.by_keys() {
        // The page of another machine has to be drawn first.
        tx.focus_when_shown(button, true);
    } else {
        tx.focus(button, false);
    }
}

fn take(app: &mut App, page: Page, goes: Goes) {
    match goes {
        Goes::Projects(of) => app.choose_settings_project(of),
        Goes::Checkout(of) => app.choose_settings_checkout(of, page),
        Goes::Everywhere => app.open_settings_everywhere(page),
        Goes::Machine(id) => app.open_settings_of(&id, page),
    }
}

/// What is typed over the open list.
fn search(app: &mut App) -> &mut Search {
    match &mut app.screen {
        Screen::Main(main) => &mut main.settings.scope_search,
        Screen::Pairing(_) => &mut app.no_list,
    }
}

fn sign(look: &Look, app: &App, sign: &Sign) -> Option<El> {
    match sign {
        Sign::None => None,
        Sign::Drawn(drawn) => Some(icon(drawn, 14.0).color(look.muted)),
        Sign::Project(of) => Some(project_icon::on(app, look, &of.server, &of.project, 14.0)),
    }
}

/// A part of the sentence: what is chosen, and its menu while that is open.
fn part(look: &Look, app: &App, main: &Main, page: Page, part: Part, layer: &mut Vec<El>) -> El {
    let all = lines(app, main, page, part);
    let open = main.choosing() == Some(part.choice());
    let searched = all.len() > SHORT + 1;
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
        layer.extend(menu(look, app, main, page, part, all));
    }
    let toggle = move |app: &mut App, _: &mut Tx| {
        let open = { app.main() }.is_some_and(|main| main.choosing() == Some(part.choice()));
        close(app);
        if let Some(main) = app.main_mut().filter(|_| !open) {
            main.toggle_choice(part.choice());
        }
    };
    let button = row()
        .key(part.button())
        .role("combobox")
        .focusable(true)
        .press_on_return()
        .label(format!("{}: {label}", part.name()));
    let button = if searched {
        button.expanded(open).on_press(toggle)
    } else {
        button.opens_menu(open, part.list(), toggle, close)
    };
    button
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
}

/// The list of a part: a menu, or where it is long one with a search.
fn menu(look: &Look, app: &App, main: &Main, page: Page, part: Part, all: Vec<Line>) -> [El; 2] {
    if all.len() > SHORT + 1 {
        let choices = { all.iter() }
            .map(|line| {
                // As in the web app its id finds it too.
                Choice::new(line.id.clone(), option(look, app, line)).also(line.id.clone())
            })
            .collect();
        let [beside, list] = Searched::new(part.key(), part.name(), choices, search)
            .hint(part.search())
            .fits(Fits {
                words: lists::name,
                typed: lists::in_name,
                apart: false,
            })
            .wide(WIDE)
            .on_close(move |app: &mut App, tx| close_back(app, part, tx))
            .on_take(move |app, id, _| {
                let Some(main) = app.main() else { return };
                let line = { lines(app, main, page, part).into_iter() }.find(|one| one.id == id);
                if let Some(line) = line {
                    take(app, page, line.goes);
                }
            })
            .build(look.paint(), &main.settings.scope_search, part.button());
        return [beside, list.closes_when_left(close)];
    }
    let rows = all.into_iter().map(|line| {
        let row = option(look, app, &line).build(look.paint());
        let row = row.key(option_key(part.key(), &line.id));
        if line.disabled {
            return row;
        }
        row.on_press(move |app: &mut App, tx: &mut Tx| {
            close_back(app, part, tx);
            take(app, page, line.goes.clone());
        })
        // After it: what takes a press is a button by itself.
        .role("menuitemradio")
    });
    let under = At {
        anchor: part.button().into(),
        side: Side::Bottom,
        align: Align::Start,
    };
    let list = parts_menu::menu::<App>(look.paint(), under, HIGH, rows)
        .key(part.list())
        .label(part.name())
        .w(FEW)
        .closes_to(close, Opener::window(part.button()));
    [scrim(part.beside(), part.button(), close), list]
}

fn option(look: &Look, app: &App, line: &Line) -> Row {
    let row = Row::choice(line.name.clone(), line.chosen).ticked();
    let row = match sign(look, app, &line.sign) {
        Some(sign) => row.before(sign),
        None => row,
    };
    let row = match line.detail.as_str() {
        "" => row,
        // A path is as long as it likes.
        detail => row.second(detail).cut(),
    };
    let row = if line.away {
        row.detail("Offline")
    } else {
        row
    };
    if line.disabled {
        row.off("This environment has not been connected yet")
    } else {
        row
    }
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
        .wrap(),
    )
}

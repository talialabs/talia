//! Setting up a project, the settings page "Projects": the list of projects, and one project's
//! page with its name and what it sets instead of the server's settings.

mod account;
mod actions;
mod checkouts;
mod files;
pub(crate) mod icon;
mod lucide;
mod picker;
mod places;
mod same_actions;

use rune::{El, Tx, col, icon, row, text};
use rune_kit::{SelectOption, TextInput};
use serde_json::{Value, json};
use talia_native_client::catalog::{self, Catalog, MODES, chosen};
use talia_native_client::project_setup::icon::{self as icons_of, Chosen};
use talia_native_client::project_setup::{self as rules, Defaults};
use talia_native_client::settings;
use talia_native_client::wire::{self, ModelSelection};
use talia_native_parts::button::{Button, Size, Variant};

use crate::app::project_copies::{Copied, is_outside};
use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::choose::access_sign;
use crate::first_run_view;
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::preferences_view::{around, differs, listed, switch_of, with_machines};
use crate::settings_page::{
    Pick, card, heading, model_id, model_sign, models, of_account, pick, picked, reset,
    setting_noted, switch,
};
use crate::sign_in_view::button;
use crate::threads_page::mode_about;

pub(crate) fn page(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let loaded = main.server_config().loaded();
    if let Some((open, project)) = main.project_page().filter(|_| loaded) {
        return detail(look, app, main, layer, open, project);
    }
    let list = if loaded {
        chooser(look, app, main)
    } else {
        text("Loading…").font(SMALL).color(look.muted)
    };
    // Under the list, the way back to the welcome, at its projects.
    let import = first_run_view::import_entry(app, look);
    col()
        .gap(12.0)
        .child(col().key("projects-list").child(list))
        .child(col().key("projects-import").child(import))
}

/// Words in the middle of the page, over the list.
fn intro(look: &Look, title: &str, about: &str, controls: Vec<El>) -> El {
    col()
        .w_full()
        .py(20.0)
        .gap(8.0)
        .items_center()
        .child(icon(&icons::FOLDER, 24.0).color(look.muted))
        .child(text(title.to_owned()).font(TITLE).color(look.text))
        .child(
            text(about.to_owned())
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
        .child(row().key("intro-buttons").gap(8.0).children(controls))
}

/// The projects of every paired server, by name, each with its machine and its folder.
fn chooser(look: &Look, app: &App, main: &Main) -> El {
    let several = app.several_servers();
    let mut listed = Vec::new();
    for (server, screen) in app.every_screen(main) {
        let projects = screen.view.shell.projects.iter();
        let here = server == app.shown_server();
        let label = several.then(|| app.machine_name(server, screen));
        let found = rules::listed(projects.map(|one| &**one)).into_iter();
        listed.extend(found.map(|one| (server, screen, here, label.clone(), one)));
    }
    // Of one name the shown machine's is first.
    listed.sort_by_cached_key(|(.., one)| (one.title.to_lowercase(), one.title.clone()));
    let add = |variant| {
        button(
            look,
            "projects-add",
            "Add project",
            variant,
            false,
            |main| {
                main.close_settings();
                main.ask_add_project();
            },
        )
    };
    if listed.is_empty() {
        let mut controls = vec![add(Variant::Secondary)];
        if main.scratch_root().is_some() {
            controls.push(button(
                look,
                "projects-scratch",
                "Chat without a project",
                Variant::Ghost,
                false,
                Main::chat_without_project,
            ));
        }
        return intro(
            look,
            "No projects yet",
            "A project is a folder talia works in. Add one to set its name and what new threads \
             in it start with.",
            controls,
        );
    }
    let rows = listed
        .into_iter()
        .map(|(server, screen, here, label, one)| {
            let project = one.project.clone();
            // Two servers may have a project of one id.
            let (key, spoken) = match &label {
                Some(label) if !here => (
                    format!("open-project-{server}:{}", one.project),
                    format!("Open {} settings on {label}", one.title),
                ),
                _ => (
                    format!("open-project-{}", one.project),
                    format!("Open {} settings", one.title),
                ),
            };
            let server = server.to_owned();
            let archived = one.archived.then(|| "Archived".to_owned());
            let place = [archived, label, Some(one.path)].into_iter().flatten();
            let place = place.collect::<Vec<_>>().join(" · ");
            row()
                .key(key)
                .role("button")
                .focusable(true)
                .label(spoken)
                .help(place.clone())
                .h(36.0)
                .px(12.0)
                .gap(9.0)
                .items_center()
                .hover_fill(look.hover)
                .child(icon::of(look, screen, &one.project, 16.0))
                .child(
                    text(one.title)
                        .font(SMALL_MEDIUM)
                        .color(look.text)
                        .truncate(),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(64.0)
                        .child(text(place).font(TINY).color(look.muted).truncate()),
                )
                .child(icon(&icons::CHEVRON, 12.0).color(look.faint))
                .on_press(move |app: &mut App| app.open_project_page_on(&server, &project))
        });
    col()
        .key("projects-chooser")
        .gap(12.0)
        .child(intro(
            look,
            "Choose a project",
            "Choose a project to manage its name and what new threads in it start with.",
            vec![add(Variant::Secondary)],
        ))
        .child(heading(look, "Your projects"))
        .child(card(look, rows.collect()))
}

fn detail(
    look: &Look,
    app: &App,
    main: &Main,
    layer: &mut Vec<El>,
    open: &crate::app::project_setup::Open,
    project: &wire::Project,
) -> El {
    let id = project.id.clone();
    let back = row().key("projects-back-row").child(
        Button::new("All projects")
            .variant(Variant::GhostMuted)
            .size(Size::Compact)
            .icon(&icons::CHEVRON_LEFT)
            .icon_size(12.0)
            .build(look.paint())
            .key("projects-back")
            .on_press(App::leave_project_page_on),
    );
    // The folder without a project has no folders or commands of its own.
    // Each part by its key: the commands come later than the page.
    let part = |key: &'static str, rows: Vec<El>| {
        (!rows.is_empty()).then(|| col().key(key).gap(10.0).children(rows))
    };
    let actions = actions::section(look, main, &id);
    let mut below = vec![around(look, main, "project-actions", actions)];
    if !main.is_scratch(project) {
        let folders = places::repositories(look, main, project);
        below.extend(
            part("project-repositories", folders)
                .map(|rows| around(look, main, "project-repositories", rows)),
        );
        below.extend(part("project-worktree", places::worktree(look, main)));
    }
    below.extend(part("project-machines", places::elsewhere(look, project)));
    let checkouts = checkouts::section(look, app, main, layer, project);
    below.extend(part("project-checkouts", checkouts));
    below.extend(part("project-danger", places::danger(look, main, project)));
    let mut first = vec![
        name_row(look, app, main, open, project),
        icon_row(look, app, main, project),
    ];
    if main.organizes_projects() {
        first.extend(organize_rows(look, app, main, project));
    }
    col()
        .key(format!("project-{id}"))
        .gap(10.0)
        .child(back)
        .child(heading(look, "Project"))
        .child(card(look, first))
        .child(heading(look, "Defaults"))
        .children(also_changed(look, main))
        .child(defaults(look, main, layer, &id))
        .children(below)
}

/// The project is on other servers too, whose defaults change with these.
fn also_changed(look: &Look, main: &Main) -> Option<El> {
    let (others, away) = (main.settings_go_to(), main.settings_miss());
    (!others.is_empty() || !away.is_empty()).then(|| {
        let mut said = Vec::new();
        if !others.is_empty() {
            said.push(format!("Also changed on {}.", listed(others)));
            if main.access_leaves_out() {
                said.push("Permissions go only where their row says.".to_owned());
            }
        }
        if !away.is_empty() {
            said.push(format!("Not connected, so left out: {}.", listed(away)));
        }
        text(said.join(" "))
            .key("also-changed")
            .font(SMALL)
            .color(look.muted)
            .wrap()
    })
}

fn title_lens(app: &mut App) -> &mut rune::TextEdit {
    app.field(Main::project_title_mut)
}

/// The machines of these copies, each once and without the shown one.
fn others(app: &App, copies: &[Copied]) -> Vec<String> {
    let shown = app.shown_server();
    let mut names: Vec<String> = Vec::new();
    for one in copies.iter().filter(|one| one.server != shown) {
        if !names.contains(&one.machine) {
            names.push(one.machine.clone());
        }
    }
    names
}

/// The machines of these copies that are not connected, each once.
fn away_of(copies: &[Copied]) -> Vec<String> {
    let mut away: Vec<String> = Vec::new();
    for one in copies.iter().filter(|one| one.away) {
        if !away.contains(&one.machine) {
            away.push(one.machine.clone());
        }
    }
    away
}

/// `about`, and where else a change of the row goes, or which machines keep it from being made.
fn also_on(about: &str, app: &App, copies: &[Copied]) -> String {
    let there = others(app, copies);
    if there.is_empty() {
        return about.to_owned();
    }
    let away = away_of(copies);
    let there = listed(&there);
    match &away[..] {
        [] => format!("{about} Also changed on {there}."),
        [one] => format!(
            "{about} Also changed on {there}. {one} is not connected; until it is, this cannot be \
             changed."
        ),
        _ => format!(
            "{about} Also changed on {there}. {} are not connected; until they are, this cannot be \
             changed.",
            listed(&away)
        ),
    }
}

/// A line under a row's words.
fn line(look: &Look, key: &'static str, words: String) -> El {
    let words = text(words).font(TINY).color(look.muted).wrap_anywhere();
    col().key(key).child(words)
}

/// That the written name was not taken, and what the project is called on other machines, with the
/// button that gives them this one's name.
fn name_note(look: &Look, app: &App, main: &Main, copies: &[Copied], title: &str) -> Option<El> {
    let unsaved = main.unsaved_title();
    let unsaved = unsaved.map(|name| {
        let said = format!("“{name}” is not saved. The name is still “{title}”.");
        line(look, "name-unsaved", said)
    });
    let shown = app.shown_server();
    let named: Vec<String> = { copies.iter() }
        .filter(|one| one.server != shown && one.title != title)
        .map(|one| format!("“{}” on {}", one.title, one.machine))
        .collect();
    // Between the answers of two machines they differ for a moment.
    let screens = copies
        .iter()
        .filter_map(|one| app.server_screen(&one.server));
    let saving = main.naming_project() || { screens }.any(Main::naming_project);
    let differs = (!named.is_empty() && !saving).then(|| {
        let said = format!("Called {}.", listed(&named));
        row()
            .key("name-differs")
            .gap(6.0)
            .items_center()
            .flex_wrap()
            .child(line(look, "name-elsewhere", said))
            .child(button(
                look,
                "name-everywhere",
                "Use this name everywhere",
                Variant::Ghost,
                false,
                Main::use_title_everywhere,
            ))
    });
    (unsaved.is_some() || differs.is_some()).then(|| {
        col()
            .key("name-note")
            .gap(3.0)
            .children(unsaved)
            .children(differs)
    })
}

fn name_row(
    look: &Look,
    app: &App,
    main: &Main,
    open: &crate::app::project_setup::Open,
    project: &wire::Project,
) -> El {
    let field = TextInput::new(&open.name)
        .label("Project name")
        .width(Some(200.0))
        .height(30.0)
        .text_style(SMALL)
        .on_edit(title_lens)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_project_title();
            }
        })
        .on_blur(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_project_title();
            }
        })
        .build(&look.kit)
        .key("project-name");
    let scratch = main.is_scratch(project) && project.title != rules::NO_PROJECT;
    let back = scratch.then(|| {
        reset(
            look,
            "reset-project-name",
            "Reset project name to default",
            Main::reset_scratch_title,
        )
    });
    let copies = app.named_with(main, &project.id);
    let about = "Shared name for this project in the sidebar and thread lists.";
    setting_noted(
        look,
        "Name",
        &also_on(about, app, &copies),
        name_note(look, app, main, &copies, &project.title),
        back,
        vec![field],
    )
}

/// Which machines have another icon than `shown`, or that it was not chosen on all, with the button
/// that gives it to each, if it can be used there.
fn icon_note(look: &Look, shown: &IconChoice, copies: &[Copied], busy: bool) -> Option<El> {
    let same = |one: &Copied| (&one.picture, &one.icon) == (&shown.0, &shown.1);
    let automatic = |one: &Copied| one.picture.is_none() && one.icon.is_none();
    let machines = |which: &dyn Fn(&Copied) -> bool| -> Vec<String> {
        let which = copies.iter().filter(|one| which(one));
        which.map(|one| one.machine.clone()).collect()
    };
    let other = machines(&|one| !same(one) && !automatic(one));
    let here_only = shown.0.as_deref().is_some_and(is_outside);
    let said = if !other.is_empty() {
        format!("Another icon on {}.", listed(&other))
    } else if here_only || copies.iter().all(&same) {
        return None;
    } else {
        // The others are drawn with it, but do not have it themselves.
        format!("Chosen on {} only.", listed(&machines(&same)))
    };
    // Between the answers of two machines they differ for a moment.
    (!busy).then(|| {
        let everywhere = (!here_only).then(|| {
            button(
                look,
                "icon-everywhere",
                "Use this icon everywhere",
                Variant::Ghost,
                false,
                Main::use_icon_everywhere,
            )
        });
        row()
            .key("icon-differs")
            .gap(6.0)
            .items_center()
            .flex_wrap()
            .child(line(look, "icon-elsewhere", said))
            .children(everywhere)
    })
}

/// What was chosen as the icon that is shown (`Main::icon_choice`).
type IconChoice = (Option<String>, Option<Value>);

/// What was chosen, in words; the chosen file, or `Automatic`.
fn icon_words((picture, icon): &IconChoice) -> String {
    match icon.as_ref().and_then(Chosen::read) {
        Some(Chosen::Lucide { name, .. }) => name,
        Some(Chosen::Monogram { text, .. }) => text,
        Some(Chosen::Emoji(emoji)) => emoji,
        None => picture.clone().unwrap_or_else(|| "Automatic".to_owned()),
    }
}

fn icon_row(look: &Look, app: &App, main: &Main, project: &wire::Project) -> El {
    let chosen = project.project_icon.as_ref().and_then(Chosen::read);
    let unchosen = icons_of::unchosen(main.is_scratch(project));
    let copies = app.named_with(main, &project.id);
    let own = project.favicon_path.is_some() || chosen != unchosen;
    let there = |one: &Copied| one.picture.is_some() || one.icon.is_some();
    let changed = own || copies.iter().skip(1).any(there);
    let mut screens = { copies.iter() }.filter_map(|one| app.server_screen(&one.server));
    let busy = main.giving_icon() || screens.any(Main::giving_icon);
    let back = (changed && !busy).then(|| {
        reset(
            look,
            "reset-project-icon",
            "Reset project icon to default",
            Main::reset_icon,
        )
    });
    let press = |key: &str, words: &str, label: &str, then: fn(&mut Main)| {
        button(look, key, words, Variant::Secondary, busy, then).label(label.to_owned())
    };
    let shown = main.icon_choice(project);
    let words = icon_words(&shown);
    let about = if others(app, &copies).is_empty() {
        words
    } else {
        let about = also_on(&format!("{words}."), app, &copies);
        match shown.0.as_deref().map(is_outside) {
            Some(true) => {
                let mut having = copies.iter().filter(|one| one.picture == shown.0);
                let own = &having.next().unwrap_or(&copies[0]).machine;
                let there = listed(&others(app, &copies));
                let about = format!(
                    "{}. This picture is on {own} only. An icon chosen instead also goes to \
                     {there}.",
                    icon_words(&shown)
                );
                match &away_of(&copies)[..] {
                    [] => about,
                    away => format!(
                        "{about} Not connected: {}. Meanwhile only a picture from outside the \
                         project can be chosen.",
                        listed(away)
                    ),
                }
            }
            Some(false) => {
                format!("{about} The newest file among their folders is shown.")
            }
            None => about,
        }
    };
    setting_noted(
        look,
        "Project icon",
        &about,
        icon_note(look, &shown, &copies, busy),
        back,
        vec![
            col()
                .key("icon-preview")
                .child(icon::of(look, main, &project.id, 28.0)),
            press(
                "choose-icon",
                "Choose",
                "Choose a project icon",
                Main::open_icon_picker,
            ),
            press(
                "upload-icon",
                "Upload",
                "Choose a project icon file",
                Main::open_icon_files,
            ),
        ],
    )
}

/// The Pin switch and the Archive button (`organize`).
fn organize_rows(look: &Look, app: &App, main: &Main, project: &wire::Project) -> [El; 2] {
    let copies = app.pinned_with(main, &project.id);
    let there = |one: &Copied| app.server_screen(&one.server);
    let busy = main.organizing_project() || { copies.iter() }
        .any(|one| there(one).is_some_and(Main::organizing_project));
    // Pinned on one machine it stands first in the lists, as if it were on all.
    let id = project.id.clone();
    let pinned = project.pinned || copies.iter().any(|one| one.pinned);
    let pin = switch(look, pinned)
        .key("pin-project")
        .label("Pin project")
        .help("Pin");
    let pin = if busy {
        pin.aria_disabled(true).opacity(0.5)
    } else {
        pin.on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.pin_project(&id, !pinned);
            }
        })
    };
    let pin_about = "Pinned projects come first in project pickers.";
    // Not while they are being told.
    let holds = |server: &str| { copies.iter() }.any(|one| one.server == server && one.pinned);
    let mixed = pinned && !busy && !copies.iter().all(|one| holds(&one.server));
    let note = mixed.then(|| {
        let mut on: Vec<String> = Vec::new();
        for one in copies.iter().filter(|one| one.pinned) {
            if !on.contains(&one.machine) {
                on.push(one.machine.clone());
            }
        }
        line(
            look,
            "pin-differs",
            format!("Pinned on {} only.", listed(&on)),
        )
    });
    [
        setting_noted(
            look,
            "Pin",
            &also_on(pin_about, app, &copies),
            note,
            None,
            vec![pin],
        ),
        archive_row(look, app, main, project, &copies, busy),
    ]
}

/// Archived is what is archived everywhere: while one copy is not, the lists show the project.
fn archive_row(
    look: &Look,
    app: &App,
    main: &Main,
    project: &wire::Project,
    copies: &[Copied],
    busy: bool,
) -> El {
    let archived = project.archived && copies.iter().all(|one| one.archived);
    let some = project.archived || copies.iter().any(|one| one.archived);
    let told = copies
        .iter()
        .map(|one| (one.server.clone(), one.project.clone()));
    let told: Vec<(String, String)> = told.collect();
    let press = |key: &'static str, on: bool| {
        let (id, told) = (project.id.clone(), told.clone());
        Button::new(if on { "Archive" } else { "Unarchive" })
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .disabled(busy)
            .build(look.paint())
            .on_press(move |app: &mut App, _: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.archive_project(&id, on, told.clone());
                }
            })
            .key(key)
    };
    // Where they do not agree either can be wanted.
    let back = (some && !archived).then(|| press("unarchive-project", false));
    let about = if archived {
        "Hidden from project pickers. Threads and files are kept."
    } else {
        "Hides the project from project pickers. Threads and files are kept."
    };
    let mut about = also_on(about, app, copies);
    // The lists show these as one project with it, which is hidden as one.
    let named = app.named_with(main, &project.id);
    let is_named = |one: &Copied| {
        let mut named = named.iter();
        named.any(|other| other.server == one.server && other.project == one.project)
    };
    // Two clones often have the same name.
    let whole = |one: &Copied| format!("“{}” ({}) on {}", one.title, one.folder, one.machine);
    let along: Vec<String> = { copies.iter() }
        .filter(|one| !is_named(one))
        .map(whole)
        .collect();
    if !along.is_empty() {
        about = format!("{about} Goes along: {}.", listed(&along));
    }
    let note = (some && !archived && !busy).then(|| {
        let put_away = || copies.iter().filter(|one| one.archived);
        let alone = |one: &Copied| {
            let same = copies.iter().filter(|other| other.server == one.server);
            same.count() == 1
        };
        let said = if put_away().all(alone) {
            let on: Vec<String> = put_away().map(|one| one.machine.clone()).collect();
            format!("Archived on {} only.", listed(&on))
        } else {
            let these: Vec<String> = put_away().map(whole).collect();
            format!("Archived: {}. The rest is not.", listed(&these))
        };
        line(look, "archive-differs", said)
    });
    let buttons = back
        .into_iter()
        .chain([press("archive-project", !archived)]);
    setting_noted(look, "Archive", &about, note, None, buttons.collect())
}

/// The dialogs over the settings page.
pub(crate) fn dialogs(look: &Look, app: &App, main: &Main, window: (f32, f32)) -> Vec<El> {
    let picker = picker::dialog(look, main, window);
    let files = files::dialog(look, app, main, window);
    let folder = places::dialog(look, main, window);
    let actions = same_actions::dialog(look, app, main, window);
    let dialogs = picker.into_iter().chain(files).chain(folder);
    dialogs.chain(actions).collect()
}

/// The arrow of a row whose setting the project set itself.
fn inherited(look: &Look, main: &Main, project: &str, key: &'static str, name: &str) -> Option<El> {
    main.project_entry(project).contains_key(key).then(|| {
        let project = project.to_owned();
        reset(
            look,
            &format!("inherit-{key}"),
            &format!("Reset {name} to inherited value"),
            move |main| main.set_project(&project, key, None),
        )
    })
}

/// Says what keeps the provider of the saved model from running.
fn provider_note(main: &Main, model: &ModelSelection) -> Option<String> {
    let all = settings::providers(main.server_config());
    match all.iter().find(|one| one.instance == model.instance_id) {
        None => Some("This provider is not available on this environment.".to_owned()),
        Some(one) if !one.enabled => Some(format!("{} is turned off.", one.name)),
        Some(_) => None,
    }
}

/// One of the project's selects.
fn choose(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    (key, name): (&'static str, &'static str),
    (options, current, sign): (&[(&str, &str)], String, Option<El>),
    then: impl Fn(&mut Main, &str) + Clone + 'static,
) -> El {
    let options = options
        .iter()
        .map(|(value, words)| SelectOption::new(*value, *words))
        .collect();
    pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting(key),
            key,
            name,
            options,
            current: Some(current),
            words: None,
            sign,
        },
        then,
    )
}

/// A switch of the project's.
fn toggle(
    look: &Look,
    main: &Main,
    project: &str,
    (key, name, label): (&'static str, &'static str, &'static str),
    on: bool,
) -> El {
    let project = project.to_owned();
    let (switch, on) = switch_of(look, main, key, on);
    switch
        .key(key)
        .label(label)
        .help(name)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_project(&project, key, Some(json!(!on)));
            }
        })
}

fn model_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    catalog: &Catalog,
    project: &str,
    values: &Defaults,
) -> El {
    let mut controls = Vec::new();
    let note = values
        .model
        .as_ref()
        .and_then(|model| provider_note(main, model));
    if let Some(selection) = &values.model {
        let current = selection.clone();
        let id = project.to_owned();
        let model = pick(
            look,
            main,
            layer,
            Pick {
                choice: Choice::Setting("project-model"),
                key: "project-model",
                name: "Default model",
                options: models(main, catalog),
                current: Some(model_id(&selection.instance_id, &selection.model)),
                words: catalog.model(selection).map(|model| model.short.clone()),
                sign: Some(model_sign(look, main, &selection.instance_id)),
            },
            move |main, chosen| {
                if let Some(model) = picked(chosen, Some(&current)) {
                    main.set_project(&id, rules::MODEL, Some(rules::model_value(&model)));
                }
            },
        );
        controls.push(of_account(main, model, selection));
        if note.is_none() {
            controls.extend(effort(look, main, layer, catalog, project, selection));
        }
    } else {
        controls.push(text("No providers available").font(SMALL).color(look.muted));
    }
    let about = match note {
        Some(note) => format!("Model for new threads in this project. {note}"),
        None => "Model for new threads in this project.".to_owned(),
    };
    setting_noted(
        look,
        "Model",
        &about,
        differs(look, main, rules::MODEL),
        inherited(look, main, project, rules::MODEL, "default model"),
        controls,
    )
}

/// The model's effort, if it has one, as a select beside the model's.
fn effort(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    catalog: &Catalog,
    project: &str,
    selection: &ModelSelection,
) -> Option<El> {
    let model = catalog.model(selection)?;
    let one = model
        .traits
        .iter()
        .find(|one| one.id.to_lowercase().contains("effort"))?;
    let options = one
        .choices
        .iter()
        .enumerate()
        .filter(|(_, choice)| !choice.typed)
        .map(|(index, choice)| SelectOption::new(index.to_string(), choice.label.clone()))
        .collect();
    let current = chosen(selection, one)
        .and_then(|set| one.choices.iter().position(|one| one == set))
        .map(|index| index.to_string());
    let (trait_id, choices) = (one.id.clone(), one.choices.clone());
    let (selection, project) = (selection.clone(), project.to_owned());
    Some(pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("project-effort"),
            key: "project-effort",
            name: "Effort",
            options,
            current,
            words: None,
            sign: None,
        },
        move |main, index| {
            let Some(value) = index.parse::<usize>().ok().and_then(|at| choices.get(at)) else {
                return;
            };
            let mut changed = selection.clone();
            catalog::set(&mut changed, &trait_id, value.value.clone());
            main.set_project(&project, rules::MODEL, Some(rules::model_value(&changed)));
        },
    ))
}

/// What new threads of the project start with, in the web app's order.
fn defaults(look: &Look, main: &Main, layer: &mut Vec<El>, project: &str) -> El {
    let values = main.project_defaults(project);
    let catalog = main.server_config().catalog();
    let row_of = |key: &'static str, name: &str| inherited(look, main, project, key, name);
    let set = |key: &'static str| {
        let project = project.to_owned();
        move |main: &mut Main, value: &str| {
            main.set_project(&project, key, Some(json!(value)));
        }
    };

    let model = model_row(look, main, layer, &catalog, project, &values);

    let workspace_sign = if values.workspace == "worktree" {
        &icons::BRANCH
    } else {
        &icons::FOLDER
    };
    let workspace = choose(
        look,
        main,
        layer,
        ("project-workspace", "Default workspace"),
        (
            &[("local", "Current checkout"), ("worktree", "New worktree")],
            values.workspace.clone(),
            Some(icon(workspace_sign, 14.0).color(look.muted)),
        ),
        set(rules::WORKSPACE),
    );

    let modes = MODES
        .iter()
        .map(|(mode, words)| SelectOption::new(*mode, *words).detail(mode_about(mode)))
        .collect();
    let permissions = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("project-access"),
            key: "project-access",
            name: "Default permissions",
            options: modes,
            sign: Some(icon(access_sign(&values.access), 14.0).color(look.muted)),
            current: Some(values.access.clone()),
            words: None,
        },
        set(rules::ACCESS),
    );

    let merge = {
        let project = project.to_owned();
        choose(
            look,
            main,
            layer,
            ("project-merge", "Default pull request merge method"),
            (
                &rules::MERGE_METHODS,
                values.merge_method.clone(),
                Some(icon(&icons::PULL_REQUEST, 14.0).color(look.muted)),
            ),
            move |main, value| {
                let value = if value == "last" {
                    Value::Null
                } else {
                    json!(value)
                };
                main.set_project(&project, rules::MERGE_METHOD, Some(value));
            },
        )
    };
    let submodules = choose(
        look,
        main,
        layer,
        ("project-submodules", "Worktree submodules"),
        (
            &rules::SUBMODULE_MODES,
            values.submodules.clone(),
            Some(icon(&icons::BRANCH, 14.0).color(look.muted)),
        ),
        set(rules::SUBMODULES),
    );

    let mut rows = vec![
        model,
        setting_noted(
            look,
            "Workspace",
            "Where new threads in this project start.",
            differs(look, main, rules::WORKSPACE),
            row_of(rules::WORKSPACE, "default workspace"),
            vec![workspace],
        ),
        setting_noted(
            look,
            "Permissions",
            "Permissions for new threads in this project.",
            with_machines(look, main, differs(look, main, rules::ACCESS)),
            row_of(rules::ACCESS, "default permissions"),
            vec![permissions],
        ),
    ];
    rows.extend(account::account(look, main, layer, project));
    // Each keyed, the first by `around`: the account row above comes and goes.
    rows.extend([
        around(
            look,
            main,
            "automatic-pull",
            setting_noted(
                look,
                "Automatically pull",
                "Keep this project's default branch current when the checkout is clean.",
                differs(look, main, rules::AUTO_PULL),
                row_of(rules::AUTO_PULL, "automatic pull"),
                vec![toggle(
                    look,
                    main,
                    project,
                    (
                        rules::AUTO_PULL,
                        "Automatically pull",
                        "Default automatic pull",
                    ),
                    values.auto_pull,
                )],
            ),
        ),
        setting_noted(
            look,
            "Agent browser access",
            "Allow agents in this project to use the shared browser.",
            differs(look, main, rules::BROWSER),
            row_of(rules::BROWSER, "browser access"),
            vec![toggle(
                look,
                main,
                project,
                (
                    rules::BROWSER,
                    "Agent browser access",
                    "Agent browser access",
                ),
                values.browser,
            )],
        )
        .key("default-browser"),
        setting_noted(
            look,
            "Default merge method",
            "Pull requests in this project start with this method.",
            differs(look, main, rules::MERGE_METHOD),
            row_of(rules::MERGE_METHOD, "default merge method"),
            vec![merge],
        )
        .key("default-merge"),
        setting_noted(
            look,
            "Submodules",
            "How new worktrees in this project populate git submodules.",
            differs(look, main, rules::SUBMODULES),
            row_of(rules::SUBMODULES, "worktree submodules"),
            vec![submodules],
        )
        .key("default-submodules"),
    ]);
    // Keyed: the line "Also changed on ..." comes and goes before the card, and the card's
    // controls must not move in the tree with it.
    card(look, rows).key("project-defaults")
}

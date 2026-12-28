//! Cleaning up and finding faults: what is drawn of the pages Worktrees and Maintenance. They hold
//! for every machine or the one picked in the head, and for all projects or one. In a
//! project, a setting that only all projects share says so instead of taking a change.

use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, icon, row, text};
use rune_kit::{SelectOption, TextArea, TextInput};
use talia_native_client::time::Millis;
use talia_native_client::tools;
use talia_native_client::upkeep::{self, Age, Entry, Flag, Keep, Mode, Naming};
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};

use crate::app::settings::{Choice, Page};
use crate::app::upkeep::{Cleaner, Field, age_key};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY, TITLE};
use crate::preferences_view::{differs, listed, marked, shared, source, switch_of, way_back};
use crate::prose::Prose as _;
use crate::settings_page::{Pick, card, heading, pick, setting, setting_noted, switch};
use crate::tools_view::managed;

mod background;
mod database;
mod diagnostics;
mod providers;

pub(crate) use providers::rows as providers_advanced;

/// Why an organization's policy keeps the settings of a row as they are, if it does.
fn policy(main: &Main, paths: &[&str]) -> Option<String> {
    let config = main.server_config().value();
    paths.iter().find_map(|path| tools::managed(config, path))
}

/// The same for a rule of the cleanup, which a lock on a project's rules covers too.
fn rule_policy(main: &Main, key: &str) -> Option<String> {
    // A project's rules are locked only by the lock on such rules.
    if main.settings_scope().is_some() {
        return policy(main, &["worktreeCleanup"]);
    }
    policy(main, &["worktreeCleanup", &format!("storageCleanup.{key}")])
}

/// The control of a setting that only all projects share, which a project's page does not change.
fn for_all(look: &Look, main: &Main, key: &str, controls: Vec<El>) -> Vec<El> {
    match shared(look, main, key) {
        Some(said) => vec![said],
        None => controls,
    }
}

/// The arrow of a setting a project can have its own value of.
fn project_back(
    look: &Look,
    main: &Main,
    id: &str,
    (key, label): (&'static str, &'static str),
    (changed, locked): (bool, bool),
    reset: impl Fn(&mut Main) + Clone + 'static,
) -> Option<El> {
    way_back(look, main, id, (key, label), changed, reset).filter(|_| !locked)
}

/// A control of a locked row: it takes no press and no typing, and says who decides.
fn locked(control: El, why: Option<&str>) -> El {
    match why {
        Some(_) => managed(control, why).read_only(true),
        None => control,
    }
}

pub(crate) fn worktrees(look: &Look, _app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let page = col().key("settings-worktrees").gap(16.0);
    if !main.server_config().loaded() {
        return page.child(note(look, "loading", "Loading settings…"));
    }
    let creation = section(
        look,
        "worktree-creation",
        "Creation",
        creation(look, main, layer),
    );
    let branches = section(
        look,
        "worktree-branches",
        "Branches",
        branches(look, main, layer),
    );
    page.child(creation)
        .child(branches)
        .child(rules(look, main, layer, "Cleanup"))
}

pub(crate) fn maintenance(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    let page = col().key("settings-maintenance").gap(16.0);
    if !main.server_config().loaded() {
        return page.child(note(look, "loading", "Loading settings…"));
    }
    let worktrees = rules(look, main, layer, "Worktrees");
    // Files, "Delete now" and the database are of the whole machine: a project's page has none of
    // them, as in the web app.
    let project = main.settings_scope().is_some();
    if project || !main.can_clean("storageCleanup") {
        let database = (!project).then(|| database::rows(look, app, main, layer));
        return page
            .child(worktrees)
            .children(database.flatten())
            .child(updates(look, main))
            .child(background::rows(look, main, layer))
            .child(to_diagnostics(look, main));
    }
    let artifacts = [Age::Artifacts, Age::Logs]
        .into_iter()
        .map(|age| age_row(look, main, layer, age))
        .collect();
    let cleaners = main.cleaners();
    let run = (!cleaners.is_empty()).then(|| run_section(look, main, &cleaners, app.now));
    if main.asking_cleanup() {
        layer.push(question(look, main, &cleaners));
    }
    page.child(worktrees)
        .child(section(
            look,
            "storage-artifacts",
            "Artifacts and logs",
            artifacts,
        ))
        .children(run)
        // Machines report their databases after the page is drawn, so what is offered of them is
        // last of its part and pushes nothing of it down.
        .children(database::rows(look, app, main, layer))
        .child(updates(look, main))
        .child(background::rows(look, main, layer))
        .child(to_diagnostics(look, main))
}

/// The two switches about updates; what there is to update is on About and in the sidebar.
fn updates(look: &Look, main: &Main) -> El {
    let settings = main.upkeep_settings();
    let checks = settings["enableProviderUpdateChecks"] != false;
    let goes_on = settings["continueThreadsAfterServerUpdate"] != false;
    let why = policy(main, &["enableProviderUpdateChecks"]);
    let back = (!checks && why.is_none() && main.settings_scope().is_none()).then(|| {
        back_to(
            look,
            "reset-provider-checks",
            "Reset provider update checks to default",
            |main| main.set_checks_providers(true),
        )
    });
    let (control, checks) = switch_of(look, main, "enableProviderUpdateChecks", checks);
    let control = control
        .key("provider-checks")
        .label("Check provider versions")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_checks_providers(!checks);
            }
        });
    let checking = setting_noted(
        look,
        "Provider update checks",
        "Check installed provider CLIs for newer available versions and fetch model catalog \
         updates. When off, new models may not appear.",
        differs(look, main, "enableProviderUpdateChecks"),
        back,
        for_all(
            look,
            main,
            "enableProviderUpdateChecks",
            vec![locked(control, why.as_deref())],
        ),
    );
    let why = policy(main, &["continueThreadsAfterServerUpdate"]);
    let back = project_back(
        look,
        main,
        "continue-threads",
        (
            "continueThreadsAfterServerUpdate",
            "Reset continue threads after restarts to default",
        ),
        (!goes_on, why.is_some()),
        |main| main.set_continues_threads(true),
    );
    let (control, goes_on) = switch_of(look, main, "continueThreadsAfterServerUpdate", goes_on);
    let control = control
        .key("continue-threads")
        .label("Continue threads after restarts")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_continues_threads(!goes_on);
            }
        });
    let going_on = setting_noted(
        look,
        "Continue threads after restarts",
        "Resume interrupted threads after an update, crash, or restart.",
        source(look, main, "continueThreadsAfterServerUpdate"),
        back,
        vec![locked(control, why.as_deref())],
    );
    section(
        look,
        "updates",
        "Updates",
        vec![
            marked(look, main, "provider-update-checks", checking),
            marked(look, main, "continue-threads-after-server-update", going_on),
        ],
    )
}

fn to_diagnostics(look: &Look, main: &Main) -> El {
    let button = Button::new("View diagnostics")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.open_settings(Page::Diagnostics);
            }
        })
        .key("view-diagnostics");
    let row = setting(
        look,
        "Diagnostics",
        "Inspect processes, resource use, and logs on this environment.",
        None,
        vec![button],
    );
    section(
        look,
        "diagnostics-section",
        "Diagnostics",
        vec![marked(look, main, "diagnostics", row)],
    )
}

pub(crate) fn diagnostics(look: &Look, app: &App, main: &Main, layer: &mut Vec<El>) -> El {
    diagnostics::page(look, app, main, layer)
}

/// The rows of "Creation": where, from what, and in a fold the submodules.
fn creation(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    let settings = main.upkeep_settings();
    let mut rows = Vec::new();
    if main.can_clean("worktreesDirectory") {
        rows.push(location(look, main));
    }
    let remote = settings["newWorktreesStartFromOrigin"] != false;
    let why = policy(main, &["newWorktreesStartFromOrigin"]);
    let reset = project_back(
        look,
        main,
        "start-from-remote",
        (
            "newWorktreesStartFromOrigin",
            "Reset new worktrees start from remote to default",
        ),
        (!remote, why.is_some()),
        |main| main.set_start_from_remote(true),
    );
    let (control, remote) = switch_of(look, main, "newWorktreesStartFromOrigin", remote);
    let control = control
        .key("start-from-remote")
        .label("Start new worktrees from remote by default")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_start_from_remote(!remote);
            }
        });
    let from = setting_noted(
        look,
        "Start from remote",
        "Uses the latest commit of the base branch’s tracked remote branch, even if its name \
         differs. Otherwise uses the same-named branch on origin. Uses your local branch if that \
         remote branch is missing.",
        source(look, main, "newWorktreesStartFromOrigin"),
        reset,
        vec![locked(control, why.as_deref())],
    );
    rows.push(marked(look, main, "start-from-origin", from));
    let open = main.creation_open();
    rows.push(
        fold(look, "creation-advanced", "Advanced", open, String::new()).on_press(
            |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_creation();
                }
            },
        ),
    );
    if open {
        rows.push(submodules(look, main, layer));
    }
    rows
}

fn submodules(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let settings = main.upkeep_settings();
    let set = settings["worktreeSubmodules"].as_str();
    let options = [
        ("recursive", "Recursive"),
        ("top-level", "Top level only"),
        ("none", "Skip"),
    ];
    let options = options
        .into_iter()
        .map(|(word, label)| SelectOption::new(word, label))
        .collect();
    let select = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("upkeep-submodules"),
            key: "worktree-submodules",
            name: "Worktree submodules",
            options,
            // Unset is what a project's file says, else all of them.
            current: Some(set.unwrap_or("recursive").to_owned()),
            words: None,
            sign: None,
        },
        |main, id| main.set_submodules(id.into()),
    );
    let why = policy(main, &["worktreeSubmodules"]);
    let reset = project_back(
        look,
        main,
        "submodules",
        ("worktreeSubmodules", "Reset worktree submodules to default"),
        (set.is_some(), why.is_some()),
        |main| main.set_submodules(serde_json::Value::Null),
    );
    let row = setting_noted(
        look,
        "Submodules",
        "How new worktrees populate git submodules.",
        source(look, main, "worktreeSubmodules"),
        reset,
        vec![locked(select, why.as_deref())],
    );
    marked(look, main, "worktree-submodules", row)
}

fn section(look: &Look, key: &str, name: &str, rows: Vec<El>) -> El {
    col()
        .key(key.to_owned())
        .gap(10.0)
        .child(heading(look, name))
        .child(card(look, rows))
}

fn note(look: &Look, key: &str, words: &str) -> El {
    col().key(key.to_owned()).role("status").child(
        text(words.to_owned())
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap(),
    )
}

/// The arrow that takes a setting back to what it is when never set.
fn back_to(look: &Look, key: &str, name: &'static str, to: impl Fn(&mut Main) + 'static) -> El {
    IconButton::new(&icons::RESET, name)
        .size(Square::Micro)
        .icon_size(12.0)
        .help(name)
        .build(look.paint())
        .key(key.to_owned())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                to(main);
            }
        })
}

fn edited(app: &mut App, field: Field) -> &mut TextEdit {
    app.field(|main| Some(main.upkeep_field_mut(field)))
}

/// Escape takes back the days that were typed. In every other field it saves what was typed and
/// closes the page, as leaving the field does.
fn discard(app: &mut App, field: Field, event: &KeyEvent) -> bool {
    let Some(main) = app.main_mut() else {
        return false;
    };
    if event.key != Key::Escape || !main.has_typed(field) {
        return false;
    }
    main.upkeep_discard(field);
    true
}

/// A one-line field that is saved by Return and when it is left.
fn input(
    look: &Look,
    main: &Main,
    field: Field,
    (key, name, placeholder): (&'static str, String, &'static str),
    width: f32,
) -> El {
    let built = TextInput::new(main.upkeep_field(field))
        .label(name)
        .placeholder(placeholder)
        .width(Some(width))
        .height(32.0)
        .text_style(SMALL)
        .on_change(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.upkeep_typed(field);
            }
        })
        .on_submit(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                match field {
                    Field::Days(age) => main.submit_days(age),
                    _ => main.upkeep_commit(field),
                }
            }
        })
        .on_edit(move |app: &mut App| edited(app, field));
    // A field of days is saved when its row is left: its list is beside it.
    match field {
        Field::Days(_) => { built.build(&look.kit).key(key) }.on_key_preview(
            move |app: &mut App, event: &KeyEvent, _: &mut Tx| discard(app, field, event),
        ),
        _ => { built.on_blur(move |app: &mut App, _: &mut Tx| left(app, field)) }
            .build(&look.kit)
            .key(key),
    }
}

/// A field was left.
fn left(app: &mut App, field: Field) {
    if let Some(main) = app.main_mut() {
        main.upkeep_commit(field);
    }
}

fn location(look: &Look, main: &Main) -> El {
    let set = main.upkeep_settings()["worktreesDirectory"]
        .as_str()
        .is_some_and(|folder| !folder.is_empty());
    let why = policy(main, &["worktreesDirectory"]);
    let reset = (set && why.is_none()).then(|| {
        back_to(
            look,
            "reset-worktree-location",
            "Reset worktree location to default",
            |main| main.reset_setting_of_upkeep("worktreesDirectory", ""),
        )
    });
    let field = input(
        look,
        main,
        Field::Location,
        (
            "worktree-location",
            "Worktree location".to_owned(),
            "Default",
        ),
        240.0,
    );
    let row = setting_noted(
        look,
        "Worktree location",
        "Folder where new worktrees are created, on any drive, such as D:\\worktrees or \
         ~/worktrees. Existing worktrees stay where they are. Leave empty to use the \
         server's data folder.",
        differs(look, main, "worktreesDirectory"),
        reset.filter(|_| main.settings_scope().is_none()),
        for_all(
            look,
            main,
            "worktreesDirectory",
            vec![locked(field, why.as_deref())],
        ),
    );
    marked(look, main, "storage-worktrees-location", row)
}

fn branches(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    let mode = main.naming();
    let settings = main.upkeep_settings();
    let options = Naming::ALL
        .iter()
        .map(|one| SelectOption::new(one.word(), one.label()))
        .collect();
    let select = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("upkeep-naming"),
            key: "branch-naming",
            name: "Worktree branch naming",
            options,
            current: Some(mode.word().to_owned()),
            words: None,
            sign: None,
        },
        |main, id| {
            if let Some(naming) = Naming::read(id) {
                main.set_branch_naming(naming);
            }
        },
    );
    let why = policy(main, &["branchNamingMode"]);
    let reset = project_back(
        look,
        main,
        "branch-naming",
        ("branchNamingMode", "Reset branch naming to default"),
        (mode != Naming::default(), why.is_some()),
        |main| main.reset_setting_of_upkeep("branchNamingMode", "static"),
    );
    let about = if mode == Naming::Semantic {
        "Choose how new worktree branches are named from your first message. The model chooses a \
         prefix that describes the work, such as feat/add-search, fix/login-timeout, or \
         refactor/auth."
    } else {
        "Choose how new worktree branches are named from your first message."
    };
    let select = locked(select, why.as_deref());
    let naming = setting_noted(
        look,
        "Worktree branch naming",
        about,
        source(look, main, "branchNamingMode"),
        reset,
        vec![select],
    );
    let mut rows = vec![marked(look, main, "worktree-branch-naming", naming)];
    match mode {
        Naming::Static => {
            let changed = settings["branchNamePrefix"]
                .as_str()
                .is_some_and(|prefix| prefix != upkeep::PREFIX);
            let why = policy(main, &["branchNamePrefix"]);
            let reset = project_back(
                look,
                main,
                "branch-prefix",
                ("branchNamePrefix", "Reset branch prefix to default"),
                (changed, why.is_some()),
                |main| main.reset_setting_of_upkeep("branchNamePrefix", upkeep::PREFIX),
            );
            let field = input(
                look,
                main,
                Field::Prefix,
                ("branch-prefix", "Branch prefix".to_owned(), "No prefix"),
                200.0,
            );
            rows.push(
                setting_noted(
                    look,
                    "Branch prefix",
                    "For example, talia or talia/ produces talia/add-search. Leave empty for no prefix.",
                    source(look, main, "branchNamePrefix"),
                    reset,
                    vec![locked(field, why.as_deref())],
                )
                .key("row-branch-prefix"),
            );
        }
        Naming::Semantic => {}
        Naming::Custom => rows.push(instructions(look, main)),
    }
    rows
}

fn instructions(look: &Look, main: &Main) -> El {
    let set = main.upkeep_settings()["branchNameInstructions"]
        .as_str()
        .is_some_and(|words| !words.is_empty());
    let why = policy(main, &["branchNameInstructions"]);
    let reset = project_back(
        look,
        main,
        "branch-instructions",
        (
            "branchNameInstructions",
            "Reset branch naming instructions to default",
        ),
        (set, why.is_some()),
        |main| main.reset_setting_of_upkeep("branchNameInstructions", ""),
    );
    let field = TextArea::new(main.upkeep_field(Field::Instructions))
        .label("Branch naming instructions")
        .placeholder("Use julius/ followed by the issue ID and a short description.")
        .width(None)
        .auto_grow(4, 8)
        .on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.upkeep_typed(Field::Instructions);
            }
        })
        .on_edit(|app: &mut App| edited(app, Field::Instructions))
        .on_blur(|app: &mut App, _: &mut Tx| left(app, Field::Instructions))
        .build(&look.kit)
        .prose()
        .key("branch-instructions");
    col()
        .key("row-branch-instructions")
        .child(setting_noted(
            look,
            "Branch naming instructions",
            "Appended to the naming prompt. The model returns the complete branch name; no prefix \
             or suffix is added.",
            source(look, main, "branchNameInstructions"),
            reset,
            Vec::new(),
        ))
        .child(col().px(16.0).pb(14.0).child(locked(field, why.as_deref())))
}

/// The row of a head that opens and closes what is below it.
fn fold(look: &Look, key: &str, name: &str, open: bool, summary: String) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .focusable(true)
        .label(name.to_owned())
        .expanded(open)
        .px(16.0)
        .py(10.0)
        .gap(8.0)
        .items_center()
        .hover_fill(look.hover)
        .child(
            icon(
                if open {
                    &icons::CHEVRON_DOWN
                } else {
                    &icons::CHEVRON
                },
                12.0,
            )
            .color(look.muted),
        )
        .child(text(name.to_owned()).font(TITLE).color(look.text))
        .child(text(summary).font(TINY).color(look.muted))
}

/// A rule that deletes at once is never turned on by a press on a switch in the middle: its switch
/// is as the page's server has it, and the note says where it is not so (`StorageSettings.tsx`).
fn flag_row(look: &Look, main: &Main, flag: Flag) -> El {
    let on = main.cleanup_rules().flag(flag);
    let control = switch(look, on)
        .key(format!("upkeep-{}", flag.key()))
        .label(flag.title())
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.set_cleanup_flag(flag, !on);
            }
        });
    let why = rule_policy(main, flag.key());
    let control = locked(control, why.as_deref());
    let note = differs(look, main, flag.key());
    setting_noted(look, flag.title(), flag.about(), note, None, vec![control])
        .key(format!("row-{}", flag.key()))
}

/// The list of an age (`Off`, the presets, `Custom`) and the field of a custom one.
fn age_row(look: &Look, main: &Main, layer: &mut Vec<El>, age: Age) -> El {
    let saved = main.cleanup_rules().age(age);
    let custom = main.custom_age(age);
    let current = match (custom, saved) {
        (true, _) => "custom".to_owned(),
        (false, None) => "off".to_owned(),
        (false, Some(days)) => days.to_string(),
    };
    let mut options = vec![SelectOption::new("off", "Off")];
    options.extend(
        upkeep::PRESETS
            .iter()
            .map(|days| SelectOption::new(days.to_string(), upkeep::after(*days))),
    );
    options.push(SelectOption::new("custom", "Custom"));
    let (select, days_key, choice) = match age {
        Age::Inactive => ("age-inactive", "days-inactive", "upkeep-inactive"),
        Age::Settled => ("age-settled", "days-settled", "upkeep-settled"),
        Age::Artifacts => ("age-artifacts", "days-artifacts", "upkeep-artifacts"),
        Age::Logs => ("age-logs", "days-logs", "upkeep-logs"),
    };
    let list = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting(choice),
            key: select,
            name: age.title(),
            options,
            current: Some(current),
            words: None,
            sign: None,
        },
        move |main, id| main.choose_age(age, id),
    );
    let mut controls = vec![list];
    if custom {
        let mut field = input(
            look,
            main,
            Field::Days(age),
            (days_key, format!("{} in days", age.title()), ""),
            72.0,
        );
        if main.age_asked(age) {
            field = field.on_mount(move |app: &mut App, tx: &mut Tx| {
                if let Some(main) = app.main_mut() {
                    main.age_field_shown();
                    tx.focus(days_key, false);
                }
            });
        }
        let unit = if main.upkeep_field(Field::Days(age)).text.trim() == "1" {
            "day"
        } else {
            "days"
        };
        controls.push(
            row()
                .key(format!("{days_key}-box"))
                .gap(6.0)
                .items_center()
                .child(field)
                .child(text(unit).font(SMALL).color(look.muted)),
        );
    }
    let why = match age {
        Age::Inactive | Age::Settled => rule_policy(main, age.key()),
        // Not a rule a project has.
        Age::Artifacts | Age::Logs => policy(main, &[&format!("storageCleanup.{}", age.key())]),
    };
    let controls = controls
        .into_iter()
        .map(|control| locked(control, why.as_deref()))
        .collect();
    let note = differs(look, main, &age_key(age));
    setting_noted(look, age.title(), age.about(), note, None, controls)
        .key(format!("row-{}", age.key()))
        .on_focus_within_change(move |app: &mut App, within: bool, _: &mut Tx| {
            if !within && let Some(main) = app.main_mut() {
                main.leave_age_row(age, Choice::Setting(choice));
            }
        })
}

fn keep_row(look: &Look, main: &Main, layer: &mut Vec<El>) -> El {
    let keep = main.cleanup_rules().keep;
    let options = Keep::ALL
        .iter()
        .map(|one| SelectOption::new(one.word(), one.label()))
        .collect();
    let select = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("upkeep-keep"),
            key: "worktree-keep",
            name: "Keep worktrees with local changes",
            options,
            current: Some(keep.word().to_owned()),
            words: None,
            sign: None,
        },
        |main, id| {
            if let Some(keep) = Keep::read(id) {
                main.set_worktree_keep(keep);
            }
        },
    );
    let why = rule_policy(main, "worktreeKeepWhen");
    let row = setting_noted(
        look,
        "Keep worktrees with local changes",
        keep.about(),
        differs(look, main, "worktreeKeepWhen"),
        None,
        vec![locked(select, why.as_deref())],
    );
    marked(look, main, "storage-worktree-keep-when", row)
}

/// The rules for worktrees.
fn rules(look: &Look, main: &Main, layer: &mut Vec<El>, name: &str) -> El {
    if !main.can_clean("storageCleanup") {
        let words = "Update the selected environments to use storage cleanup, or choose a machine \
                     that supports it.";
        return col()
            .key("storage-worktrees")
            .gap(10.0)
            .child(heading(look, name))
            .child(note(look, "no-cleanup", words));
    }
    let mode = main.cleanup_mode();
    if mode.is_some() && !main.can_clean("projectWorktreeCleanup") {
        let words = "Update the selected machines to configure project worktree cleanup.";
        return col()
            .key("storage-worktrees")
            .gap(10.0)
            .child(heading(look, name))
            .child(note(look, "no-project-cleanup", words));
    }
    let mut rows = Vec::new();
    if let Some(mode) = mode {
        rows.push(mode_row(look, main, layer, mode));
        // Its rules are one server's where another's project has none of its own.
        if mode != Mode::Custom || main.is_mixed("worktreeCleanup") {
            return ruled(look, main, name, rows);
        }
    }
    rows.extend([
        flag_row(look, main, Flag::Merged),
        flag_row(look, main, Flag::Unchanged),
        flag_row(look, main, Flag::Deleted),
        age_row(look, main, layer, Age::Inactive),
    ]);
    let open = main.advanced_open();
    rows.push(
        fold(look, "cleanup-advanced", "Advanced", open, String::new()).on_press(
            |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_advanced();
                }
            },
        ),
    );
    if open {
        if main.can_clean("settledWorktreeCleanup") {
            rows.push(age_row(look, main, layer, Age::Settled));
        }
        if main.can_clean("storageCleanupRun") {
            rows.push(keep_row(look, main, layer));
        }
    }
    ruled(look, main, name, rows)
}

/// What a project does with its worktrees.
fn mode_row(look: &Look, main: &Main, layer: &mut Vec<El>, mode: Mode) -> El {
    let options = Mode::ALL
        .iter()
        .map(|one| SelectOption::new(one.word(), one.label()))
        .collect();
    let select = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Setting("upkeep-mode"),
            key: "worktree-cleanup-mode",
            name: "Automatic worktree cleanup",
            options,
            current: Some(mode.word().to_owned()),
            words: None,
            sign: None,
        },
        |main, id| {
            if let Some(mode) = Mode::ALL.into_iter().find(|one| one.word() == id) {
                main.set_cleanup_mode(mode);
            }
        },
    );
    let why = policy(main, &["worktreeCleanup"]);
    setting_noted(
        look,
        "Automatic worktree cleanup",
        mode.about(),
        differs(look, main, "worktreeCleanup"),
        None,
        vec![locked(select, why.as_deref())],
    )
}

/// The card of the rules under its heading and the warning.
fn ruled(look: &Look, main: &Main, name: &str, rows: Vec<El>) -> El {
    let mut machines = vec![main.machine_name().to_owned()];
    machines.extend_from_slice(main.settings_go_to());
    let warning = format!(
        "A rule deletes at once on {}, as soon as it is turned on or its age is chosen.",
        listed(&machines)
    );
    let all = col()
        .key("storage-worktrees")
        .gap(10.0)
        .child(heading(look, name))
        .child(note(look, "deletes-at-once", &warning))
        .child(card(look, rows));
    marked(look, main, "storage-worktrees", all)
}

/// The names of the servers.
fn names<'a>(all: impl Iterator<Item = &'a Cleaner>) -> String {
    let names: Vec<String> = all.map(|one| one.name.clone()).collect();
    listed(&names)
}

fn run_section(look: &Look, main: &Main, all: &[Cleaner], now: Millis) -> El {
    let about = if !all.iter().any(|one| upkeep::any_rule(&one.rules)) {
        "Turn on a cleanup rule to use this.".to_owned()
    } else if let [one] = all {
        one.words(now)
    } else {
        let lines = all
            .iter()
            .map(|one| format!("{}: {}", one.name, one.words(now)));
        lines.collect::<Vec<_>>().join("\n")
    };
    let words = if main.cleaning() {
        "Deleting…"
    } else {
        "Delete now"
    };
    let button = Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .disabled(!main.may_delete_now())
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.ask_delete_now();
            }
        })
        .key("delete-now");
    // Not all servers a page is about can be cleaned.
    let title = if all.len() > main.settings_go_to().len() {
        "Delete now".to_owned()
    } else {
        format!("Delete now on {}", names(all.iter()))
    };
    let row = setting(look, &title, &about, None, vec![button]);
    let section = section(
        look,
        "storage-cleanup",
        "Cleanup",
        vec![marked(look, main, "storage-delete-now", row)],
    );
    if all.iter().any(|one| one.report.is_some()) {
        section.child(last_run(look, main, all))
    } else {
        section
    }
}

/// What the last runs did, in short (`lastRunSummary`).
fn last_run_words(all: &[Cleaner], machines: usize) -> String {
    let said: Vec<(&str, String)> = { all.iter() }
        .filter_map(|one| Some((&*one.name, one.report.as_ref()?.counts_words())))
        .collect();
    match &said[..] {
        [(_, words)] if machines == 1 => words.clone(),
        [(_, first), rest @ ..]
            if said.len() == machines && rest.iter().all(|(_, words)| words == first) =>
        {
            format!("{first} on every machine")
        }
        _ => { said.iter() }
            .map(|(name, words)| format!("{name}: {words}"))
            .collect::<Vec<_>>()
            .join(" · "),
    }
}

fn last_run(look: &Look, main: &Main, all: &[Cleaner]) -> El {
    let open = main.last_run_open();
    let machines = main.settings_go_to().len() + 1;
    let head = fold(
        look,
        "last-run",
        "Last run",
        open,
        last_run_words(all, machines),
    )
    .on_press(|app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.toggle_last_run();
        }
    });
    let mut rows = vec![head];
    for one in all.iter().filter(|_| open) {
        let Some(report) = &one.report else { continue };
        let machine = &one.name;
        let key = |what: &str| match &one.id {
            None => what.to_owned(),
            Some(id) => format!("{what}@{id}"),
        };
        rows.extend({ report.entries.iter().enumerate() }.map(|(at, entry)| {
            let key = key(&format!("result-{at}"));
            result(look, machine, entry).key(key)
        }));
        if let Some(more) = report.omitted_words() {
            let words = format!("{machine}: {more}");
            rows.push(note(look, &key("last-run-more"), &words).px(16.0).py(10.0));
        }
        if report.entries.is_empty() && report.omitted_count == 0 {
            let words = format!("{machine}: Nothing needed cleanup.");
            let note = note(look, &key("last-run-nothing"), &words);
            rows.push(note.px(16.0).py(10.0));
        }
    }
    card(look, rows).key("storage-cleanup-last-run")
}

/// One thing the run removed, kept or could not remove.
fn result(look: &Look, machine: &str, entry: &Entry) -> El {
    let reason = if entry.outcome == "failed" {
        look.failed
    } else {
        look.muted
    };
    let detail = |name: &str, value: &str| {
        row()
            .key(format!("detail-{name}"))
            .gap(8.0)
            .child(
                row()
                    .w(56.0)
                    .child(text(name.to_owned()).font(TINY).color(look.faint)),
            )
            .child(
                col().grow(1.0).min_w(0.0).child(
                    text(value.to_owned())
                        .font(TINY)
                        .color(look.muted)
                        .selectable(true)
                        .wrap(),
                ),
            )
    };
    let details = [
        Some(("Machine", machine)),
        entry.project_path.as_deref().map(|path| ("Project", path)),
        entry.path.as_deref().map(|path| ("Folder", path)),
        entry.thread_title.as_deref().map(|title| ("Thread", title)),
    ];
    let figures = entry
        .figures()
        .into_iter()
        .map(|one| text(one).font(TINY).color(look.muted));
    row()
        .role("listitem")
        .label(format!("{}: {}", entry.name(), entry.reason))
        .px(16.0)
        .py(12.0)
        .gap(16.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    text(entry.name().to_owned())
                        .font(TITLE)
                        .color(look.text)
                        .wrap(),
                )
                .child(text(entry.reason.clone()).font(SMALL).color(reason).wrap())
                .children(
                    details
                        .into_iter()
                        .flatten()
                        .map(|(name, value)| detail(name, value)),
                ),
        )
        .child(col().items_end().gap(3.0).children(figures))
}

/// What is asked before a run. The web app runs at once; this window asks, because what is deleted
/// is gone.
fn question(look: &Look, main: &Main, all: &[Cleaner]) -> El {
    let changed = main.cleanup_question_changed();
    let changed = changed.map(|words| note(look, "delete-now-changed", words));
    let goes = || all.iter().filter(|one| one.allowed);
    let saving = { goes().find_map(|one| one.why) }.map(|why| note(look, "delete-now-saving", why));
    let title = format!("Delete now on {}?", names(goes()));
    let list = |key: &str, head: &str, lines: Vec<String>| {
        col()
            .key(key.to_owned())
            .gap(3.0)
            .child(text(head.to_owned()).font(TITLE).color(look.text))
            .children(lines.into_iter().enumerate().map(|(at, line)| {
                text(line)
                    .font(SMALL.lh(18.0))
                    .color(look.muted)
                    .wrap()
                    .key(format!("{key}-{at}"))
            }))
    };
    // What goes is said of each: every server deletes by its own rules.
    let mut parts = Vec::new();
    for one in goes() {
        let key = |what: &str| match &one.id {
            None => what.to_owned(),
            Some(id) => format!("{what}@{id}"),
        };
        let asked_of = upkeep::question(&one.rules);
        if all.len() > 1 {
            let name = text(one.name.clone()).font(TITLE).color(look.text);
            parts.push(name.key(key("delete-on")).wrap());
        }
        parts.push(list(&key("delete-goes"), "Deleted for good", asked_of.goes));
        parts.push(list(&key("delete-stays"), "Kept", asked_of.stays));
    }
    for one in all.iter().filter(|one| !one.allowed) {
        let words = format!(
            "Nothing is deleted on {}. {}",
            one.name,
            one.why.unwrap_or("")
        );
        let key = format!("delete-not-{}", one.id.as_deref().unwrap_or("here"));
        parts.push(note(look, &key, words.trim_end()));
    }
    let parts = col()
        .key("delete-now-what")
        .max_h(420.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .gap(12.0)
        .children(parts);
    let cancel = Button::new("Cancel")
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_everything();
            }
        })
        .key("delete-now-cancel")
        .press_on_return()
        // It has the keyboard when the question opens, so that Return says no.
        .autofocus();
    let go = Button::new("Delete now")
        .variant(Variant::DestructiveOutline)
        .size(Size::Xs)
        .disabled(!main.may_delete_now())
        .build(look.paint())
        .on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.confirm_delete_now(tx.clock(), tx.double_click_interval());
            }
        })
        .key("delete-now-confirm")
        .press_on_return();
    asked(
        look,
        "delete-now-question",
        title,
        changed
            .into_iter()
            .chain([parts])
            .chain(saving)
            .chain([
                // A key: the note above it is only sometimes there.
                row()
                    .key("delete-now-buttons")
                    .gap(8.0)
                    .justify_end()
                    .child(cancel)
                    .child(go),
            ])
            .collect(),
        Main::cleanup_question_shown,
        Main::keep_everything,
    )
}

/// A dialog over the page. `shown` hears the time it came up at, `leave` that it was put away.
fn asked(
    look: &Look,
    key: &str,
    title: String,
    parts: Vec<El>,
    shown: fn(&mut Main, f64),
    leave: fn(&mut Main),
) -> El {
    let card = col()
        .key(key.to_owned())
        .role("alertdialog")
        .label(title.clone())
        .w(460.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                shown(main, tx.clock());
            }
        })
        .modal(false, move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                leave(main);
            }
        })
        .child(text(title).font(TITLE).color(look.text).wrap())
        .children(parts);
    col()
        .key(format!("{key}-shade"))
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .px(16.0)
        .items_center()
        .justify_center()
        .fill(Color::BLACK.alpha(0.35))
        .hit()
        .child(card)
}

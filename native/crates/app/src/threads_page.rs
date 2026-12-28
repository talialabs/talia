//! The settings of threads: what new ones start with, what settles them, and what writes their
//! titles. The rows that are one switch, number or text are in the table of the client's
//! preferences.

use rune::{El, col, icon, text};
use rune_kit::SelectOption;
use serde_json::{Value, json};
use talia_native_client::catalog::{Catalog, MODES};
use talia_native_client::project_setup::ACCESS;
use talia_native_client::settings::{self, Config, Defaults};
use talia_native_client::wire::ModelSelection;

use crate::app::model_picker::{Job, Offer, Place};
use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::choose::access_sign;
use crate::icons;
use crate::look::{Look, SMALL};
use crate::model_place_view::{controls, saves};
use crate::preferences_view::{
    marked, section, shared, source, switch_of, way_back, with_machines,
};
use crate::project_setup_view::provider_note;
use crate::settings_page::{Pick, card, heading, pick, setting_noted};
use crate::snooze_options_view;

const DEFAULT: &str = "defaultModelSelection";
const FALLBACK: &str = "fallbackModelSelection";
const TEXT: &str = "textGenerationModelSelection";

pub(crate) fn threads(look: &Look, app: &App, main: &Main, column: f32, layer: &mut Vec<El>) -> El {
    if !main.server_config().loaded() {
        return text("Loading…").font(SMALL).color(look.muted);
    }
    // What holds for the project the page is about, if it is about one.
    let config = main.scoped_config();
    let catalog = config.catalog();
    let defaults = settings::defaults(&config);
    let new_projects = section(look, main, layer, "threads", "New projects", Vec::new());
    let new_threads = vec![
        model_row(look, main, layer, &config, &defaults),
        fallback_row(look, main, layer, &catalog, &defaults),
        access_row(look, main, layer, &defaults),
        workspace_row(look, main, layer, &defaults),
        start_from_remote_row(look, main, &defaults),
    ];
    let snoozing = snooze_options_view::section(look, app, main, column, layer);
    let limits = section(look, main, layer, "threads", "Usage limits", Vec::new());
    let settling = section(look, main, layer, "threads", "Auto-settle", Vec::new());
    let writer = vec![writer_row(look, main, layer, &config)];
    let writing = section(look, main, layer, "threads", "Text generation", writer);
    col()
        .key("settings-threads")
        .gap(16.0)
        .child(new_projects)
        .child(
            col()
                .key("section-New threads")
                .gap(10.0)
                .child(heading(look, "New threads"))
                .child(card(look, new_threads)),
        )
        .children(snoozing)
        .child(limits)
        .child(settling)
        .child(writing)
}

/// A row of this page that draws itself: its control gives way to words where a project has no
/// value of its own.
pub(crate) fn row_of(
    look: &Look,
    main: &Main,
    (id, key): (&str, &str),
    (title, about): (&str, &str),
    back: Option<El>,
    controls: Vec<El>,
) -> El {
    let controls = match shared(look, main, key) {
        Some(said) => vec![said],
        None => controls,
    };
    let mut note = source(look, main, key);
    if key == ACCESS {
        note = with_machines(look, main, note);
    }
    marked(
        look,
        main,
        id,
        setting_noted(look, title, about, note, back, controls),
    )
}

/// The model of new threads.
pub(crate) fn default_model() -> Place {
    Place {
        options: Some("default-effort"),
        sets_up: true,
        shared: Some(Job::Agent),
        ..Place::new(
            "default-model",
            "Default model",
            |main| {
                let config = main.scoped_config();
                Offer {
                    catalog: config.catalog(),
                    chosen: settings::defaults(&config).effective,
                }
            },
            saves(DEFAULT),
        )
    }
}

/// What takes over from it. While there is none, its list opens where the default model is.
fn fallback_model(default: Option<ModelSelection>) -> Place {
    Place {
        options: Some("fallback-effort"),
        shared: Some(Job::Agent),
        instead: default,
        ..Place::new(
            "fallback-model",
            "Fallback model",
            |main| {
                let config = main.scoped_config();
                Offer {
                    catalog: config.catalog(),
                    chosen: settings::defaults(&config).fallback,
                }
            },
            saves(FALLBACK),
        )
    }
}

/// What writes titles.
fn text_model() -> Place {
    Place {
        options: Some("text-effort"),
        sets_up: true,
        shared: Some(Job::Writes),
        ..Place::new(
            "text-model",
            "Text generation model",
            |main| Offer::of(main, &main.scoped_config(), TEXT, Job::Writes),
            saves(TEXT),
        )
    }
}

fn model_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    config: &Config,
    defaults: &Defaults,
) -> El {
    const KEY: &str = DEFAULT;
    let about = if defaults.model.is_none() {
        "Default model for new threads, selected automatically. Projects can override it."
    } else {
        "Default model for new threads. Projects can override it."
    };
    let back = way_back(
        look,
        main,
        "model",
        (KEY, "Reset default model to default"),
        defaults.model.is_some(),
        |main| main.change_scoped(KEY, Value::Null),
    );
    let current = defaults.effective.as_ref();
    let note = current.and_then(|model| provider_note(config, model));
    let controls = if current.is_some() {
        let mut place = default_model();
        // The options of an account that is gone or off cannot be set.
        place.options = place.options.filter(|_| note.is_none());
        controls(look, main, layer, place, &config.catalog(), current)
    } else {
        vec![text("No providers available").font(SMALL).color(look.muted)]
    };
    let about = match note {
        Some(note) => format!("{about} {note}"),
        None => about.to_owned(),
    };
    row_of(
        look,
        main,
        ("default-model", KEY),
        ("Model", &about),
        back,
        controls,
    )
}

fn fallback_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    catalog: &Catalog,
    defaults: &Defaults,
) -> El {
    const KEY: &str = FALLBACK;
    let back = way_back(
        look,
        main,
        "fallback",
        (KEY, "Reset fallback model to default"),
        defaults.fallback.is_some(),
        |main| main.change_scoped(KEY, Value::Null),
    );
    let current = defaults.fallback.as_ref();
    let place = fallback_model(defaults.effective.clone());
    let controls = controls(look, main, layer, place, catalog, current);
    row_of(
        look,
        main,
        ("fallback-model", KEY),
        (
            "Fallback model",
            "Used for new threads when the default model's provider is out of usage.",
        ),
        back,
        controls,
    )
}

pub(crate) fn mode_about(mode: &str) -> &'static str {
    match mode {
        "approval-required" => "Ask before commands and file changes.",
        "auto-accept-edits" => "Auto-approve edits, ask before other actions.",
        "auto" => "Supported providers approve routine actions; others still ask.",
        _ => "Allow commands and edits without prompts.",
    }
}

fn access_row(look: &Look, main: &Main, layer: &mut Vec<El>, defaults: &Defaults) -> El {
    const KEY: &str = "defaultRuntimeMode";
    let titles = (
        "Permissions",
        "Default permissions for new threads. Projects can override them.",
    );
    let row = ("default-permissions", KEY);
    if main.access_closed() {
        return row_of(look, main, row, titles, None, Vec::new());
    }
    let access = defaults.access.clone();
    let back = way_back(
        look,
        main,
        "access",
        (KEY, "Reset default permissions to default"),
        access != settings::DEFAULT_ACCESS,
        |main| main.change_scoped(KEY, json!(settings::DEFAULT_ACCESS)),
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
            choice: Choice::Access,
            key: "default-access",
            name: "Default permissions",
            options: modes,
            sign: Some(icon(access_sign(&access), 14.0).color(look.muted)),
            current: Some(access),
            words: None,
        },
        |main, mode| main.change_scoped(KEY, json!(mode)),
    );
    row_of(look, main, row, titles, back, vec![permissions])
}

fn workspace_row(look: &Look, main: &Main, layer: &mut Vec<El>, defaults: &Defaults) -> El {
    const KEY: &str = "defaultThreadEnvMode";
    let back = way_back(
        look,
        main,
        "workspace",
        (KEY, "Reset default workspace to default"),
        defaults.workspace.is_some(),
        |main| main.change_scoped(KEY, Value::Null),
    );
    let place = defaults
        .workspace
        .clone()
        .unwrap_or_else(|| "local".to_owned());
    let sign = if place == "worktree" {
        &icons::BRANCH
    } else {
        &icons::FOLDER
    };
    let workspace = pick(
        look,
        main,
        layer,
        Pick {
            choice: Choice::Workspace,
            key: "default-workspace",
            name: "Default workspace",
            options: vec![
                SelectOption::new("local", "Current checkout"),
                SelectOption::new("worktree", "New worktree"),
            ],
            sign: Some(icon(sign, 14.0).color(look.muted)),
            current: Some(place),
            words: None,
        },
        |main, mode| main.change_scoped(KEY, json!(mode)),
    );
    row_of(
        look,
        main,
        ("new-threads", KEY),
        (
            "Workspace",
            "Where new threads start, unless overridden by the project or t3.json.",
        ),
        back,
        vec![workspace],
    )
}

/// Whether a new worktree starts from the remote. The web app has it on Worktrees, under
/// "Creation" (`WorktreesSettings.tsx`); it can move there with that page.
fn start_from_remote_row(look: &Look, main: &Main, defaults: &Defaults) -> El {
    const KEY: &str = "newWorktreesStartFromOrigin";
    let (switch, on) = switch_of(look, main, KEY, defaults.from_origin);
    let back = way_back(
        look,
        main,
        "start-from-origin",
        (KEY, "Reset new worktrees start from remote to default"),
        !defaults.from_origin,
        |main| main.change_scoped(KEY, json!(true)),
    );
    let control = switch
        .key("start-from-origin")
        .label("Start new worktrees from remote by default")
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.change_scoped(KEY, json!(!on));
            }
        });
    row_of(
        look,
        main,
        ("start-from-origin", KEY),
        (
            "Start from remote",
            "Uses the latest commit of the base branch’s tracked remote branch, even if its name \
             differs. Otherwise uses the same-named branch on origin. Uses your local branch if \
             that remote branch is missing.",
        ),
        back,
        vec![control],
    )
}

/// The model that writes titles and other text.
fn writer_row(look: &Look, main: &Main, layer: &mut Vec<El>, config: &Config) -> El {
    const KEY: &str = TEXT;
    let kept = &config.settings()[KEY];
    let changed = !kept.is_null() && *kept != settings::text_generation_default();
    let back = way_back(
        look,
        main,
        "text-model",
        (KEY, "Reset text generation model to default"),
        changed,
        |main| main.change_scoped(KEY, settings::text_generation_default()),
    );
    let Offer { catalog, chosen } = Offer::of(main, config, KEY, Job::Writes);
    let controls = controls(look, main, layer, text_model(), &catalog, chosen.as_ref());
    row_of(
        look,
        main,
        ("text-generation-model", KEY),
        (
            "Text generation model",
            "For thread titles and other generated text. Source control has its own setting. \
             Text generators from Providers also appear here.",
        ),
        back,
        controls,
    )
}

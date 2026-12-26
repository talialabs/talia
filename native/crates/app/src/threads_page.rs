//! The settings of threads: what new ones start with, what settles them, and what writes their
//! titles. The rows that are one switch, number or text are in the table of the client's
//! preferences.

use rune::{El, col, icon, text};
use rune_kit::SelectOption;
use serde_json::{Value, json};
use talia_native_client::catalog::{self, Catalog, MODES, chosen};
use talia_native_client::project_setup::ACCESS;
use talia_native_client::settings::{self, Config, Defaults};
use talia_native_client::wire::ModelSelection;

use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::choose::access_sign;
use crate::icons;
use crate::look::{Look, SMALL};
use crate::preferences_view::{
    marked, section, shared, source, switch_of, way_back, with_machines,
};
use crate::settings_page::{
    Pick, card, heading, model_id, model_sign, models, of_account, pick, picked, setting_noted,
};
use crate::snooze_options_view;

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
        model_row(look, main, layer, &catalog, &defaults),
        fallback_row(look, main, layer, &catalog, &defaults),
        access_row(look, main, layer, &defaults),
        workspace_row(look, main, layer, &defaults),
        start_from_remote_row(look, main, &defaults),
    ];
    let snoozing = snooze_options_view::section(look, app, main, column, layer);
    let limits = section(look, main, layer, "threads", "Usage limits", Vec::new());
    let settling = section(look, main, layer, "threads", "Auto-settle", Vec::new());
    let writer = vec![writer_row(look, main, layer, &config, catalog)];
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

/// The selects of one model row.
pub(crate) struct Picks<'a> {
    /// The model's list, its key and its name.
    pub(crate) model: (Choice, &'static str, &'static str),
    /// The effort's list and its key.
    pub(crate) effort: (Choice, &'static str),
    /// The setting both write.
    pub(crate) key: &'static str,
    pub(crate) current: Option<&'a ModelSelection>,
    /// Said instead of the chosen option's label.
    pub(crate) words: Option<String>,
}

/// A select of a model and, when the model has one, of its effort.
pub(crate) fn model_picks(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    catalog: &Catalog,
    picks: Picks,
) -> Vec<El> {
    let (choice, id, name) = picks.model;
    let (key, current) = (picks.key, picks.current);
    let kept = current.cloned();
    let model = pick(
        look,
        main,
        layer,
        Pick {
            choice,
            key: id,
            name,
            options: models(main, catalog),
            current: current.map(|one| model_id(&one.instance_id, &one.model)),
            words: picks.words,
            sign: current.map(|one| model_sign(look, main, &one.instance_id)),
        },
        move |main, chosen| {
            if let Some(model) = picked(chosen, kept.as_ref()) {
                main.change_scoped(key, catalog::selection(&model));
            }
        },
    );
    let model = match current {
        Some(current) => of_account(main, model, current),
        None => model,
    };
    let mut controls = vec![model];
    let (choice, id) = picks.effort;
    controls
        .extend(current.and_then(|selection| {
            effort(look, main, layer, catalog, (choice, id, key), selection)
        }));
    controls
}

/// The model's effort, if it has one, as a select beside the model's.
fn effort(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    catalog: &Catalog,
    (choice, key, setting): (Choice, &'static str, &'static str),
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
    let (id, choices, selection) = (one.id.clone(), one.choices.clone(), selection.clone());
    Some(pick(
        look,
        main,
        layer,
        Pick {
            choice,
            key,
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
            catalog::set(&mut changed, &id, value.value.clone());
            main.change_scoped(setting, catalog::selection(&changed));
        },
    ))
}

fn model_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    catalog: &Catalog,
    defaults: &Defaults,
) -> El {
    const KEY: &str = "defaultModelSelection";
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
    let controls = if current.is_some() {
        model_picks(
            look,
            main,
            layer,
            catalog,
            Picks {
                model: (Choice::Model, "default-model", "Default model"),
                effort: (Choice::Effort, "default-effort"),
                key: KEY,
                current,
                words: current.and_then(|one| catalog.model(one).map(|model| model.short.clone())),
            },
        )
    } else {
        vec![text("No providers available").font(SMALL).color(look.muted)]
    };
    row_of(
        look,
        main,
        ("default-model", KEY),
        ("Model", about),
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
    const KEY: &str = "fallbackModelSelection";
    let back = way_back(
        look,
        main,
        "fallback",
        (KEY, "Reset fallback model to default"),
        defaults.fallback.is_some(),
        |main| main.change_scoped(KEY, Value::Null),
    );
    let current = defaults.fallback.as_ref();
    let words = current.map_or_else(
        || Some("None".to_owned()),
        |one| catalog.model(one).map(|model| model.short.clone()),
    );
    let controls = model_picks(
        look,
        main,
        layer,
        catalog,
        Picks {
            model: (Choice::Fallback, "fallback-model", "Fallback model"),
            effort: (Choice::FallbackEffort, "fallback-effort"),
            key: KEY,
            current,
            words,
        },
    );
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
fn writer_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    config: &Config,
    mut catalog: Catalog,
) -> El {
    const KEY: &str = "textGenerationModelSelection";
    let cannot: Vec<&str> = config.value()["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| one["supportsTextGeneration"] == false)
        .filter_map(|one| one["instanceId"].as_str())
        .collect();
    catalog
        .providers
        .retain(|one| !cannot.contains(&one.instance.as_str()));
    let kept = &config.settings()[KEY];
    let current = settings::selection(kept);
    let changed = !kept.is_null() && *kept != settings::text_generation_default();
    let back = way_back(
        look,
        main,
        "text-model",
        (KEY, "Reset text generation model to default"),
        changed,
        |main| main.change_scoped(KEY, settings::text_generation_default()),
    );
    // A model whose provider is not there is still said by its name.
    let words = current.as_ref().map(|one| {
        catalog
            .model(one)
            .map_or_else(|| one.model.clone(), |model| model.short.clone())
    });
    let controls = model_picks(
        look,
        main,
        layer,
        &catalog,
        Picks {
            model: (Choice::TextModel, "text-model", "Text generation model"),
            effort: (Choice::TextModelEffort, "text-effort"),
            key: KEY,
            current: current.as_ref(),
            words,
        },
    );
    row_of(
        look,
        main,
        ("text-generation-model", KEY),
        (
            "Text generation model",
            "For thread titles and other generated text. Source control has its own setting.",
        ),
        back,
        controls,
    )
}

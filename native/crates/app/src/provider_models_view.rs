//! "Models" of the shown provider instance: what is drawn. Words and order are those of the web
//! app's `ProviderModelsSection`.

use rune::{El, Key, KeyEvent, Tx, col, el, icon, row, text};
use rune_kit::{ButtonVariant, TextInput};
use talia_native_client::provider_models::{self as rules, Group, Preferences, Row};
use talia_native_client::settings::Provider;

use crate::app::providers::{Scope, Text};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TINY};
use crate::model_editor_view;
use crate::opened::opened;
use crate::providers_view::lens;
use crate::settings_page::{card, heading, switch};
use crate::sign_in_view::button;

const ABOUT: &str = "Model preferences and custom models are saved on the selected environment and shared across connected devices.";

fn press(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

/// What a small press runs. One without it cannot be pressed.
type Run = Box<dyn Fn(&mut Main)>;

/// A small press with a sign, which says what it does and, on hover, says it shortly.
fn act(
    look: &Look,
    sign: &'static rune::Icon,
    key: String,
    name: String,
    hint: &str,
    run: Option<Run>,
) -> El {
    let act = el()
        .key(key)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .label(name)
        .help(hint.to_owned());
    match run {
        Some(run) => act
            .focusable(true)
            .hover_fill(look.hover)
            .child(icon(sign, 13.0).color(look.muted))
            .on_press(move |app: &mut App| press(app, &run)),
        None => act
            .disabled(true)
            .child(icon(sign, 13.0).color(look.muted.alpha(0.35))),
    }
}

/// The switch of a model in the picker.
fn shown(look: &Look, line: &Row, chooses: bool) -> El {
    let hint = if line.model.custom {
        "Custom models are always shown in the picker"
    } else if line.hidden {
        "Hidden from picker"
    } else {
        "Shown in picker"
    };
    let slug = line.model.slug.clone();
    let on = !line.hidden;
    let switch = switch(look, on)
        .key(format!("model-shown-{slug}"))
        .label(format!("Show {} in the model picker", line.model.name))
        .help(hint);
    if line.model.custom || !chooses {
        switch.disabled(true).opacity(0.5)
    } else {
        switch.on_press(move |app: &mut App| press(app, |main| main.show_model(&slug, !on)))
    }
}

/// What the session may do with a row.
#[derive(Clone, Copy)]
struct May {
    /// Favourites, order, and what the picker shows.
    chooses: bool,
    /// Models of one's own.
    manages: bool,
}

fn model_row(
    look: &Look,
    line: &Row,
    may: May,
    favourite: bool,
    filtering: bool,
    open: bool,
) -> El {
    let slug = line.model.slug.clone();
    let name = line.model.name.clone();
    let star = {
        let slug = slug.clone();
        let (sign, hint, said) = if favourite {
            (
                &icons::STAR_ON,
                "Remove from favorites",
                format!("Remove {name} from favorites"),
            )
        } else {
            (
                &icons::STAR,
                "Add to favorites",
                format!("Add {name} to favorites"),
            )
        };
        let run: Run = Box::new(move |main| main.star_model(&slug));
        let key = format!("model-star-{}", line.model.slug);
        act(look, sign, key, said, hint, may.chooses.then_some(run)).checked(favourite)
    };
    // What the web app says about a model when its name is pointed at.
    let mut about = vec![name.clone()];
    about.extend(line.details.iter().cloned());
    let color = if line.hidden { look.muted } else { look.text };
    let words = col().grow(1.0).min_w(0.0).child(
        text(name.clone())
            .key(format!("model-name-{slug}"))
            .font(SMALL)
            .color(color)
            .truncate()
            .help(about.join("\n")),
    );
    let moving = (!line.hidden && !filtering).then(|| {
        [(false, line.up), (true, line.down)].map(|(down, can)| {
            let (sign, way, hint) = if down {
                (&icons::ARROW_DOWN, "down", "Move down")
            } else {
                (&icons::SEND, "up", "Move up")
            };
            let run = (can && may.chooses).then(|| {
                let slug = slug.clone();
                let run: Run = Box::new(move |main| main.order_model(&slug, down));
                run
            });
            let key = format!("model-{way}-{slug}");
            act(look, sign, key, format!("Move {name} {way}"), hint, run)
        })
    });
    let edit = line.model.custom.then(|| {
        let slug = slug.clone();
        let key = format!("model-edit-{slug}");
        let said = format!("Edit {slug}");
        let run: Run = Box::new(move |main| main.toggle_model_editor(&slug));
        let hint = "Edit name and options";
        act(
            look,
            &icons::PENCIL,
            key,
            said,
            hint,
            may.manages.then_some(run),
        )
        .expanded(open)
    });
    let remove = line.model.custom.then(|| {
        let slug = slug.clone();
        let key = format!("model-remove-{slug}");
        let said = format!("Remove {slug}");
        let run: Run = Box::new(move |main| main.remove_model(&slug));
        act(
            look,
            &icons::CLOSE,
            key,
            said,
            "Remove custom model",
            may.manages.then_some(run),
        )
    });
    let line_row = row()
        .key(format!("model-{}", line.model.slug))
        .role("listitem")
        .h(32.0)
        .gap(6.0)
        .items_center()
        .child(star)
        .child(words)
        .children(moving.into_iter().flatten())
        .children(edit)
        .children(remove)
        .child(shown(look, line, may.chooses));
    if line.hidden {
        line_row.opacity(0.5)
    } else {
        line_row
    }
}

/// "Filter models", "Disable all" and "Add custom model".
fn head(look: &Look, main: &Main, instance: &str, driver: &str) -> Option<El> {
    let editor = main.provider_editor()?;
    let models = main.instance_models(instance, driver);
    let chosen: Preferences = main.model_preferences(instance);
    let filter = rules::can_filter(&models).then(|| {
        let filter = TextInput::new(&editor.models.filter)
            .label("Filter models")
            .placeholder("Filter models")
            .width(None)
            .height(30.0)
            .text_style(SMALL)
            .on_edit(|app: &mut App| lens(app, Scope::Detail, Text::ModelFilter))
            .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
                let filter = app
                    .main_mut()
                    .and_then(|main| main.provider_text_mut(Scope::Detail, Text::ModelFilter));
                match filter {
                    Some(filter) if event.key == Key::Escape && !filter.text.is_empty() => {
                        *filter = rune::TextEdit::default();
                        true
                    }
                    _ => false,
                }
            })
            .build(&look.kit)
            .key("models-filter");
        col()
            .key("models-filter-box")
            .grow(1.0)
            .min_w(0.0)
            .child(filter)
    });
    let filtered = filter.is_some();
    let at_once = rules::all_at_once(&models, &chosen).filter(|_| main.may_choose_models());
    let all = at_once.map(|(label, _)| {
        button(
            look,
            "models-bulk",
            label,
            ButtonVariant::Ghost,
            false,
            Main::show_all_models,
        )
    });
    let own = rules::takes_own(driver) && !main.providers_read_only();
    let add = (own && editor.models.adding.is_none()).then(|| {
        button(
            look,
            "models-add",
            "Add custom model",
            ButtonVariant::Ghost,
            false,
            Main::start_adding_model,
        )
    });
    Some(
        row()
            .key("models-head")
            .px(12.0)
            .py(10.0)
            .gap(8.0)
            .items_center()
            // The filter takes what the buttons leave; without one they stand at the two ends.
            .child(filter.unwrap_or_else(|| el().key("models-filter-none").w(0.0)))
            .children(all)
            .child(el().grow(if filtered { 0.0 } else { 1.0 }))
            .children(add),
    )
}

/// The lines the filter leaves, each part under its name.
fn list(look: &Look, main: &Main, layer: &mut Vec<El>, instance: &str, driver: &str) -> Option<El> {
    let editor = main.provider_editor()?;
    let models = main.instance_models(instance, driver);
    let chosen = main.model_preferences(instance);
    let mut rows = rules::rows(&models, &chosen, &editor.models.held);
    let favourites = rows.iter().any(|row| row.group == Group::Favourite);
    let sought = rules::sought(&models, &editor.models.filter.text);
    if let Some(sought) = &sought {
        rows.retain(|row| rules::finds(row, sought));
    }
    let filtering = sought.is_some();
    let empty = rows.is_empty().then(|| {
        let words = if filtering {
            "No models match."
        } else {
            "No models reported for this provider yet."
        };
        text(words)
            .key("models-empty")
            .font(SMALL)
            .color(look.muted)
    });
    let mut lines = Vec::new();
    let mut part = None;
    for one in &rows {
        if part != Some(one.group) {
            part = Some(one.group);
            let named = match one.group {
                Group::Favourite => favourites.then_some(("favourites", "Favorites")),
                Group::Visible => favourites.then_some(("all", "All")),
                Group::Hidden => Some(("hidden", "Hidden from picker")),
            };
            if let Some((key, words)) = named {
                lines.push(
                    text(words)
                        .key(format!("models-group-{key}"))
                        .role("heading")
                        .font(TINY)
                        .color(look.muted),
                );
            }
        }
        let editing = editor.models.editing.as_ref();
        let open = editing.is_some_and(|editing| editing.slug == one.model.slug);
        let may = May {
            chooses: main.may_choose_models(),
            manages: !main.providers_read_only(),
        };
        lines.push(model_row(
            look,
            one,
            may,
            one.group == Group::Favourite,
            filtering,
            open,
        ));
        if one.model.custom {
            lines.extend(model_editor_view::editor(
                look,
                main,
                layer,
                &one.model.slug,
            ));
        }
    }
    Some(
        col()
            .key("models-list")
            .role("list")
            .label("Models")
            .px(12.0)
            .py(8.0)
            .gap(2.0)
            .children(empty)
            .children(lines),
    )
}

/// The field for a new model's id, and why it was not taken.
fn form(look: &Look, main: &Main, driver: &str) -> Option<El> {
    let adding = main.provider_editor()?.models.adding.as_ref()?;
    let saving = adding.saving.is_some();
    let field = TextInput::new(&adding.input)
        .label("Model ID")
        .placeholder(rules::placeholder(driver))
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .read_only(saving)
        .on_edit(|app: &mut App| lens(app, Scope::Detail, Text::NewModel))
        .on_change(|app: &mut App, _: &mut Tx| press(app, Main::typed_model))
        .on_submit(|app: &mut App, _: &mut Tx| press(app, Main::add_model))
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            press(app, Main::cancel_adding_model);
            true
        })
        .build(&look.kit)
        .key("models-new")
        .invalid(adding.error.is_some());
    let field = opened(field, "models-new");
    let add = button(
        look,
        "models-new-add",
        "Add",
        ButtonVariant::Neutral,
        saving,
        Main::add_model,
    );
    let cancel = button(
        look,
        "models-new-cancel",
        "Cancel",
        ButtonVariant::Ghost,
        false,
        Main::cancel_adding_model,
    );
    let error = adding.error.clone().map(|error| {
        text(error)
            .key("models-error")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    Some(
        col()
            .key("models-form")
            .px(12.0)
            .py(10.0)
            .gap(6.0)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(col().grow(1.0).min_w(0.0).child(field))
                    .child(add)
                    .child(cancel),
            )
            .children(error),
    )
}

/// The "Models" section of the shown instance, for a driver the app knows.
pub(crate) fn section(look: &Look, main: &Main, layer: &mut Vec<El>, one: &Provider) -> Option<El> {
    talia_native_client::providers::driver(&one.driver)?;
    main.provider_editor()
        .filter(|editor| editor.instance == one.instance)?;
    let rows: Vec<El> = [
        head(look, main, &one.instance, &one.driver),
        list(look, main, layer, &one.instance, &one.driver),
        form(look, main, &one.driver),
    ]
    .into_iter()
    .flatten()
    .collect();
    Some(
        col()
            .key("provider-models")
            .gap(6.0)
            .child(heading(look, "Models"))
            .child(text(ABOUT).font(TINY).color(look.muted).wrap())
            .child(card(look, rows)),
    )
}

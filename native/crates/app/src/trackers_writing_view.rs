//! Settings → Source control: how commit messages and pull requests are written, review guides and
//! how pull requests are merged. The rows that are one switch, select or text are in the table of
//! the client's preferences; the two models are drawn here.

use rune::{El, col};
use serde_json::{Value, json};
use talia_native_client::catalog::{self, Catalog};
use talia_native_client::preferences::{self, INSTRUCTIONS};
use talia_native_client::settings::{self, Config};
use talia_native_client::wire::ModelSelection;

use crate::app::settings::Choice;
use crate::app::{App, Main};
use crate::look::Look;
use crate::preferences_view::{control, entry, switch_of, way_back};
use crate::settings_page::{card, heading};
use crate::threads_page::{Picks, model_picks, row_of};
use crate::tools_view::managed;

const WRITER: &str = "sourceControlWriterModelSelection";
const GUIDE: &str = "reviewGuideModelSelection";

/// The two sections, once the server's settings have come.
pub(crate) fn settings(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    if !main.server_config().loaded() {
        return Vec::new();
    }
    let config = main.scoped_config();
    let kept = config.settings();
    let mut writing = Vec::new();
    let mode = "sourceControlWritingStyle.mode";
    writing.extend(row(look, main, layer, mode));
    if preferences::read(kept, mode).is_some_and(|mode| mode == "custom") {
        let value = main.setting_value(&INSTRUCTIONS);
        let field = control(look, main, layer, &INSTRUCTIONS, &value);
        writing.extend(field.map(|field| col().key("instructions").px(16.0).py(12.0).child(field)));
    }
    let templates = "sourceControlWritingStyle.followChangeRequestTemplates";
    writing.extend(row(look, main, layer, templates));
    writing.push(writer_row(look, main, layer, &config));
    writing.extend(row(look, main, layer, "reviewGuidesEnabled"));
    if kept["reviewGuidesEnabled"] == true {
        writing.push(guide_row(look, main, layer, &config));
        writing.extend(row(look, main, layer, "reviewGuideInstructions"));
    }
    let merging = ["removeAgentCreditsOnMerge", "pullRequestMergeMethod"]
        .into_iter()
        .filter_map(|key| row(look, main, layer, key))
        .collect();
    vec![
        section(look, "Commits & pull requests", writing),
        section(look, "Merging", merging),
    ]
}

fn row(look: &Look, main: &Main, layer: &mut Vec<El>, key: &str) -> Option<El> {
    preferences::setting(key).map(|one| entry(look, main, layer, one))
}

fn section(look: &Look, name: &str, rows: Vec<El>) -> El {
    col()
        .key(format!("section-{name}"))
        .gap(10.0)
        .child(heading(look, name))
        .child(card(look, rows))
}

/// The models that can do a job: every one writes text but those that say they do not, and only a
/// coding agent reads a checkout.
pub(crate) fn able(config: &Config, investigates: bool) -> Catalog {
    let cannot: Vec<&str> = config.value()["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|one| {
            one["supportsTextGeneration"] == false
                || (investigates && one["investigatesCheckout"] == false)
        })
        .filter_map(|one| one["instanceId"].as_str())
        .collect();
    let mut catalog = config.catalog();
    catalog
        .providers
        .retain(|one| !cannot.contains(&one.instance.as_str()));
    catalog
}

/// What switching a model of its own on starts with: the first of `wanted` that can do the job,
/// else the first model that can.
pub(crate) fn seed(catalog: &Catalog, wanted: &[&Value]) -> Option<ModelSelection> {
    wanted
        .iter()
        .filter_map(|one| settings::selection(one))
        .find(|one| {
            catalog
                .providers
                .iter()
                .any(|of| of.instance == one.instance_id)
        })
        .or_else(|| {
            let provider = catalog
                .providers
                .iter()
                .find(|one| !one.models.is_empty())?;
            Some(ModelSelection {
                instance_id: provider.instance.clone(),
                model: provider.models.first()?.slug.clone(),
                options: Vec::new(),
            })
        })
}

/// One of the models with a switch of its own: the switch, and while it is on the model and its effort.
pub(crate) struct Own {
    pub(crate) id: &'static str,
    pub(crate) key: &'static str,
    pub(crate) title: &'static str,
    pub(crate) about: &'static str,
    pub(crate) reset: &'static str,
    pub(crate) label: &'static str,
    pub(crate) model: (Choice, &'static str, &'static str),
    pub(crate) effort: (Choice, &'static str),
    /// Why nothing of it can be changed from here.
    pub(crate) locked: Option<String>,
}

fn writer_row(look: &Look, main: &Main, layer: &mut Vec<El>, config: &Config) -> El {
    let catalog = able(config, false);
    let kept = config.settings();
    let start = seed(&catalog, &[&kept["textGenerationModelSelection"]]);
    let own = Own {
        id: "source-control-writer-model",
        key: WRITER,
        title: "Source control writer model",
        about: "Model for commit messages, pull request text, and branch or bookmark names. When \
                off, the text generation model of the Threads page writes them.",
        reset: "Reset source control writer model to default",
        label: "Use a separate source control writer model",
        model: (
            Choice::WriterModel,
            "writer-model",
            "Source control writer model",
        ),
        effort: (Choice::WriterEffort, "writer-effort"),
        locked: None,
    };
    model_row(look, main, layer, config, &catalog, start, own)
}

fn guide_row(look: &Look, main: &Main, layer: &mut Vec<El>, config: &Config) -> El {
    let catalog = able(config, true);
    let kept = config.settings();
    let start = seed(
        &catalog,
        &[&kept[WRITER], &kept["textGenerationModelSelection"]],
    );
    let own = Own {
        id: "review-guide-model",
        key: GUIDE,
        title: "Review guide model",
        about: "Must be a coding agent: it reads the pull request over many steps. Off uses the \
                writer model, or another coding agent if that model cannot.",
        reset: "Reset review guide model to default",
        label: "Use a separate review guide model",
        model: (Choice::GuideModel, "guide-model", "Review guide model"),
        effort: (Choice::GuideEffort, "guide-effort"),
        locked: None,
    };
    model_row(look, main, layer, config, &catalog, start, own)
}

pub(crate) fn model_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    config: &Config,
    catalog: &Catalog,
    start: Option<ModelSelection>,
    own: Own,
) -> El {
    let key = own.key;
    let stored = &config.settings()[key];
    let current = settings::selection(stored);
    let on = !stored.is_null();
    let changed = on && own.locked.is_none();
    let back = way_back(look, main, own.id, (key, own.reset), changed, move |main| {
        main.change_scoped(key, Value::Null);
    });
    let mut controls = Vec::new();
    if on {
        // A model whose provider is not there is still said by its name.
        let words = current.as_ref().map(|one| {
            catalog
                .model(one)
                .map_or_else(|| one.model.clone(), |model| model.short.clone())
        });
        controls = model_picks(
            look,
            main,
            layer,
            catalog,
            Picks {
                model: own.model,
                effort: own.effort,
                key,
                current: current.as_ref(),
                words,
            },
        );
    }
    let (toggle, on) = switch_of(look, main, key, on);
    let toggle = toggle
        .key(format!("own-{}", own.id))
        .label(own.label);
    controls.push(match (on, start) {
        (false, None) => toggle.aria_disabled(true).opacity(0.5),
        (_, start) => toggle.on_press(move |app: &mut App| {
            let next = match &start {
                Some(start) if !on => catalog::selection(start),
                _ => json!(null),
            };
            if let Some(main) = app.main_mut() {
                main.change_scoped(key, next);
            }
        }),
    });
    if let Some(why) = own.locked.as_deref() {
        controls = controls
            .into_iter()
            .map(|one| managed(one, Some(why)).read_only(true))
            .collect();
    }
    row_of(
        look,
        main,
        (own.id, key),
        (own.title, own.about),
        back,
        controls,
    )
}

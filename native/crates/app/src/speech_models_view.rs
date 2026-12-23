//! The server's speech models on Settings → Voice: download one, use it, delete it.

use rune::{El, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Progress};
use talia_native_client::dictation::browser::{Query, Role, Tier, filtered, recommend};
use talia_native_client::dictation::{Model, ModelChange, Models};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::{voice_engines_view, voice_models_view};

/// What every row is drawn with: the languages chosen by, the reference machine, and what is
/// recommended for them.
struct View {
    languages: Vec<String>,
    tier: Option<Tier>,
    recommended: Vec<(String, Role)>,
}

fn button(
    look: &Look,
    key: &str,
    words: &str,
    off: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words.to_owned())
        .variant(ButtonVariant::Outline)
        .disabled(off)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
        .label(words.to_owned())
}

fn download_bar(look: &Look, model: &Model) -> El {
    let done = f32::from(u8::try_from(model.percent().min(100)).unwrap_or(100)) / 100.0;
    Progress::new(Some(done))
        .height(4.0)
        .build(&look.kit)
        .key("model-bar")
        .label(format!("{} download progress", model.name))
}

fn model_row(look: &Look, main: &Main, view: &View, model: &Model) -> El {
    let note = |words: String| text(words).font(TINY).color(look.muted).wrap();
    // Asked for, and the server has not said yet that it comes.
    let requested = model.state == "downloadable" && main.model_requested() == Some(&model.id);
    let how_far = match model.state.as_str() {
        "verifying" => Some("Verifying download…".to_owned()),
        "downloading" => Some(format!("{}% downloaded", model.percent())),
        _ if requested => Some("0% downloaded".to_owned()),
        _ => None,
    };
    let linked = model.linked_from.as_ref();
    let off = main.speech_controls_off();
    let role =
        { view.recommended.iter() }.find_map(|(id, role)| (*id == model.id).then_some(*role));
    let title = row()
        .gap(6.0)
        .items_center()
        .wrap()
        .child(text(model.name.clone()).font(SMALL_MEDIUM).color(look.text))
        .children(voice_models_view::badges(look, model, role));
    let facts = voice_models_view::facts(model, &view.languages, view.tier).join(" · ");
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(title)
        .children((!model.description.is_empty()).then(|| note(model.description.clone())))
        .children(linked.map(|path| note(format!("Using your file at {path}")).key("linked")))
        .child(
            note(facts.clone())
                .key("model-facts")
                .role("status")
                .label(facts),
        )
        .children(how_far.is_some().then(|| download_bar(look, model)))
        .children(how_far.map(|words| note(words).key("progress").role("status")));
    let id = model.id.clone();
    let change = move |change: ModelChange| {
        let id = id.clone();
        move |main: &mut Main| main.change_speech_model(change, &id)
    };
    let mut buttons = Vec::new();
    if model.is_coming() || requested {
        let words = format!("Cancel {} download", model.name);
        buttons.push(button(
            look,
            "model-cancel",
            &words,
            main.speech_cancel_off(),
            change(ModelChange::Cancel),
        ));
    } else if model.state == "downloadable" {
        let words = format!("Download {}", model.name);
        buttons.push(button(
            look,
            "model-download",
            &words,
            off,
            change(ModelChange::Download),
        ));
    } else {
        buttons.extend(voice_engines_view::test_button(look, main, model));
        if model.active {
            buttons.push(note("Selected".to_owned()).key("model-selected"));
        } else {
            let words = format!("Use {}", model.name);
            buttons.push(button(
                look,
                "model-use",
                &words,
                off,
                change(ModelChange::Use),
            ));
        }
        let words = match linked {
            Some(_) => format!(
                "Stop using your {} file; the file stays on disk",
                model.name
            ),
            None => format!("Delete {}", model.name),
        };
        let id = model.id.clone();
        buttons.push(button(look, "model-delete", &words, off, move |main| {
            main.confirm_delete_model(Some(id.clone()));
        }));
    }
    let line = row()
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .child(about)
        .children(buttons);
    col()
        .key(format!("model:{}", model.id))
        .child(line)
        .children(voice_engines_view::test_box(look, main, model))
}

fn consent(look: &Look, main: &Main, model: &Model, layers: &mut Vec<El>) {
    let id = model.id.clone();
    let (title, verb, what) = match &model.linked_from {
        // A session that may not read the server's files is not told whether this one is linked.
        None if !main.may_read_files() => (
            format!("Remove {}?", model.name),
            "Remove",
            format!(
                "{} stops using it. A file that was linked from disk stays there; a downloaded \
                 one is deleted and can be downloaded again.",
                main.environment
            ),
        ),
        Some(path) => (
            format!("Stop using your {} file?", model.name),
            "Stop using",
            format!("The file at {path} stays on {}.", main.environment),
        ),
        None => (
            format!("Delete {}?", model.name),
            "Delete",
            format!(
                "Its file is removed from {}. It can be downloaded again.",
                main.environment
            ),
        ),
    };
    let cancel = button(look, "model-keep", "Cancel", false, |main| {
        main.confirm_delete_model(None);
    });
    let off = main.speech_controls_off();
    let yes = button(look, "model-delete-yes", verb, off, move |main| {
        main.change_speech_model(ModelChange::Delete, &id);
    });
    Dialog::new("model-delete", title)
        .description(what)
        .open(true)
        .width(440.0)
        .fit()
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.confirm_delete_model(None);
            }
        })
        .footer(row().gap(8.0).justify_end().child(cancel).child(yes))
        .build(&look.kit, layers);
}

/// The toolbar, the models it lets through, and what else is done with them.
fn browser(look: &Look, main: &Main, listed: &Models, layers: &mut Vec<El>) -> El {
    let engine = &listed.engine;
    let languages = main.model_languages(&listed.models);
    let tier = engine.tier();
    let view = View {
        recommended: recommend(&listed.models, &languages, tier),
        languages,
        tier,
    };
    let toolbar = voice_models_view::toolbar(look, main, listed, &view.languages, layers);
    let browser = main.model_browser();
    let query = Query {
        search: &browser.search().text,
        languages: &view.languages,
        downloaded_only: browser.downloaded_only,
        sort: browser.sort,
        tier,
    };
    let mut shown = filtered(&listed.models, &query);
    // A model that is being tried stays in sight, whatever is searched for.
    let tried = main.model_test().map(|test| test.model());
    let hidden = { listed.models.iter() }
        .find(|one| tried == Some(&one.id) && !shown.iter().any(|seen| seen.id == one.id));
    shown.extend(hidden);
    let rows = shown
        .into_iter()
        .map(|model| model_row(look, main, &view, model))
        .collect();
    col()
        .gap(8.0)
        .child(toolbar)
        .child(voice_models_view::region(look, rows))
        .children(voice_engines_view::link_form(look, main, engine))
        .child(voice_engines_view::rows(look, main, engine, layers))
}

/// None until the server has said, and where it was not asked.
pub fn section(look: &Look, main: &Main, layers: &mut Vec<El>) -> Option<El> {
    let note = |words: String| text(words).font(TINY).color(look.muted).wrap();
    let body = match main.speech_models()? {
        Err(why) => note(why.clone()).role("alert"),
        Ok(listed) => match &listed.unsupported {
            Some(reason) => note(format!("This server can’t transcribe audio: {reason}.")),
            None => {
                let deleting = main.deleting_model();
                let found = listed
                    .models
                    .iter()
                    .find(|one| deleting == Some(one.id.as_str()));
                if let Some(model) = found {
                    consent(look, main, model, layers);
                }
                browser(look, main, listed, layers)
            }
        },
    };
    let mut about = format!(
        "A model on {} writes down what you say there.",
        main.environment
    );
    if let Some(Ok(listed)) = main.speech_models()
        && listed.unsupported.is_none()
    {
        let tier = match listed.engine.tier() {
            Some(Tier::Cpu) => "CPU",
            _ => "GPU",
        };
        about = format!(
            "{about} Grades and seconds per 30 s use Handy’s reference {tier}, not your \
             hardware. Select languages for balanced recommendations."
        );
    }
    // Why the controls are grey.
    let locked = (!main.may_write_settings())
        .then(|| main.voice_setting_off("speechModelId"))
        .flatten()
        .map(|why| {
            note(why.clone())
                .key("speech-locked")
                .role("status")
                .label(why)
        });
    Some(
        col()
            .key("speech-models")
            .gap(6.0)
            .child(text("Speech models").font(TITLE).color(look.text))
            .child(text(about).font(SMALL).color(look.muted).wrap())
            .children(locked)
            // Keyed: the reason above comes and goes without moving what is below.
            .child(col().key("speech-body").child(body))
            .child(el().h(2.0)),
    )
}

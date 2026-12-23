//! The server's speech models on Settings → Voice: download one, use it, delete it.

use rune::{El, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Dialog};
use talia_native_client::dictation::{Model, ModelChange};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};

/// 1234567 bytes as "1 MB".
fn size(bytes: u64) -> String {
    format!("{} MB", (bytes + 512 * 1024) / (1024 * 1024))
}

fn button(look: &Look, key: &str, words: &str, press: impl Fn(&mut Main) + 'static) -> El {
    Button::new(words.to_owned())
        .variant(ButtonVariant::Outline)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
        .label(words.to_owned())
}

fn model_row(look: &Look, model: &Model) -> El {
    let note = |words: String| text(words).font(TINY).color(look.muted).wrap();
    let how_far = match model.state.as_str() {
        "verifying" => Some("Verifying download…".to_owned()),
        "downloading" => Some(format!("{}% downloaded", model.percent())),
        _ => None,
    };
    let about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(model.name.clone()).font(SMALL_MEDIUM).color(look.text))
        .children((!model.description.is_empty()).then(|| note(model.description.clone())))
        .child(note(size(model.size)))
        .children(how_far.map(|words| note(words).key("progress").role("status")));
    let id = model.id.clone();
    let change = move |change: ModelChange| {
        let id = id.clone();
        move |main: &mut Main| main.change_speech_model(change, &id)
    };
    let mut buttons = Vec::new();
    if model.is_coming() {
        let words = format!("Cancel {} download", model.name);
        buttons.push(button(
            look,
            "model-cancel",
            &words,
            change(ModelChange::Cancel),
        ));
    } else if model.state == "downloadable" {
        let words = format!("Download {}", model.name);
        buttons.push(button(
            look,
            "model-download",
            &words,
            change(ModelChange::Download),
        ));
    } else {
        if model.active {
            buttons.push(note("Selected".to_owned()).key("model-selected"));
        } else {
            let words = format!("Use {}", model.name);
            buttons.push(button(look, "model-use", &words, change(ModelChange::Use)));
        }
        let words = format!("Delete {}", model.name);
        let id = model.id.clone();
        buttons.push(button(look, "model-delete", &words, move |main| {
            main.confirm_delete_model(Some(id.clone()));
        }));
    }
    row()
        .key(format!("model:{}", model.id))
        .px(12.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .child(about)
        .children(buttons)
}

fn consent(look: &Look, main: &Main, model: &Model, layers: &mut Vec<El>) {
    let id = model.id.clone();
    let what = format!(
        "Its file is removed from {}. It can be downloaded again.",
        main.environment
    );
    let cancel = button(look, "model-keep", "Cancel", |main| {
        main.confirm_delete_model(None);
    });
    let yes = button(look, "model-delete-yes", "Delete", move |main| {
        main.change_speech_model(ModelChange::Delete, &id);
    });
    Dialog::new("model-delete", format!("Delete {}?", model.name))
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
                col()
                    .radius(12.0)
                    .border(1.0, look.line)
                    .children(listed.models.iter().map(|model| model_row(look, model)))
            }
        },
    };
    let about = format!(
        "A model on {} writes down what you say there.",
        main.environment
    );
    Some(
        col()
            .key("speech-models")
            .gap(6.0)
            .child(text("Speech models").font(TITLE).color(look.text))
            .child(text(about).font(SMALL).color(look.muted).wrap())
            .child(body)
            .child(el().h(2.0)),
    )
}

//! The editor of an added model's name and options, under its line of the list. Words and order
//! are those of the web app's `CustomModelEditor`.

use rune::{El, Key, KeyEvent, Tx, col, el, row, text};
use rune_kit::{ButtonVariant, Select, SelectOption, TextInput};
use talia_native_client::model_editor::{self as rules, Preset};

use crate::app::model_editor::{CUSTOM, ChoiceRow, Editing, Open, OptionRow, Part};
use crate::app::providers::{Scope, Text};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TINY};
use crate::opened::opened;
use crate::providers_view::lens;
use crate::settings_page::switch;
use crate::sign_in_view::button;

fn press(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

/// A field of the editor: Enter saves all of it and Escape leaves it.
fn field(edit: &rune::TextEdit, part: Part, label: &str, hint: &str) -> TextInput {
    TextInput::new(edit)
        .label(label.to_owned())
        .placeholder(hint.to_owned())
        .width(None)
        .height(28.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| lens(app, Scope::Detail, Text::Edited(part)))
        .on_change(move |app: &mut App, _: &mut Tx| {
            press(app, |main| main.typed_model_option(part));
        })
        .on_submit(|app: &mut App, _: &mut Tx| press(app, Main::save_edited_model))
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            if event.key != Key::Escape {
                return false;
            }
            press(app, Main::close_model_editor);
            true
        })
}

/// A field which takes what the others of its line leave.
fn grown(input: El) -> El {
    col().grow(1.0).min_w(0.0).child(input)
}

fn select(
    editing: &Editing,
    which: Open,
    key: String,
    name: &str,
    options: Vec<SelectOption>,
    then: impl Fn(&mut Main, &str) + Clone + 'static,
) -> Select {
    Select::options(key, options)
        .label(name.to_owned())
        .open(editing.open == Some(which))
        .on_toggle(move |app: &mut App| press(app, |main| main.toggle_model_select(which)))
        .on_close(|app: &mut App| press(app, Main::close_model_select))
        .on_choose(move |app: &mut App, chosen, _| {
            press(app, |main| {
                main.close_model_select();
                then(main, chosen);
            });
        })
}

fn cross(look: &Look, key: String, name: String, run: impl Fn(&mut Main) + 'static) -> El {
    el().key(key)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .label(name)
        .focusable(true)
        .hover_fill(look.hover)
        .child(rune::icon(&crate::icons::CLOSE, 12.0).color(look.muted))
        .on_press(move |app: &mut App| press(app, &run))
}

/// A press which adds something: a plus and what it adds.
fn add(look: &Look, key: String, words: &str, run: impl Fn(&mut Main) + 'static) -> El {
    row()
        .key(key)
        .h(24.0)
        .px(6.0)
        .gap(4.0)
        .radius(6.0)
        .items_center()
        .role("button")
        .label(words.to_owned())
        .focusable(true)
        .hover_fill(look.hover)
        .child(rune::icon(&crate::icons::PLUS, 12.0).color(look.muted))
        .child(text(words.to_owned()).font(TINY).color(look.muted))
        .on_press(move |app: &mut App| press(app, &run))
}

fn choice(look: &Look, one: &ChoiceRow) -> El {
    let key = one.key;
    let on = one.default;
    let value = field(&one.id, Part::ChoiceId(key), "Choice value", "value")
        .build(&look.kit)
        .key(format!("model-choice-id-{key}"));
    let label = field(&one.label, Part::ChoiceLabel(key), "Choice label", "Label")
        .build(&look.kit)
        .key(format!("model-choice-label-{key}"));
    let default = switch(look, on)
        .key(format!("model-choice-default-{key}"))
        .label("Default choice")
        .on_press(move |app: &mut App| press(app, |main| main.default_model_choice(key, !on)));
    row()
        .key(format!("model-choice-{key}"))
        .gap(8.0)
        .items_center()
        .child(col().w(120.0).child(value))
        .child(grown(label))
        .child(default)
        .child(text("Default").font(TINY).color(look.muted))
        .child(cross(
            look,
            format!("model-choice-remove-{key}"),
            "Remove choice".to_owned(),
            move |main| main.remove_model_choice(key),
        ))
}

/// The id of an option: one of the ready ones, or typed.
fn option_id(
    look: &Look,
    layer: &mut Vec<El>,
    editing: &Editing,
    one: &OptionRow,
    presets: &[Preset],
) -> Vec<El> {
    let key = one.key;
    let ready = presets.iter().any(|preset| preset.id == one.id.text);
    let picker = (!presets.is_empty()).then(|| {
        let mut options: Vec<SelectOption> = presets
            .iter()
            .map(|preset| SelectOption::new(preset.id, preset.id).detail(preset.label))
            .collect();
        options.push(SelectOption::new(CUSTOM, "Custom…"));
        let current = if ready { &one.id.text } else { CUSTOM };
        let picker = select(
            editing,
            Open::Id(key),
            format!("model-option-preset-{key}"),
            "Option id",
            options,
            move |main, chosen| main.choose_option_id(key, chosen),
        )
        .current(Some(current))
        .current_label(Some(if ready { &one.id.text } else { "Custom…" }));
        col().w(150.0).child(picker.build(&look.kit, layer))
    });
    let typed = (!ready).then(|| {
        let input = field(&one.id, Part::OptionId(key), "Option id", "optionId")
            .build(&look.kit)
            .key(format!("model-option-id-{key}"));
        col().w(130.0).child(input)
    });
    picker.into_iter().chain(typed).collect()
}

fn option(
    look: &Look,
    layer: &mut Vec<El>,
    editing: &Editing,
    (at, one): (usize, &OptionRow),
    presets: &[Preset],
) -> El {
    let key = one.key;
    let number = at + 1;
    let label = field(&one.label, Part::OptionLabel(key), "Option label", "Label")
        .build(&look.kit)
        .key(format!("model-option-label-{key}"));
    let kinds = vec![
        SelectOption::new("select", "Choices"),
        SelectOption::new("boolean", "Toggle"),
    ];
    let kind = select(
        editing,
        Open::Type(key),
        format!("model-option-type-{key}"),
        "Option type",
        kinds,
        move |main, chosen| main.set_option_toggle(key, chosen == "boolean"),
    )
    .current(Some(if one.toggle { "boolean" } else { "select" }));
    let head = row()
        .gap(8.0)
        .items_center()
        .child(
            text(format!("Option {number}"))
                .w(56.0)
                .font(TINY)
                .color(look.muted),
        )
        .child(
            row()
                .key(format!("model-option-named-{key}"))
                .gap(8.0)
                .items_center()
                .children(option_id(look, layer, editing, one, presets)),
        )
        .child(grown(label))
        .child(col().w(100.0).child(kind.build(&look.kit, layer)))
        .child(cross(
            look,
            format!("model-option-remove-{key}"),
            format!("Remove option {number}"),
            move |main| main.remove_model_option(key),
        ));
    let choices = (!one.toggle).then(|| {
        col()
            .pl(64.0)
            .gap(6.0)
            .children(one.choices.iter().map(|one| choice(look, one)))
            .child(row().key(format!("model-choice-adding-{key}")).child(add(
                look,
                format!("model-choice-add-{key}"),
                "Add choice",
                move |main| main.add_model_choice(key),
            )))
    });
    col()
        .key(format!("model-option-{key}"))
        .padding(10.0)
        .gap(8.0)
        .radius(8.0)
        .fill(look.hover)
        .child(head)
        .children(choices)
}

/// The editor, when it is open for this model.
pub(crate) fn editor(look: &Look, main: &Main, layer: &mut Vec<El>, slug: &str) -> Option<El> {
    let shown = main.provider_editor()?;
    let editing = shown.models.editing.as_ref()?;
    if editing.slug != slug {
        return None;
    }
    let presets = rules::presets(&shown.driver);
    let all = main.instance_models(&shown.instance, &shown.driver);
    let copyable: Vec<SelectOption> = rules::copyable(&all)
        .map(|one| SelectOption::new(one.slug.clone(), one.name.clone()))
        .collect();
    let copy = (!copyable.is_empty()).then(|| {
        let picker = select(
            editing,
            Open::Copy,
            "model-copy".to_owned(),
            "Copy options from a built-in model",
            copyable,
            |main, chosen| main.copy_model_options(chosen),
        )
        .placeholder("Copy from…");
        col().w(176.0).child(picker.build(&look.kit, layer))
    });
    let name = field(&editing.name, Part::Name, "Display name", &editing.slug)
        .build(&look.kit)
        .key("model-edit-name");
    // The settings are a dialog that is open already: Rune's `autofocus` says nothing there.
    let name = opened(name, "model-edit-name");
    let none = editing.options.is_empty().then(|| {
        text("No custom options. The composer uses the provider's default options.")
            .key("model-options-none")
            .font(TINY)
            .color(look.muted)
            .wrap()
    });
    let options: Vec<El> = editing
        .options
        .iter()
        .enumerate()
        .map(|one| option(look, layer, editing, one, presets))
        .collect();
    let ready = presets
        .iter()
        .filter(|preset| !editing.options.iter().any(|one| one.id.text == preset.id))
        .map(|preset| {
            let id = preset.id;
            add(
                look,
                format!("model-option-add-{id}"),
                preset.label,
                move |main| main.add_model_option(Some(id)),
            )
        });
    let adds = row()
        .key("model-option-adds")
        .flex_wrap()
        .gap(4.0)
        .children(ready)
        .child(add(
            look,
            "model-option-add".to_owned(),
            "Custom option",
            |main| main.add_model_option(None),
        ));
    let error = editing.error.clone().map(|error| {
        text(error)
            .key("model-edit-error")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    let presses = row()
        .key("model-edit-presses")
        .gap(8.0)
        .child(button(
            look,
            "model-edit-save",
            "Save",
            ButtonVariant::Neutral,
            false,
            Main::save_edited_model,
        ))
        .child(button(
            look,
            "model-edit-cancel",
            "Cancel",
            ButtonVariant::Ghost,
            false,
            Main::close_model_editor,
        ));
    Some(
        col()
            .key("model-editor")
            .role("group")
            .label(format!("Edit {slug}"))
            .px(8.0)
            .py(10.0)
            .gap(12.0)
            .child(
                col()
                    .gap(4.0)
                    .child(text("Display name").font(TINY).color(look.muted))
                    .child(row().child(col().w(288.0).child(name))),
            )
            .child(
                col()
                    .gap(8.0)
                    .child(
                        row()
                            .gap(8.0)
                            .items_center()
                            .child(
                                text("Options shown in the composer")
                                    .grow(1.0)
                                    .font(TINY)
                                    .color(look.muted),
                            )
                            .children(copy),
                    )
                    .children(none)
                    .children(options)
                    .child(adds),
            )
            .children(error)
            .child(presses),
    )
}

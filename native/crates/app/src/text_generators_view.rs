//! "Text generators" of the providers page: what is drawn. Words and order are those of the web
//! app's `TextGeneratorsSettings`.

use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Menu, MenuItem, TextInput};
use talia_native_client::providers;
use talia_native_client::text_generators::{self as rules, Generator, PRESETS, TASKS};
use talia_native_client::wire::ModelSelection;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::model_picker::{Job, Offer, Place};
use crate::app::providers::SourceAt;
use crate::app::text_generators::{List, Task, Wizard};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TITLE};
use crate::model_place_view::controls;
use crate::secret_source_view::{Referenced, reference_field, source_select};
use crate::settings_page::{card, heading, switch};
use crate::sign_in_view::button;
use crate::{agent_sign, icons};

fn press(app: &mut App, run: impl FnOnce(&mut Main)) {
    if let Some(main) = app.main_mut() {
        run(main);
    }
}

#[derive(Clone, Copy)]
enum Typed {
    Address,
    Key,
    /// The path of a key that is read from a secret provider.
    Reference,
    Name,
    Filter,
}

fn lens(app: &mut App, which: Typed) -> &mut TextEdit {
    app.field(|main| {
        let state = &mut main.generators;
        match which {
            Typed::Address => state.wizard.as_mut().map(|one| &mut one.base_url),
            Typed::Key => state.wizard.as_mut().map(|one| &mut one.key),
            Typed::Reference => state.wizard.as_mut().map(|one| &mut one.source.reference),
            Typed::Name => state.wizard.as_mut().map(|one| &mut one.label),
            Typed::Filter => state.viewing.as_mut().map(|one| &mut one.filter),
        }
    })
}

fn muted(look: &Look, words: impl Into<String>) -> El {
    text(words.into())
        .font(SMALL.lh(18.0))
        .color(look.muted)
        .wrap()
}

/// The section of the providers page, when the server takes generators.
pub(crate) fn section(look: &Look, main: &Main, layer: &mut Vec<El>) -> Option<El> {
    if !main.server_config().loaded() || !main.takes_generators() {
        return None;
    }
    let add = (!main.providers_read_only()).then(|| {
        button(
            look,
            "generators-add",
            "Add generator",
            Variant::Secondary,
            false,
            |main| main.open_generator_form(None),
        )
    });
    let title = row()
        .items_center()
        .child(heading(look, "Text generators").grow(1.0))
        .children(add);
    let rows: Vec<El> = main
        .generators()
        .into_iter()
        .map(|one| line(look, main, layer, &one))
        .collect();
    let list = if rows.is_empty() {
        col()
            .key("generators-none")
            .padding(24.0)
            .gap(4.0)
            .items_center()
            .radius(values::CARD)
            .border(1.0, look.line)
            .fill(look.raised)
            .child(text("No text generators yet").font(TITLE).color(look.text))
            .child(muted(
                look,
                "Add a model API to write thread titles, commit messages, and other short text without starting a coding agent.",
            ))
    } else {
        card(look, rows).key("generators")
    };
    Some(
        col()
            .key("text-generators")
            .gap(10.0)
            .child(title)
            .child(list),
    )
}

fn line(look: &Look, main: &Main, layer: &mut Vec<El>, one: &Generator) -> El {
    let name = one.name();
    let (id, on) = (one.id.clone(), one.enabled());
    let off = (!on).then(|| {
        text("Off")
            .font(TINY)
            .color(look.muted)
            .px(6.0)
            .py(2.0)
            .radius(6.0)
            .border(1.0, look.line)
    });
    let toggle = switch(look, on)
        .key(format!("generator-enable-{id}"))
        .label(format!("Enable {name}"));
    let locked = main.providers_read_only();
    let toggle = if locked {
        toggle.disabled(true).opacity(0.5)
    } else {
        toggle.on_press({
            let id = id.clone();
            move |app: &mut App| press(app, |main| main.switch_generator(&id, !on))
        })
    };
    row()
        .key(format!("generator-{id}"))
        .px(16.0)
        .py(10.0)
        .gap(10.0)
        .items_center()
        .child(agent_sign::generator(
            look,
            rules::brand(one.kind(), one.base_url()),
            &name,
            20.0,
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(text(name.clone()).font(TITLE).color(look.text))
                        .children(off),
                )
                .child(
                    text(one.address().to_owned())
                        .font(SMALL)
                        .color(look.muted)
                        .truncate(),
                ),
        )
        .children((!locked).then(|| menu(look, main, layer, one, &name)))
        .child(toggle)
}

fn menu(look: &Look, main: &Main, layer: &mut Vec<El>, one: &Generator, name: &str) -> El {
    let id = one.id.clone();
    let label = format!("More actions for {name}");
    let trigger = IconButton::new(&icons::DOTS, label.clone())
        .size(Square::Sm)
        .icon_size(16.0)
        .build(look.paint())
        .key(format!("generator-more-{id}"));
    let (edit, models, remove, toggled) = (id.clone(), id.clone(), id.clone(), id.clone());
    Menu::new(format!("generator-menu-{id}"))
        .label(label)
        .trigger(trigger)
        .open(main.generators.menu.as_deref() == Some(id.as_str()))
        .on_toggle(move |app: &mut App| press(app, |main| main.toggle_generator_menu(&toggled)))
        .on_close(|app: &mut App| press(app, Main::close_generator_menu))
        .item(
            MenuItem::new("Edit")
                .key("generator-edit")
                .on_select(move |app: &mut App| {
                    press(app, |main| main.open_generator_form(Some(&edit)));
                }),
        )
        .item(
            MenuItem::new("Show models")
                .key("generator-models")
                .disabled(!one.enabled())
                .on_select(move |app: &mut App| {
                    press(app, |main| main.show_generator_models(&models));
                }),
        )
        .item(
            MenuItem::new("Remove")
                .key("generator-remove")
                .danger(true)
                .on_select(move |app: &mut App| {
                    press(app, |main| main.ask_remove_generator(&remove));
                }),
        )
        .build(&look.kit, layer)
}

// The dialogs.

fn panel(look: &Look, key: &'static str, label: String, width: f32) -> El {
    col()
        .key(key)
        .role("dialog")
        .label(label)
        .w(width)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
}

fn over(key: &'static str, panel: El, layer: Vec<El>) -> El {
    col()
        .key(key)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        // A narrow window shows the edges of the dialog.
        .px(16.0)
        .fill(Color::BLACK.alpha(0.35))
        .hit()
        .child(panel)
        .children(layer)
}

/// A field of the form, with its name over it.
fn field(look: &Look, label: &str, control: El) -> El {
    col()
        .key(format!("generator-field-{label}"))
        .gap(6.0)
        .child(text(label.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(control)
}

fn commit(main: &mut Main) {
    main.commit_reference(SourceAt::Generator);
}

fn input(
    look: &Look,
    edit: &TextEdit,
    which: Typed,
    key: &'static str,
    label: &str,
    placeholder: String,
) -> El {
    TextInput::new(edit)
        .label(label.to_owned())
        .placeholder(placeholder)
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| lens(app, which))
        .on_change(move |app: &mut App, _: &mut Tx| {
            if matches!(which, Typed::Address | Typed::Key) {
                press(app, Main::typed_generator);
            }
        })
        .on_submit(move |app: &mut App, _: &mut Tx| match which {
            Typed::Filter => {}
            Typed::Reference => press(app, commit),
            _ => press(app, Main::connect_generator),
        })
        .on_blur(move |app: &mut App, _: &mut Tx| {
            if matches!(which, Typed::Reference) {
                press(app, commit);
            }
        })
        .build(&look.kit)
        .key(key)
}

/// The services, one of which is chosen.
fn services(look: &Look, wizard: &Wizard) -> El {
    let choices = PRESETS.iter().map(|one| {
        let chosen = one.id == wizard.preset.id;
        let words = if one.id == "custom" {
            "Custom"
        } else {
            one.label
        };
        // A server of one's own has no service's logo.
        let sign = if one.id == "custom" {
            icon(&icons::SERVER, 20.0).color(look.muted)
        } else {
            let brand = rules::brand(one.kind, one.base_url);
            agent_sign::generator(look, brand, words, 20.0)
        };
        let choice = el()
            .key(format!("generator-service-{}", one.id))
            .role("button")
            .focusable(true)
            .label(words)
            .checked(chosen)
            .grow(1.0)
            .h(56.0)
            .radius(8.0)
            .center()
            .border(1.0, if chosen { look.text } else { look.line })
            .hover_fill(look.hover)
            .child(
                col().gap(4.0).items_center().child(sign).child(
                    text(words)
                        .font(SMALL)
                        .color(if chosen { look.text } else { look.muted })
                        .a11y_hidden(),
                ),
            )
            .on_press(move |app: &mut App| press(app, |main| main.choose_service(one.id)));
        if wizard.checking {
            choice.aria_disabled(true)
        } else {
            choice
        }
    });
    row().key("generator-services").gap(8.0).children(choices)
}

fn connect_step(look: &Look, main: &Main, wizard: &Wizard, layer: &mut Vec<El>) -> Vec<El> {
    let opened = wizard.opened.as_ref();
    let mut body = Vec::new();
    if opened.is_none() {
        body.push(field(look, "Service", services(look, wizard)));
    }
    if rules::asks_address(opened, wizard.preset) {
        let address = input(
            look,
            &wizard.base_url,
            Typed::Address,
            "generator-url",
            "Base URL",
            "http://localhost:11434/v1".to_owned(),
        );
        // As the web app's `autoFocus`: the address of one's own service, else the key.
        let address = if opened.is_none() && wizard.preset.id == "custom" {
            crate::opened::opened(address, "generator-url")
        } else {
            address
        };
        body.push(field(look, "Base URL", address));
    }
    let needs = main.generator_needs_key();
    let placeholder = if main.generator_keeps_key() {
        "Stored secret, enter a new value to replace".to_owned()
    } else {
        String::new()
    };
    let key = api_key(look, main, wizard, layer, placeholder);
    let words = if needs {
        "API key"
    } else {
        "API key (optional)"
    };
    body.push(field(look, words, key));
    let placeholder = match opened {
        Some(one) => one.name(),
        None if wizard.preset.id == "custom" => "e.g. My local model".to_owned(),
        None => wizard.preset.label.to_owned(),
    };
    let name = input(
        look,
        &wizard.label,
        Typed::Name,
        "generator-name",
        "Name (optional)",
        placeholder,
    );
    body.push(field(look, "Name (optional)", name));
    let gone = main
        .generator_gone()
        .then(|| "This text generator no longer exists.".to_owned());
    for (key, words) in [
        ("generator-gone", gone),
        ("generator-error", wizard.error.clone()),
    ] {
        if let Some(words) = words {
            body.push(
                text(words.clone())
                    .key(key)
                    .role("alert")
                    .label(words)
                    .font(SMALL.lh(18.0))
                    .color(look.failed)
                    .wrap(),
            );
        }
    }
    body
}

/// The key: typed here, or read from a secret provider.
fn api_key(
    look: &Look,
    main: &Main,
    wizard: &Wizard,
    layer: &mut Vec<El>,
    placeholder: String,
) -> El {
    let sources = providers::sources(main.server_config().value());
    let committed = wizard.from.as_ref();
    let provider = wizard.source.provider(committed);
    let source = source_select(
        look,
        main,
        layer,
        &sources,
        SourceAt::Generator,
        ("generator-key-source".to_owned(), "API key"),
        provider,
    );
    let value = match provider {
        Some(provider) => {
            let one = Referenced {
                key: "generator-key".to_owned(),
                label: "API key".to_owned(),
                known: sources.iter().any(|one| one.id == provider),
                committed,
                draft: &wizard.source,
            };
            let path = input(
                look,
                &wizard.source.reference,
                Typed::Reference,
                "generator-key-reference",
                "API key reference",
                providers::placeholder(one.known).to_owned(),
            );
            reference_field(look, main, one, Some(path))
        }
        None => {
            let typed = input(
                look,
                &wizard.key,
                Typed::Key,
                "generator-key",
                "API key",
                placeholder,
            );
            if wizard.opened.is_none() && wizard.preset.id != "custom" {
                crate::opened::opened(typed, "generator-key")
            } else {
                typed
            }
        }
    };
    row()
        .key("generator-key-row")
        .gap(6.0)
        .items_start()
        .children(source)
        .child(
            col()
                .key("generator-key-value")
                .grow(1.0)
                .min_w(0.0)
                .child(value),
        )
}

/// The model a task uses, as the lists of models know it.
fn selection(held: &Task) -> ModelSelection {
    ModelSelection {
        instance_id: held.instance.clone(),
        model: held.model.clone(),
        options: Vec::new(),
    }
}

/// The model of a text task, which is this machine's alone.
pub(crate) fn task_model(key: &'static str, label: &'static str) -> Place {
    Place::new(
        format!("generator-task-{key}"),
        label,
        move |main| {
            let held = main.generator_task(key);
            task_offer(main, &held)
        },
        move |main, model| main.choose_writer_model(key, &model.instance_id, &model.model),
    )
}

fn task_offer(main: &Main, held: &Task) -> Offer {
    let chosen = (!held.model.is_empty()).then(|| selection(held));
    let catalog = main.writers(main.server_config(), Job::Writes, chosen.as_slice());
    Offer::new(catalog, chosen)
}

/// One text task: what it is for, its model, and the test of a generator's model.
fn task(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    key: &'static str,
    label: &'static str,
) -> El {
    let held = main.generator_task(key);
    let tried = main.task_test(key, &held);
    let note = match tried {
        Some(test) if !test.running => Some(match &test.error {
            Some(error) => (error.clone(), "alert", look.failed),
            None => (
                format!("{} answered. It works.", test.model),
                "status",
                look.muted,
            ),
        }),
        _ => held.follows.then(|| {
            (
                "Follows the text generation model".to_owned(),
                "note",
                look.muted,
            )
        }),
    };
    let note = note.map(|(words, role, color)| {
        text(words.clone())
            .role(role)
            .label(words)
            .font(TINY)
            .color(color)
            .wrap()
    });
    let Offer { catalog, chosen } = task_offer(main, &held);
    let picker = controls(
        look,
        main,
        layer,
        task_model(key, label),
        &catalog,
        chosen.as_ref(),
    );
    let test = held.testable.then(|| {
        let running = tried.is_some_and(|one| one.running);
        button(
            look,
            &format!("generator-test-{key}"),
            "Test",
            Variant::Secondary,
            running,
            move |main| main.test_task_model(key),
        )
        .label(format!("Test the model for {label}"))
    });
    row()
        .key(format!("generator-row-{key}"))
        .gap(8.0)
        .items_center()
        // The model goes under the words where they would have no room beside it.
        .flex_wrap()
        .child(
            col()
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(160.0)
                .gap(2.0)
                .child(text(label).font(SMALL).color(look.text).wrap())
                .children(note),
        )
        .child(col().w(200.0).children(picker))
        .child(col().w(56.0).children(test))
}

/// "Connect" and "Use it". The first can be gone back to.
fn steps(look: &Look, step: usize) -> El {
    let names = ["Connect", "Use it"];
    row()
        .key("generator-steps")
        .gap(16.0)
        .children(names.into_iter().enumerate().map(|(at, name)| {
            let current = at == step;
            let one = el()
                .key(format!("generator-step-{at}"))
                .role("button")
                .focusable(at <= step)
                .label(name)
                .checked(current)
                .child(
                    text(name)
                        .font(SMALL_MEDIUM)
                        .color(if current { look.text } else { look.muted })
                        .a11y_hidden(),
                );
            if at < step {
                one.on_press(|app: &mut App| press(app, Main::generator_back))
            } else {
                one.aria_disabled(at > step)
            }
        }))
}

fn wizard(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let wizard = main.generators.wizard.as_ref()?;
    let title = match &wizard.opened {
        Some(one) => format!("Edit {}", one.name()),
        None => "Add a text generator".to_owned(),
    };
    let mut layer = Vec::new();
    let body = if wizard.step == 0 {
        connect_step(look, main, wizard, &mut layer)
    } else {
        let count = wizard.count;
        let models = if count == 1 { "model" } else { "models" };
        let said = format!(
            "{} is connected and lists {count} {models}. Switch any of these to it, or keep what they use now.",
            main.generator_form_name()
        );
        std::iter::once(muted(look, said).key("generator-connected"))
            .chain(
                TASKS
                    .iter()
                    .map(|(key, label)| task(look, main, &mut layer, key, label)),
            )
            .collect()
    };
    let footer = if wizard.step == 0 {
        let words = match (wizard.checking, &wizard.opened) {
            (true, _) => "Connecting",
            (false, Some(_)) => "Save and continue",
            (false, None) => "Connect",
        };
        row()
            .key("generator-footer")
            .gap(8.0)
            .child(el().grow(1.0))
            .child(button(
                look,
                "generator-cancel",
                "Cancel",
                Variant::Secondary,
                false,
                Main::close_generator_form,
            ))
            .child(button(
                look,
                "generator-connect",
                words,
                Variant::Default,
                !main.can_connect_generator(),
                Main::connect_generator,
            ))
    } else {
        row()
            .key("generator-footer-use")
            .gap(8.0)
            .child(button(
                look,
                "generator-back",
                "Back",
                Variant::Ghost,
                false,
                Main::generator_back,
            ))
            .child(el().grow(1.0))
            .child(
                button(
                    look,
                    "generator-done",
                    "Done",
                    Variant::Default,
                    false,
                    Main::close_generator_form,
                )
                .autofocus(),
            )
    };
    let fields = col()
        .key(format!("generator-body-{}", wizard.step))
        .shrink()
        .min_h(0.0)
        .gap(10.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(body);
    // What is checked is what is saved: nothing of it changes until the answer.
    let fields = if wizard.checking {
        fields.aria_disabled(true).read_only(true).opacity(0.6)
    } else {
        fields
    };
    let dialog = panel(look, "generator-dialog", title.clone(), 560.0)
        .max_h((window.1 - 80.0).max(320.0))
        .modal(false, |app: &mut App| {
            press(app, Main::close_generator_form);
        })
        .child(text(title).font(TITLE).color(look.text))
        .child(muted(
            look,
            "Writes thread titles, commit messages, and other short text without starting a coding agent. Your API key is stored on this environment.",
        ))
        .child(steps(look, wizard.step))
        .child(fields)
        .child(footer);
    Some(over("generator-overlay", dialog, layer))
}

/// The question before a generator goes.
fn question(look: &Look, main: &Main) -> Option<El> {
    let asking = main.generators.removing.as_ref()?;
    let title = format!("Remove {}?", asking.name);
    let said = format!(
        "This deletes the API key stored on {}. Anything set to use this generator falls back to the text generation model.",
        main.generators_server()
    );
    let card = panel(look, "remove-generator", title.clone(), 420.0)
        .role("alertdialog")
        .gap(6.0)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.generator_question_shown(tx.clock());
            }
        })
        .modal(false, |app: &mut App| {
            press(app, Main::keep_generator);
        })
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(muted(look, said))
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    button(
                        look,
                        "generator-keep",
                        "Cancel",
                        Variant::Secondary,
                        false,
                        Main::keep_generator,
                    )
                    .autofocus()
                    .press_on_return(),
                )
                .child(
                    Button::new("Remove")
                        .variant(Variant::DestructiveOutline)
                        .size(Size::Xs)
                        .build(look.paint())
                        .on_press(|app: &mut App, tx: &mut Tx| {
                            if let Some(main) = app.main_mut() {
                                main.remove_generator(tx.clock(), tx.double_click_interval());
                            }
                        })
                        .key("generator-remove-confirm")
                        .press_on_return(),
                ),
        );
    Some(over("remove-generator-overlay", card, Vec::new()))
}

/// A generator's models, with a refresh that asks the API again.
fn models(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let viewing = main.generators.viewing.as_ref()?;
    let one = main
        .generators()
        .into_iter()
        .find(|one| one.id == viewing.id)?;
    let name = one.name();
    let title = format!("{name} models");
    let list = main.generator_models(&viewing.id);
    let said = match list {
        Some(List::Ready(all)) => {
            let count = all.len();
            let models = if count == 1 { "model" } else { "models" };
            format!("{count} {models} available. Pick one in a text generation model picker.")
        }
        Some(List::Failed(_)) => "The model list couldn't load.".to_owned(),
        _ => "Loading the model list.".to_owned(),
    };
    let mut body = Vec::new();
    match list {
        Some(List::Failed(error)) => body.push(
            text(error.clone())
                .key("generator-models-error")
                .role("alert")
                .label(error.clone())
                .font(SMALL.lh(18.0))
                .color(look.failed)
                .wrap(),
        ),
        Some(List::Ready(all)) => {
            if all.len() > 8 {
                let search = TextInput::new(&viewing.filter)
                    .label("Search models")
                    .placeholder("Search models")
                    .width(None)
                    .height(30.0)
                    .text_style(SMALL)
                    .on_edit(|app: &mut App| lens(app, Typed::Filter))
                    .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
                        if event.key != Key::Escape {
                            return false;
                        }
                        let filter = lens(app, Typed::Filter);
                        if filter.text.is_empty() {
                            return false;
                        }
                        *filter = TextEdit::new("");
                        true
                    })
                    .build(&look.kit)
                    .key("generator-models-filter");
                // The list comes after the view opened, so this is not the view's first focus.
                body.push(crate::opened::opened(search, "generator-models-filter"));
            }
            let shown = rules::search(all, &viewing.filter.text);
            if shown.is_empty() {
                body.push(muted(look, "No models match.").key("generator-models-none"));
            } else {
                let rows = shown.into_iter().map(|model| {
                    let other = (model.name != model.id).then(|| {
                        text(model.id.clone())
                            .font(TINY)
                            .color(look.muted)
                            .truncate()
                    });
                    col()
                        .key(format!("generator-model-{}", model.id))
                        .role("listitem")
                        .label(model.name.clone())
                        .px(12.0)
                        .py(6.0)
                        .gap(2.0)
                        .child(
                            text(model.name.clone())
                                .font(SMALL)
                                .color(look.text)
                                .truncate(),
                        )
                        .children(other)
                });
                body.push(
                    col()
                        .key("generator-models-list")
                        .role("list")
                        .label("Models")
                        .max_h((window.1 - 320.0).clamp(160.0, 320.0))
                        .min_h(0.0)
                        .radius(values::ROW_CARD)
                        .border(1.0, look.line)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .children(rows),
                );
            }
        }
        _ => {}
    }
    let footer = row()
        .key("generator-models-footer")
        .gap(8.0)
        .child(button(
            look,
            "generator-refresh",
            "Refresh",
            Variant::Secondary,
            viewing.refreshing,
            Main::refresh_generator_models,
        ))
        .child(el().grow(1.0))
        .child(button(
            look,
            "generator-models-done",
            "Done",
            Variant::Default,
            false,
            Main::close_generator_models,
        ));
    let dialog = panel(look, "generator-models-dialog", title.clone(), 440.0)
        .modal(false, |app: &mut App| {
            press(app, Main::close_generator_models);
        })
        .child(text(title).font(TITLE).color(look.text).wrap())
        .child(muted(look, said))
        .children(body)
        .child(footer);
    Some(over("generator-models-overlay", dialog, Vec::new()))
}

/// Over the settings.
pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    if main.providers_read_only() {
        return Vec::new();
    }
    wizard(look, main, window)
        .into_iter()
        .chain(question(look, main))
        .chain(models(look, main, window))
        .collect()
}

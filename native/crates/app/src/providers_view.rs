//! Providers: several accounts, keys and variables, models, installing and updating: what is drawn.
//! So far: the fields of the shown instance, the wizard that adds one and the question before one
//! is removed. The list of models is `provider_models_view`'s. Words and order are those of the web app's `ProviderInstanceCard` and
//! `AddProviderInstanceDialog`.

use rune::{Color, El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{ButtonVariant, ColorPicker, Select, SelectOption, TextInput};
use talia_native_client::providers::{
    self as rules, Control, DRIVERS, Driver, Field, Reference, Source,
};
use talia_native_client::settings::Provider;

use crate::app::providers::{Check, Editor, RowDraft, Scope, SourceAt, SourceDraft, Text};
use crate::app::{App, Main, Screen};
use crate::icons;
use crate::look::{Look, SMALL, SMALL_MEDIUM, TINY, TINY_MEDIUM, TITLE};
use crate::settings_page::{card, heading};
use crate::sign_in_view::button;

pub(crate) fn lens(app: &mut App, scope: Scope, which: Text) -> &mut rune::TextEdit {
    match &mut app.screen {
        Screen::Main(main) => match main.provider_text_mut(scope, which) {
            Some(edit) => edit,
            None => &mut app.nowhere,
        },
        Screen::Pairing(_) => &mut app.nowhere,
    }
}

/// What a field does when its words are to be saved.
#[derive(Clone, Copy)]
enum Saves {
    Nothing,
    Name,
    Config(&'static str),
    Env(usize),
    /// The path of a secret provider.
    Reference(SourceAt),
    Variables,
    /// The wizard's label: the id follows it.
    Label,
    /// The wizard's id.
    Id,
    Arguments,
}

/// `asked` by Return or "Save", and not by leaving the field.
fn save(main: &mut Main, saves: Saves, asked: bool) {
    match saves {
        Saves::Name => main.commit_provider_name(),
        Saves::Config(key) => main.commit_config(key),
        Saves::Env(at) => main.commit_env(at),
        Saves::Arguments => main.commit_arguments(),
        Saves::Reference(at) => main.commit_reference(at),
        Saves::Variables if asked => main.save_variables(),
        Saves::Variables => {
            main.commit_variables();
        }
        Saves::Nothing | Saves::Label | Saves::Id => {}
    }
}

struct Input {
    scope: Scope,
    which: Text,
    key: String,
    label: String,
    placeholder: String,
    saves: Saves,
    secure: bool,
}

/// A field. It saves on Return, and, unless it holds a secret, when it is left.
fn input(look: &Look, main: &Main, one: Input) -> Option<El> {
    let Input {
        scope,
        which,
        key,
        label,
        placeholder,
        saves,
        secure,
    } = one;
    let edit = main.provider_text(scope, which)?;
    let mut field = TextInput::new(edit)
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| lens(app, scope, which));
    if secure {
        field = field.secure();
    }
    field = match saves {
        Saves::Label => field.on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.follow_label();
            }
        }),
        Saves::Id => field.on_change(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.typed_id();
            }
        }),
        _ => field,
    };
    let submit = move |app: &mut App, _: &mut Tx| {
        let Some(main) = app.main_mut() else { return };
        match saves {
            Saves::Label | Saves::Id => {
                let step = main.adding_provider().map_or(0, |one| one.step);
                main.go_to_step(step + 1);
            }
            other => save(main, other, true),
        }
    };
    field = field.on_submit(submit);
    let left = matches!(
        saves,
        Saves::Name | Saves::Config(_) | Saves::Variables | Saves::Reference(_)
    );
    if !secure && left {
        field = field.on_blur(move |app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                save(main, saves, false);
            }
        });
    }
    // The server runs what these say: Escape leaves them as they were.
    if let Saves::Config(config @ ("binaryPath" | "launchArgs")) = saves {
        field = field.on_key_preview(move |app: &mut App, event: &KeyEvent, _: &mut Tx| {
            event.key == Key::Escape
                && app
                    .main_mut()
                    .is_some_and(|main| main.revert_config(config))
        });
    }
    Some(field.build(&look.kit).key(key))
}

/// A small press with a sign.
pub(crate) fn sign(
    look: &Look,
    sign: &'static rune::Icon,
    key: String,
    name: String,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    el().key(key)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name.clone())
        .help(name)
        .hover_fill(look.hover)
        .child(icon(sign, 13.0).color(look.muted))
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

/// A row of a card: what it is and means, and its control below.
pub(crate) fn line(look: &Look, title: &str, about: &str, control: El) -> El {
    let about = (!about.is_empty()).then(|| {
        text(about.to_owned())
            .font(SMALL.lh(18.0))
            .color(look.muted)
            .wrap()
    });
    col()
        // Rows come and go above each other; what is typed in one stays with it.
        .key(format!("provider-row-{title}"))
        .px(16.0)
        .py(12.0)
        .gap(6.0)
        .child(text(title.to_owned()).font(TITLE).color(look.text))
        .children(about)
        .child(control)
}

fn choice(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    scope: Scope,
    field: &'static Field,
    current: &str,
    options: &'static [(&'static str, &'static str)],
) -> El {
    let key = field.key;
    let id = match scope {
        Scope::Detail => format!("provider-config-{key}"),
        Scope::Add => format!("add-config-{key}"),
    };
    let entries: Vec<SelectOption> = options
        .iter()
        .map(|(value, label)| SelectOption::new(*value, *label))
        .collect();
    Select::options(id, entries)
        .label(field.label)
        .current(Some(current))
        .open(main.open_select() == Some((scope, key)))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_select(scope, key);
            }
        })
        .on_close(move |app: &mut App| {
            if let Some(main) = app.main_mut()
                && main.open_select() == Some((scope, key))
            {
                main.toggle_select(scope, key);
            }
        })
        .on_choose(move |app: &mut App, value, _| {
            if let Some(main) = app.main_mut() {
                main.choose_config(scope, key, value);
            }
        })
        .build(&look.kit, layer)
}

/// The press that takes a saved secret away: its key, its name and what it does.
struct Clear {
    key: String,
    name: String,
    press: Box<dyn Fn(&mut Main)>,
}

/// A secret that may be saved: its field, "Save" while something is typed, and clearing it.
fn secret_field(look: &Look, main: &Main, one: Input, saved: bool, clear: Option<Clear>) -> El {
    let scope = one.scope;
    let saves = one.saves;
    let typed = main
        .provider_text(scope, one.which)
        .is_some_and(|edit| !edit.text.is_empty());
    let save_key = format!("{}-save", one.key);
    let save_name = format!("Save {}", one.label);
    let placeholder = if saved {
        "Stored secret, enter a new value to replace".to_owned()
    } else {
        one.placeholder.clone()
    };
    let field = input(
        look,
        main,
        Input {
            placeholder,
            secure: true,
            ..one
        },
    );
    let store = (typed && scope == Scope::Detail).then(|| {
        button(
            look,
            &save_key,
            "Save",
            ButtonVariant::Neutral,
            false,
            move |main| {
                save(main, saves, true);
            },
        )
        .label(save_name)
    });
    let clear = clear
        .filter(|_| saved)
        .map(|one| sign(look, &icons::CLOSE, one.key, one.name, one.press));
    row()
        .gap(8.0)
        .items_center()
        .child(col().grow(1.0).min_w(0.0).children(field))
        .children(store)
        .children(clear)
}

/// The rows of a driver's configuration, for the shown instance or the wizard's.
fn config_rows(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    scope: Scope,
    driver: &'static Driver,
    entry: &serde_json::Map<String, serde_json::Value>,
) -> Vec<El> {
    let prefix = match scope {
        Scope::Detail => "provider",
        Scope::Add => "add",
    };
    let mut rows = Vec::new();
    for field in rules::visible(driver, entry) {
        let key = field.key;
        let at = Input {
            scope,
            which: Text::Config(key),
            key: format!("{prefix}-config-{key}"),
            label: field.label.to_owned(),
            placeholder: field.placeholder.to_owned(),
            saves: match scope {
                Scope::Detail => Saves::Config(key),
                Scope::Add => Saves::Nothing,
            },
            secure: false,
        };
        let control = match field.control {
            Control::Select(options) => {
                let current = rules::selected(entry, field);
                choice(look, main, layer, scope, field, current, options)
            }
            Control::Secret => {
                let saved = scope == Scope::Detail && !rules::config_value(entry, key).is_empty();
                let clear: Box<dyn Fn(&mut Main)> = Box::new(move |main| main.clear_config(key));
                secret_field(
                    look,
                    main,
                    Input {
                        placeholder: if field.placeholder.is_empty() {
                            "Not set".to_owned()
                        } else {
                            field.placeholder.to_owned()
                        },
                        ..at
                    },
                    saved,
                    Some(Clear {
                        key: format!("{prefix}-clear-{key}"),
                        name: format!("Clear {}", field.label),
                        press: clear,
                    }),
                )
            }
            Control::Text => {
                let Some(field) = input(look, main, at) else {
                    continue;
                };
                field
            }
        };
        let control = if key == "autoCompactWindow" {
            window_control(look, main, scope, control)
        } else {
            control
        };
        rows.push(line(look, field.label, &about(field), control));
    }
    rows
}

/// "Arguments" of a local command, one to a row.
fn arguments(look: &Look, main: &Main, scope: Scope, typed: &[(u64, TextEdit)]) -> El {
    let prefix = match scope {
        Scope::Detail => "provider",
        Scope::Add => "add",
    };
    let rows: Vec<El> = typed
        .iter()
        .enumerate()
        .filter_map(|(at, &(id, _))| {
            let number = at + 1;
            let field = input(
                look,
                main,
                Input {
                    scope,
                    which: Text::Argument(id),
                    key: format!("{prefix}-arg-{id}"),
                    label: format!("Argument {number}"),
                    placeholder: String::new(),
                    saves: match scope {
                        Scope::Detail => Saves::Arguments,
                        Scope::Add => Saves::Nothing,
                    },
                    secure: false,
                },
            )?;
            let remove = sign(
                look,
                &icons::CLOSE,
                format!("{prefix}-arg-remove-{id}"),
                format!("Remove argument {number}"),
                Box::new(move |main: &mut Main| main.remove_argument(scope, id)),
            );
            let row = row()
                .key(format!("{prefix}-arg-row-{id}"))
                .gap(8.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).child(field))
                .child(remove);
            Some(row)
        })
        .collect();
    let add = button(
        look,
        &format!("{prefix}-arg-add"),
        "Add argument",
        ButtonVariant::Neutral,
        false,
        move |main| main.add_argument(scope),
    );
    let control = col().gap(6.0).children(rows).child(row().child(add));
    let about =
        "One literal argument per row, in launch order. The server runs the program with them.";
    line(look, "Arguments", about, control)
}

/// What a field's description says, with who runs what is typed.
fn about(field: &Field) -> String {
    let runs = match field.key {
        "binaryPath" => " The server runs this program.",
        "launchArgs" => " The server runs the program with them.",
        "commandPath" => " The server runs this program.",
        _ => "",
    };
    format!("{}{runs}", field.about)
}

/// The field, and why what it holds is not saved.
fn window_control(look: &Look, main: &Main, scope: Scope, field: El) -> El {
    let typed = main.provider_text(scope, Text::Config("autoCompactWindow"));
    let wrong = typed.is_some_and(|edit| !rules::is_window(edit.text.trim()));
    let why = wrong.then(|| {
        text("Not saved: a whole number from 100000 to 1000000, without commas.")
            .key("provider-window-error")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    col().gap(6.0).child(field).children(why)
}

fn swatch(look: &Look, value: &str) -> El {
    let color = rune_kit::Hsv::from_hex(value).map(rune_kit::Hsv::to_color);
    let dot = el().size(16.0, 16.0).radius(5.0);
    match color {
        Some(color) => dot.fill(color),
        None => dot.border(1.0, look.line),
    }
}

/// The accent colour's button, and its picker while that is open.
fn colour(look: &Look, main: &Main, scope: Scope, name: &str) -> Option<(El, Option<El>)> {
    let colour = match scope {
        Scope::Detail => &main.provider_editor()?.colour,
        Scope::Add => &main.adding_provider()?.draft().colour,
    };
    let prefix = match scope {
        Scope::Detail => "provider",
        Scope::Add => "add",
    };
    let has = !colour.value.is_empty();
    let verb = if has { "Change" } else { "Add" };
    let opener = el()
        .key(format!("{prefix}-colour"))
        .size(30.0, 30.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .expanded(colour.open)
        .label(format!("{verb} accent color for {name}"))
        .hover_fill(look.hover);
    let opener = if has {
        opener.child(swatch(look, &colour.value))
    } else {
        opener.child(icon(&icons::PLUS, 13.0).color(look.muted))
    }
    .on_press(move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.toggle_colour(scope);
        }
    });
    let hsv = colour.hsv;
    let picker = colour.open.then(|| {
        let picker = ColorPicker::new(hsv)
            .label("Accent color")
            .size(224.0, 120.0)
            .hex_field(&colour.hex, move |app: &mut App| {
                lens(app, scope, Text::Hex)
            })
            .on_change(move |app: &mut App, hsv, _| {
                if let Some(main) = app.main_mut() {
                    main.colour_moved(scope, hsv);
                }
            })
            .on_commit(move |app: &mut App, hsv, _| {
                if let Some(main) = app.main_mut() {
                    main.commit_colour(scope, Some(hsv));
                }
            })
            .build(&look.kit)
            .key(format!("{prefix}-colour-picker"));
        let act = if has {
            button(
                look,
                &format!("{prefix}-colour-clear"),
                "Clear color",
                ButtonVariant::Ghost,
                false,
                move |main| {
                    main.commit_colour(scope, None);
                },
            )
        } else {
            button(
                look,
                &format!("{prefix}-colour-add"),
                "Add color",
                ButtonVariant::Neutral,
                false,
                move |main| {
                    main.commit_colour(scope, Some(hsv));
                },
            )
        };
        col()
            .key(format!("{prefix}-colour-panel"))
            .gap(8.0)
            .items_start()
            .child(picker)
            .child(act)
    });
    Some((opener, picker))
}

/// "Display name", with the accent colour, as a row of the status card.
pub(crate) fn name_row(look: &Look, main: &Main, one: &Provider) -> Option<El> {
    main.provider_editor()
        .filter(|editor| editor.instance == one.instance)?;
    let driver = rules::driver(&one.driver);
    let field = input(
        look,
        main,
        Input {
            scope: Scope::Detail,
            which: Text::Name,
            key: "provider-name".to_owned(),
            label: "Display name".to_owned(),
            placeholder: driver.map_or("Instance label", |one| one.label).to_owned(),
            saves: Saves::Name,
            secure: false,
        },
    )?;
    let (opener, picker) = colour(look, main, Scope::Detail, &one.name)?;
    let control = col()
        .gap(10.0)
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(opener)
                .child(col().grow(1.0).min_w(0.0).child(field)),
        )
        .children(picker);
    Some(line(look, "Display name", "", control))
}

/// Deleting an instance, or setting a driver's own back to how it began.
pub(crate) fn actions(look: &Look, main: &Main, one: &Provider) -> Option<El> {
    if main.removing_provider(&one.instance) {
        return None;
    }
    let (instance, driver) = (one.instance.clone(), one.driver.clone());
    if one.instance != one.driver {
        let name = format!("Delete instance {instance}");
        return Some(sign(
            look,
            &icons::TRASH,
            "provider-delete".to_owned(),
            name,
            move |main| {
                main.ask_remove_provider(&instance, &driver, false);
            },
        ));
    }
    if !rules::is_saved(main.server_config(), &one.instance) {
        return None;
    }
    let label = rules::driver(&one.driver).map_or(one.driver.as_str(), |one| one.label);
    let name = format!("Reset {label} provider settings to default");
    Some(sign(
        look,
        &icons::RESET,
        "provider-reset".to_owned(),
        name,
        move |main| {
            main.ask_remove_provider(&instance, &driver, true);
        },
    ))
}

/// What a select shows for a value typed here: no provider's id starts so.
const TYPED: &str = "__stored__";

/// "Value" or a secret provider, beside a variable; nothing where there is nothing to pick. A
/// provider that is no longer offered stays listed by its id.
fn source_select(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    sources: &[Source],
    at: SourceAt,
    // Its key, and what the variable is called.
    (key, label): (String, &str),
    provider: Option<&str>,
) -> Option<El> {
    if sources.is_empty() && provider.is_none() {
        return None;
    }
    let mut entries = vec![SelectOption::new(TYPED, "Value")];
    entries.extend(
        sources
            .iter()
            .map(|one| SelectOption::new(one.id.clone(), one.label.clone())),
    );
    if let Some(gone) = provider.filter(|id| sources.iter().all(|one| one.id != *id)) {
        entries.push(SelectOption::new(gone, gone));
    }
    let select = Select::options(key, entries)
        .label(format!("{label} source"))
        .current(Some(provider.unwrap_or(TYPED)))
        .open(main.open_source() == Some(at))
        .on_toggle(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.toggle_source(at);
            }
        })
        .on_close(move |app: &mut App| {
            if let Some(main) = app.main_mut()
                && main.open_source() == Some(at)
            {
                main.toggle_source(at);
            }
        })
        .on_choose(move |app: &mut App, value, _| {
            let provider = (value != TYPED).then(|| value.to_owned());
            if let Some(main) = app.main_mut() {
                main.choose_variable_source(at, provider);
            }
        })
        .build(&look.kit, layer);
    Some(col().h(30.0).center().child(select))
}

/// One variable that is read from a provider, as it is drawn.
struct Referenced<'a> {
    at: SourceAt,
    which: Text,
    key: String,
    label: String,
    /// The provider is one that can be picked.
    known: bool,
    committed: Option<&'a Reference>,
    draft: &'a SourceDraft,
}

/// The field of a path, with the check of it and what is wrong with it.
fn reference_field(look: &Look, main: &Main, one: Referenced) -> El {
    let label = one.label;
    let field = input(
        look,
        main,
        Input {
            scope: Scope::Detail,
            which: one.which,
            key: format!("{}-reference", one.key),
            label: format!("{label} reference"),
            placeholder: rules::placeholder(one.known).to_owned(),
            saves: Saves::Reference(one.at),
            secure: false,
        },
    )
    .map(|field| field.invalid(one.draft.invalid));
    // Only a path that is saved, and is what the field shows, can be checked.
    let check = one
        .committed
        .filter(|_| one.draft.picked.is_none() && !one.draft.invalid)
        .filter(|_| rules::can_check(main.server_config().value()))
        .map(|reference| check_button(look, main, format!("{}-check", one.key), &label, reference));
    let wrong = one.draft.invalid.then(|| {
        text(rules::invalid_words(one.known))
            .key(format!("{}-wrong", one.key))
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    });
    col()
        .gap(4.0)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).children(field))
                .children(check),
        )
        .children(wrong)
}

fn check_button(look: &Look, main: &Main, key: String, label: &str, reference: &Reference) -> El {
    let name = format!("Check {label}");
    let (sign, color, words, name) = match main.secret_check(reference) {
        None => (
            &icons::SYNC,
            look.muted,
            "Check that the secret resolves",
            name,
        ),
        Some(Check::Checking) => (&icons::SYNC, look.faint, "Checking the secret", name),
        Some(Check::Resolved) => (
            &icons::CHECK,
            look.done,
            "Secret resolved",
            format!("{name} resolved"),
        ),
        Some(Check::Failed(detail)) => (
            &icons::WARNING,
            look.failed,
            detail.as_str(),
            format!("{name} failed: {detail}"),
        ),
    };
    let button = el()
        .key(key)
        .size(24.0, 24.0)
        .radius(6.0)
        .center()
        .role("button")
        .focusable(true)
        .label(name)
        .help(words.to_owned())
        .child(icon(sign, 13.0).color(color));
    if matches!(main.secret_check(reference), Some(Check::Checking)) {
        return button.disabled(true);
    }
    let reference = reference.clone();
    button
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.check_secret(&reference);
            }
        })
}

fn variable_row(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    sources: &[Source],
    row_draft: &RowDraft,
    number: usize,
) -> El {
    let id = row_draft.id;
    let saved = row_draft.saved.as_ref();
    // Also one that is on its way: it can be neither renamed nor unmasked.
    let saved_secret = saved.is_some_and(|one| one.saved_secret);
    let committed = row_draft.from.as_ref();
    let provider = row_draft.source.provider(committed);
    let name = row_draft.name.text.trim();
    let called = if name.is_empty() {
        number.to_string()
    } else {
        name.to_owned()
    };
    let name_field = if saved_secret {
        Some(
            text(name.to_owned())
                .key(format!("provider-var-name-{id}"))
                .label(format!("Environment variable name {number}"))
                .font(SMALL.mono())
                .color(look.text)
                .truncate(),
        )
    } else {
        input(
            look,
            main,
            Input {
                scope: Scope::Detail,
                which: Text::RowName(id),
                key: format!("provider-var-name-{id}"),
                label: format!("Environment variable name {number}"),
                placeholder: "VARIABLE_NAME".to_owned(),
                saves: Saves::Variables,
                secure: false,
            },
        )
        .map(|field| field.invalid(!saved_secret && row_draft.blocks()))
    };
    let called_value = format!("Environment variable value {number}");
    let source = row_draft.sensitive.then(|| {
        source_select(
            look,
            main,
            layer,
            sources,
            SourceAt::Row(id),
            (format!("provider-var-source-{id}"), &called_value),
            provider,
        )
    });
    let value = Input {
        scope: Scope::Detail,
        which: Text::RowValue(id),
        key: format!("provider-var-value-{id}"),
        label: called_value.clone(),
        placeholder: "value".to_owned(),
        saves: Saves::Variables,
        secure: false,
    };
    let value = if let Some(provider) = provider {
        let referenced = Referenced {
            at: SourceAt::Row(id),
            which: Text::RowRef(id),
            key: format!("provider-var-{id}"),
            label: called_value,
            known: sources.iter().any(|one| one.id == provider),
            committed,
            draft: &row_draft.source,
        };
        reference_field(look, main, referenced)
    } else if row_draft.sensitive {
        secret_field(look, main, value, row_draft.stored, None)
    } else {
        // In a row as a secret is, so that the lock does not move the field.
        row().child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .children(input(look, main, value)),
        )
    };
    let sensitive = row_draft.sensitive;
    let lock = committed.is_none().then(|| {
        let words = if sensitive {
            "Sensitive, stored separately"
        } else {
            "Plain text"
        };
        let sign = if sensitive {
            &icons::LOCK
        } else {
            &icons::LOCK_OPEN
        };
        let lock = el()
            .key(format!("provider-var-sensitive-{id}"))
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .role("button")
            .focusable(true)
            .checked(sensitive)
            .label(format!("Mark environment variable {called} as sensitive"))
            .help(words)
            .child(icon(sign, 13.0).color(look.muted));
        if saved_secret {
            lock.disabled(true)
        } else {
            lock.hover_fill(look.hover).on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.toggle_sensitive(id);
                }
            })
        }
    });
    let remove = sign(
        look,
        &icons::CLOSE,
        format!("provider-var-remove-{id}"),
        format!("Remove environment variable {called}"),
        move |main| main.remove_variable(id),
    );
    col()
        .key(format!("provider-var-{id}"))
        .padding(8.0)
        .gap(6.0)
        .radius(8.0)
        .fill(look.strip)
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(col().grow(1.0).min_w(0.0).children(name_field))
                .children(source.flatten())
                .child(remove),
        )
        .child(
            row()
                .gap(6.0)
                .items_start()
                .child(col().grow(1.0).min_w(0.0).child(value))
                .children(lock),
        )
}

fn variables(
    look: &Look,
    main: &Main,
    layer: &mut Vec<El>,
    sources: &[Source],
    editor: &Editor,
) -> El {
    let rows: Vec<El> = editor
        .rows
        .iter()
        .enumerate()
        .map(|(index, one)| variable_row(look, main, layer, sources, one, index + 1))
        .collect();
    let add = button(
        look,
        "provider-var-add",
        "Add variable",
        ButtonVariant::Neutral,
        false,
        Main::add_variable,
    );
    let redacted = editor.rows.iter().any(|one| one.stored);
    let note = (!rows.is_empty()).then(|| {
        let words = if redacted {
            "Sensitive values are stored separately and never returned to the app. Enter a new value to rename a saved one or make it plain text."
        } else {
            "Sensitive values are stored separately and never returned to the app."
        };
        text(words).font(TINY).color(look.muted).wrap()
    });
    let head = row()
        .gap(12.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(text("Variables").font(TITLE).color(look.text))
                .child(
                    text("API keys, base URLs, and other per-instance CLI settings.")
                        .font(SMALL.lh(18.0))
                        .color(look.muted)
                        .wrap(),
                ),
        )
        .child(add);
    col()
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .child(head)
        .children(rows)
        .children(note)
}

/// "Setup", "Runtime", "Environment" and "Models" of the shown instance.
pub(crate) fn sections(look: &Look, main: &Main, layer: &mut Vec<El>, one: &Provider) -> Vec<El> {
    let Some(editor) = main
        .provider_editor()
        .filter(|editor| editor.instance == one.instance)
    else {
        return Vec::new();
    };
    let driver = rules::driver(&one.driver);
    let entry = main.provider_entry(&one.instance, &one.driver);
    let section = |key: &str, title: &str, rows: Vec<El>| {
        col()
            .key(key.to_owned())
            .gap(6.0)
            .child(heading(look, title))
            .child(card(look, rows))
    };
    let mut sections = Vec::new();
    let env = driver.map_or(&[] as &[rules::EnvField], |one| one.env);
    let sources = rules::sources(main.server_config().value());
    let setup: Vec<El> = env
        .iter()
        .enumerate()
        .map(|(at, field)| {
            let saved = rules::variable(&entry, field.name);
            let clear: Box<dyn Fn(&mut Main)> = Box::new(move |main| main.clear_env(at));
            let clear = Clear {
                key: format!("provider-env-clear-{}", field.name),
                name: format!("Clear {}", field.label),
                press: clear,
            };
            let committed = saved.as_ref().and_then(|one| one.from.as_ref());
            let draft = editor.env_sources.get(at);
            let provider = draft.and_then(|one| one.provider(committed));
            let source = source_select(
                look,
                main,
                layer,
                &sources,
                SourceAt::Env(at),
                (format!("provider-env-source-{}", field.name), field.label),
                provider,
            );
            let value = match (provider, draft) {
                (Some(provider), Some(draft)) => {
                    let referenced = Referenced {
                        at: SourceAt::Env(at),
                        which: Text::EnvRef(at),
                        key: format!("provider-env-{}", field.name),
                        label: field.label.to_owned(),
                        known: sources.iter().any(|one| one.id == provider),
                        committed,
                        draft,
                    };
                    let taken = saved
                        .is_some()
                        .then(|| sign(look, &icons::CLOSE, clear.key, clear.name, clear.press));
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .child(reference_field(look, main, referenced)),
                        )
                        .children(taken)
                }
                _ => secret_field(
                    look,
                    main,
                    Input {
                        scope: Scope::Detail,
                        which: Text::Env(at),
                        key: format!("provider-env-{}", field.name),
                        label: field.label.to_owned(),
                        placeholder: field.placeholder.to_owned(),
                        saves: Saves::Env(at),
                        secure: true,
                    },
                    saved.as_ref().is_some_and(|one| one.saved_secret),
                    Some(clear),
                ),
            };
            let control = row().gap(6.0).items_start().children(source).child(
                col()
                    .key(format!("provider-env-value-{}", field.name))
                    .grow(1.0)
                    .min_w(0.0)
                    .child(value),
            );
            line(look, field.label, field.about, control)
        })
        .collect();
    // What installs the program comes before what it is set up with.
    let kind = driver.map_or("", |driver| driver.kind);
    let mut setup_rows = crate::provider_setup_view::rows(look, main, &one.instance, kind);
    setup_rows.extend(setup);
    if !setup_rows.is_empty() {
        sections.push(section("provider-setup", "Setup", setup_rows));
    }
    if let Some(driver) = driver {
        // A Codex the server runs has nothing to set up here, only to be read.
        let rows = if driver.kind == "codex" && main.codex_is_managed(&one.instance) {
            crate::codex_setup_view::runtime(look, main, &one.instance)
        } else {
            let mut rows = config_rows(look, main, layer, Scope::Detail, driver, &entry);
            if rules::is_local(driver, &entry) {
                rows.push(arguments(look, main, Scope::Detail, &editor.arguments));
            }
            rows
        };
        if !rows.is_empty() {
            sections.push(section("provider-runtime", "Runtime", rows));
        }
    }
    sections.push(section(
        "provider-environment",
        "Environment",
        vec![variables(look, main, layer, &sources, editor)],
    ));
    sections.extend(crate::provider_models_view::section(look, main, layer, one));
    sections
}

/// The "Add provider" press beside the page's title.
pub(crate) fn add_button(look: &Look) -> El {
    button(
        look,
        "add-provider",
        "Add provider",
        ButtonVariant::Neutral,
        false,
        Main::open_add_provider,
    )
}

fn driver_option(look: &Look, driver: &'static Driver, chosen: bool) -> El {
    let badge = driver
        .badge
        .map(|badge| text(badge).font(TINY_MEDIUM).color(look.waiting));
    let color = if driver.kind == "claudeAgent" {
        look.claude
    } else {
        look.muted
    };
    let sign = if driver.kind == "claudeAgent" {
        &icons::CLAUDE
    } else {
        &icons::AGENT
    };
    let option = row()
        .key(format!("add-driver-{}", driver.kind))
        .role("radio")
        .focusable(true)
        .checked(chosen)
        .label(driver.label)
        .h(42.0)
        .w(166.0)
        .px(10.0)
        .gap(8.0)
        .radius(10.0)
        .items_center()
        .border(1.0, if chosen { look.text } else { look.line })
        .hover_fill(look.hover)
        .child(icon(sign, 15.0).color(color))
        .child(
            text(driver.label)
                .font(SMALL_MEDIUM)
                .color(look.text)
                .truncate()
                .grow(1.0),
        )
        .children(badge)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.choose_driver(driver);
            }
        });
    if chosen {
        option.fill(look.hover)
    } else {
        option
    }
}

fn grid(look: &Look, featured: bool, chosen: &str) -> El {
    let options: Vec<&'static Driver> = DRIVERS
        .iter()
        .filter(|one| one.featured == featured)
        .collect();
    col()
        .role("radiogroup")
        .gap(8.0)
        .children(options.chunks(3).map(|line| {
            row().gap(8.0).children(
                line.iter()
                    .map(|one| driver_option(look, one, one.kind == chosen)),
            )
        }))
}

/// Shown while adding a Claude or Codex account when one is signed in already.
pub(crate) fn several_accounts(look: &Look, main: &Main, driver: &str) -> Option<El> {
    let name = match driver {
        "codex" => "Codex",
        "claudeAgent" => "Claude",
        _ => return None,
    };
    let signed_in = talia_native_client::settings::providers(main.server_config())
        .iter()
        .any(|one| one.driver == driver && one.headline == "Authenticated");
    signed_in.then(|| {
        row()
            .key("add-several")
            .role("note")
            .padding(10.0)
            .gap(8.0)
            .radius(8.0)
            .fill(look.strip)
            .child(icon(&icons::INFO, 14.0).color(look.muted))
            .child(
                text(format!(
                    "We do not recommend managing multiple {name} accounts in talia."
                ))
                .font(SMALL)
                .color(look.muted)
                .wrap()
                .grow(1.0),
            )
    })
}

fn steps(look: &Look, main: &Main) -> El {
    let Some(adding) = main.adding_provider() else {
        return row();
    };
    let driver = adding.driver();
    let label = adding.draft().label.text.trim();
    let preview = if label.is_empty() {
        format!("{} Workspace", driver.label)
    } else {
        label.to_owned()
    };
    let of_registry = adding.of_registry();
    let local = adding.of_local_command();
    let entry = adding.entry();
    let chosen = if local {
        Some("Local ACP command".to_owned())
    } else if !of_registry {
        Some(driver.label.to_owned())
    } else if adding.manual {
        let typed = rules::config_value(&entry, "agentId");
        (!typed.is_empty()).then(|| typed.to_owned())
    } else {
        let agent = adding.registry.picked.as_ref();
        agent.map(|agent| agent.name.clone())
    };
    let summaries = [chosen, Some(preview), None];
    let last = if of_registry { "Sign in" } else { "Config" };
    // An installed program is added from the identity: there is nothing to sign in to here.
    let names: &[&str] = if local {
        &["Provider", "Identity"]
    } else {
        &["Provider", "Identity", last]
    };
    row()
        .key("add-steps")
        .gap(16.0)
        .children(
            names
                .iter()
                .zip(summaries)
                .enumerate()
                .map(|(at, (name, summary))| {
                    let current = at == adding.step;
                    let shown = summary.filter(|_| at < adding.step);
                    col()
                        .key(format!("add-step-{at}"))
                        .role("button")
                        .focusable(true)
                        .label(*name)
                        .checked(current)
                        .gap(2.0)
                        .child(
                            text(format!("{} {name}", at + 1))
                                .font(SMALL_MEDIUM)
                                .color(if current { look.text } else { look.muted }),
                        )
                        .children(shown.map(|words| text(words).font(TINY).color(look.muted)))
                        .on_press(move |app: &mut App| {
                            if let Some(main) = app.main_mut() {
                                main.go_to_step(at);
                            }
                        })
                }),
        )
}

/// "Enter manually" and "Local ACP command": the agent's settings in the search's place.
fn manual_agent(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    let Some(adding) = main.adding_provider() else {
        return Vec::new();
    };
    let local = adding.of_local_command();
    let (title, about) = if local {
        let environment = main.server_config().value()["environment"]["label"].as_str();
        let environment = environment.unwrap_or("this server");
        let about = format!("Run an installed ACP executable on {environment}.");
        ("Local ACP command", about)
    } else {
        let about = "Enter an official registry ID and any local executable or auth override.";
        ("Enter manually", about.to_owned())
    };
    let back = button(
        look,
        "registry-back",
        "Search registry",
        ButtonVariant::Neutral,
        false,
        Main::search_agents,
    );
    let words = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(title).font(SMALL_MEDIUM).color(look.text))
        .child(text(about).font(TINY).color(look.muted).wrap());
    let head = row()
        .key("add-agent-head")
        .gap(12.0)
        .child(words)
        .child(back);
    let entry = adding.entry();
    let mut fields = config_rows(look, main, layer, Scope::Add, &rules::REGISTRY, &entry);
    if local {
        fields.push(arguments(look, main, Scope::Add, &adding.arguments));
    }
    let mut rows = vec![head, card(look, fields)];
    let error = adding.selection_error().filter(|_| adding.attempted);
    rows.extend(error.map(|words| {
        text(words)
            .key("add-agent-error")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    }));
    rows
}

fn provider_step(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    let Some(adding) = main.adding_provider() else {
        return Vec::new();
    };
    let chosen = adding.driver;
    let mut rows = vec![
        text("Provider").font(SMALL).color(look.muted),
        grid(look, true, chosen).key("add-drivers"),
    ];
    rows.extend(several_accounts(look, main, chosen));
    let more = adding.more;
    let toggle = button(
        look,
        "add-more",
        if more { "Show less" } else { "Show more" },
        ButtonVariant::Ghost,
        false,
        Main::show_more_drivers,
    )
    .expanded(more);
    // The note about several accounts comes and goes above these.
    rows.push(row().key("add-more-row").child(toggle));
    if more {
        rows.push(text("More providers").font(SMALL).color(look.muted));
        rows.push(grid(look, false, chosen).key("add-more-drivers"));
        if adding.manual && adding.of_registry() && main.registry_allowed() {
            rows.push(crate::acp_registry_view::divider(look));
            rows.extend(manual_agent(look, main, layer));
        } else {
            rows.extend(crate::acp_registry_view::search(look, main));
        }
    }
    if chosen == "codex" {
        let other = button(
            look,
            "add-chatgpt-account",
            "Connect a ChatGPT account instead",
            ButtonVariant::Ghost,
            false,
            Main::open_codex_account,
        );
        rows.push(row().key("add-chatgpt-row").child(other));
    }
    rows
}

fn identity_step(look: &Look, main: &Main) -> Vec<El> {
    let Some(adding) = main.adding_provider() else {
        return Vec::new();
    };
    let driver = adding.driver();
    let label = input(
        look,
        main,
        Input {
            scope: Scope::Add,
            which: Text::Name,
            key: "add-label".to_owned(),
            label: "Label".to_owned(),
            placeholder: "e.g. Work".to_owned(),
            saves: Saves::Label,
            secure: false,
        },
    );
    let error = main.new_id_error().filter(|_| adding.attempted);
    let id = input(
        look,
        main,
        Input {
            scope: Scope::Add,
            which: Text::Id,
            key: "add-id".to_owned(),
            label: "Instance ID".to_owned(),
            placeholder: format!("{}_work", driver.kind),
            saves: Saves::Id,
            secure: false,
        },
    )
    .map(|field| field.invalid(error.is_some()));
    let id = col().gap(6.0).children(id).children(error.map(|words| {
        text(words)
            .key("add-id-error")
            .role("alert")
            .font(TINY)
            .color(look.failed)
            .wrap()
    }));
    let name = &adding.draft().label.text;
    let name = if name.is_empty() { driver.label } else { name };
    let colour = colour(look, main, Scope::Add, name)
        .map(|(opener, picker)| col().gap(10.0).child(row().child(opener)).children(picker));
    let mut rows = Vec::new();
    rows.extend(label.map(|field| line(look, "Label", "Shown in the provider list.", field)));
    rows.push(line(
        look,
        "Instance ID",
        "Letters, digits, '-', or '_'.",
        id,
    ));
    rows.extend(colour.map(|colour| {
        line(
            look,
            "Accent color",
            "Optional marker shown in the picker.",
            colour,
        )
    }));
    let mut parts: Vec<El> = crate::acp_registry_view::picked(look, main)
        .into_iter()
        .collect();
    parts.push(card(look, rows));
    parts
}

fn config_step(look: &Look, main: &Main, layer: &mut Vec<El>) -> Vec<El> {
    let Some(adding) = main.adding_provider() else {
        return Vec::new();
    };
    let driver = adding.driver();
    let entry = adding.entry();
    let rows = config_rows(look, main, layer, Scope::Add, driver, &entry);
    if rows.is_empty() {
        let words = "This driver has no required configuration. You can add the instance now.";
        return vec![text(words).font(SMALL).color(look.muted).wrap()];
    }
    vec![card(look, rows)]
}

fn footer(look: &Look, main: &Main) -> El {
    let Some(adding) = main.adding_provider() else {
        return row();
    };
    let (step, saving) = (adding.step, adding.saving);
    let preparing = adding.registry.preparing.is_some();
    let back = if step == 0 {
        button(
            look,
            "add-cancel",
            "Cancel",
            ButtonVariant::Ghost,
            saving || preparing,
            Main::close_add_provider,
        )
    } else {
        button(
            look,
            "add-back",
            "Back",
            ButtonVariant::Neutral,
            saving,
            move |main| {
                main.go_to_step(step - 1);
            },
        )
    };
    let mut row_of = row().gap(8.0).child(back).child(el().grow(1.0));
    if step == 0 && adding.driver == "codex" {
        let wrong = main.new_id_error().is_some();
        row_of = row_of
            .child(button(
                look,
                "add-manually",
                "Configure manually",
                ButtonVariant::Neutral,
                false,
                |main| {
                    main.go_to_step(1);
                },
            ))
            .child(button(
                look,
                "add-sign-in",
                if saving {
                    "Adding..."
                } else {
                    "Sign in to Codex"
                },
                ButtonVariant::Contrast,
                saving || wrong,
                |main| main.add_provider(true),
            ));
    } else if step == 1 && adding.of_registry() && !adding.of_local_command() {
        row_of = row_of.child(button(
            look,
            "add-instance",
            if saving {
                "Adding..."
            } else {
                "Continue to sign-in"
            },
            ButtonVariant::Contrast,
            saving,
            |main| main.add_provider(true),
        ));
    } else if step < 2 && !(step == 1 && adding.of_local_command()) {
        row_of = row_of.child(button(
            look,
            "add-next",
            "Next",
            ButtonVariant::Contrast,
            preparing,
            move |main| {
                main.go_to_step(step + 1);
            },
        ));
    } else {
        row_of = row_of.child(button(
            look,
            "add-instance",
            if saving { "Adding..." } else { "Add instance" },
            ButtonVariant::Contrast,
            saving,
            |main| main.add_provider(false),
        ));
    }
    row_of
}

fn wizard(look: &Look, main: &Main, window: (f32, f32)) -> Option<El> {
    let adding = main.adding_provider()?;
    let environment = main.server_config().value()["environment"]["label"]
        .as_str()
        .unwrap_or("this server")
        .to_owned();
    let mut layer = Vec::new();
    let body = match adding.step {
        0 => provider_step(look, main, &mut layer),
        1 => identity_step(look, main),
        _ => config_step(look, main, &mut layer),
    };
    let panel = col()
        .key("add-provider-dialog")
        .role("dialog")
        .label("Add provider")
        .w(560.0)
        .max_h((window.1 - 80.0).max(320.0))
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_add_provider();
            }
        })
        .child(text("Add provider").font(TITLE).color(look.text))
        .child(
            text(format!(
                "Add an account or configure a provider on {environment}."
            ))
            .font(SMALL)
            .color(look.muted)
            .wrap(),
        )
        .child(steps(look, main))
        .child(
            col()
                .key(format!("add-body-{}", adding.step))
                .min_h(0.0)
                .gap(10.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(body),
        )
        .child(footer(look, main));
    Some(
        col()
            .key("add-provider-overlay")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(panel)
            .children(layer),
    )
}

/// The question before an instance goes.
fn question(look: &Look, main: &Main) -> Option<El> {
    let asking = main.asking_provider()?;
    let card = col()
        .key("remove-provider")
        .role("alertdialog")
        .label(asking.title.clone())
        .w(420.0)
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .on_mount(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.provider_question_shown(tx.clock());
            }
        })
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.keep_provider();
            }
        })
        .child(
            text(asking.title.clone())
                .font(TITLE)
                .color(look.text)
                .wrap(),
        )
        .child(
            text(asking.said.clone())
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .child(el().grow(1.0))
                .child(
                    button(
                        look,
                        "remove-cancel",
                        "Cancel",
                        ButtonVariant::Neutral,
                        false,
                        Main::keep_provider,
                    )
                    .autofocus()
                    .press_on_return(),
                )
                .child(
                    rune_kit::Button::new("Confirm")
                        .variant(ButtonVariant::Danger)
                        .on_press(|app: &mut App, tx: &mut Tx| {
                            if let Some(main) = app.main_mut() {
                                main.remove_provider(tx.clock(), tx.double_click_interval());
                            }
                        })
                        .build(&look.kit)
                        .key("remove-confirm")
                        .press_on_return(),
                ),
        );
    Some(
        col()
            .key("remove-provider-overlay")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}

/// Over the settings.
pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    wizard(look, main, window)
        .into_iter()
        .chain(question(look, main))
        .collect()
}

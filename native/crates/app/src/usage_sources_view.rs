//! "Usage providers" on the providers page: the hubs and endpoints whose quota is shown beside the
//! providers. Words and order are those of the web app's `UsageProviderSettings` and
//! `AddUsageLimitSourceDialog`.

use rune::{Color, El, Tx, col, el, row, text};
use rune_kit::{ButtonVariant, TextInput};
use talia_native_client::providers as sources_of;
use talia_native_client::usage_sources::{Kind, Source};

use crate::app::providers::SourceAt;
use crate::app::usage_sources::{Field, Form};
use crate::app::{App, Main, Screen};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TITLE};
use crate::secret_source_view::{Referenced, reference_field, source_select};
use crate::settings_page::{card, heading, setting};
use crate::sign_in_view::button;

fn add_button(look: &Look, key: &str, label: &str, kind: Kind) -> El {
    button(
        look,
        key,
        label,
        ButtonVariant::Neutral,
        false,
        move |main| main.open_usage_source(kind),
    )
}

fn saved(look: &Look, main: &Main, one: Source) -> El {
    let kind = one.kind.name();
    let tooltip = if one.label == one.url {
        kind.to_owned()
    } else {
        format!("{kind}\n{}", one.url)
    };
    let remove = (!main.providers_read_only()).then(|| {
        let id = one.id.clone();
        button(
            look,
            &format!("usage-source-remove-{}", one.id),
            "Remove",
            ButtonVariant::Ghost,
            false,
            move |main| main.ask_remove_usage_source(&id),
        )
        .label(format!("Remove {}", one.label))
    });
    setting(
        look,
        &one.label,
        if one.enabled { kind } else { "Disabled" },
        None,
        remove.into_iter().collect(),
    )
    .key(format!("usage-source-{}", one.id))
    .help(tooltip)
}

/// The section, once the server's settings are known.
pub(crate) fn section(look: &Look, main: &Main) -> El {
    let locked = main.providers_read_only();
    let adds = (!locked).then(|| {
        row()
            .key("add-usage-sources")
            .gap(8.0)
            .child(add_button(look, "add-usage-hub", "Add hub", Kind::Hub))
            .child(add_button(
                look,
                "add-usage-http",
                "Add HTTP source",
                Kind::Http,
            ))
    });
    let title = row()
        .items_center()
        .child(heading(look, "Usage providers").grow(1.0))
        .children(adds);
    let all = main.usage_sources();
    let rows = if all.is_empty() {
        vec![
            col()
                .key("usage-sources-empty")
                .px(16.0)
                .py(24.0)
                .gap(4.0)
                .items_center()
                .child(
                    text("No usage sources configured.")
                        .font(TITLE)
                        .color(look.text),
                )
                .child(
                    text(
                        "Add a CLIProxyAPI hub or HTTP quota source to show extra quota next to \
                         your providers.",
                    )
                    .font(SMALL.lh(18.0))
                    .color(look.muted)
                    .wrap(),
                ),
        ]
    } else {
        all.into_iter().map(|one| saved(look, main, one)).collect()
    };
    col()
        .key("usage-sources")
        .gap(8.0)
        .child(title)
        .child(card(look, rows))
}

fn input(look: &Look, form: &Form, which: Field, key: &str, label: &str, hint: &str) -> El {
    let edit = match which {
        Field::Url => &form.url,
        Field::Key => &form.key,
        Field::Path => &form.source.reference,
        Field::Label => &form.label,
    };
    let mut field = TextInput::new(edit)
        .label(label.to_owned())
        .placeholder(hint.to_owned())
        .width(None)
        .height(30.0)
        .text_style(SMALL)
        .on_edit(move |app: &mut App| match &mut app.screen {
            Screen::Main(main) => match main.usage_source_mut(which) {
                Some(edit) => edit,
                None => &mut app.nowhere,
            },
            Screen::Pairing(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.add_usage_source();
            }
        });
    if which == Field::Key {
        field = field.secure();
    }
    if which == Field::Path {
        field = field.on_blur(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.commit_reference(SourceAt::UsageKey);
            }
        });
    }
    field.build(&look.kit).key(key.to_owned())
}

fn labelled(look: &Look, label: &str, control: El) -> El {
    col()
        .key(format!("usage-field-{label}"))
        .gap(4.0)
        .child(text(label.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(control)
}

/// The key: typed here, or read from a secret provider.
fn key_field(look: &Look, main: &Main, layer: &mut Vec<El>, form: &Form, label: &str) -> El {
    let offered = sources_of::sources(main.server_config().value());
    let committed = form.reference();
    let provider = form.source.provider(committed);
    let select = source_select(
        look,
        main,
        layer,
        &offered,
        SourceAt::UsageKey,
        ("usage-key-source".to_owned(), label),
        provider,
    );
    let value = match provider {
        Some(provider) => {
            let known = offered.iter().any(|one| one.id == provider);
            let one = Referenced {
                key: "usage-key".to_owned(),
                label: label.to_owned(),
                known,
                committed,
                draft: &form.source,
            };
            let path = input(
                look,
                form,
                Field::Path,
                "usage-key-path",
                &format!("{label} reference"),
                sources_of::placeholder(known),
            );
            reference_field(look, main, one, Some(path))
        }
        None => input(look, form, Field::Key, "usage-key", label, ""),
    };
    let line = row()
        .gap(8.0)
        .items_start()
        .children(select)
        .child(col().grow(1.0).min_w(0.0).child(value));
    labelled(look, label, line)
}

fn overlay(key: &str, panel: El, layer: Vec<El>) -> El {
    col()
        .key(key.to_owned())
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .items_center()
        .justify_center()
        .fill(Color::BLACK.alpha(0.35))
        .hit()
        .child(panel)
        .children(layer)
}

fn panel(look: &Look, key: &str, role: &'static str, title: &str, about: &str) -> El {
    col()
        .key(key.to_owned())
        .role(role)
        .label(title.to_owned())
        .w(440.0)
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .child(text(title.to_owned()).font(TITLE).color(look.text).wrap())
        .child(
            text(about.to_owned())
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
}

fn add_dialog(look: &Look, main: &Main) -> Option<El> {
    let form = main.adding_usage_source()?;
    let http = form.kind == Kind::Http;
    let environment = &main.environment;
    let (title, about) = if http {
        (
            "Add an HTTP quota source",
            format!("Read quotas from an endpoint on {environment}."),
        )
    } else {
        (
            "Add a CLIProxyAPI hub",
            format!(
                "Show the quota of every Codex, Claude, and Grok account the hub pools, next to \
                 the providers on {environment}. The key stays on that server."
            ),
        )
    };
    let mut layer = Vec::new();
    let url_label = if http { "Endpoint URL" } else { "Hub URL" };
    let url = input(
        look,
        form,
        Field::Url,
        "usage-url",
        url_label,
        "https://hub.example.ts.net:8318",
    )
    .autofocus();
    let key_label = if http {
        "Bearer token (optional)"
    } else {
        "Management key"
    };
    let key = key_field(look, main, &mut layer, form, key_label);
    let name = input(
        look,
        form,
        Field::Label,
        "usage-label",
        "Label (optional)",
        "Defaults to the hub's host name",
    );
    let footer = row()
        .gap(8.0)
        .pt(4.0)
        .child(el().grow(1.0))
        .child(button(
            look,
            "usage-source-cancel",
            "Cancel",
            ButtonVariant::Neutral,
            false,
            Main::close_usage_source,
        ))
        .child(button(
            look,
            "usage-source-add",
            if http { "Add source" } else { "Add hub" },
            ButtonVariant::Contrast,
            !main.can_add_usage_source(),
            Main::add_usage_source,
        ));
    let panel = panel(look, "usage-source-dialog", "dialog", title, &about)
        .modal(false, |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.close_usage_source();
            }
        })
        .child(labelled(look, url_label, url))
        .child(key)
        .child(labelled(look, "Label (optional)", name))
        .child(footer);
    Some(overlay("usage-source-overlay", panel, layer))
}

/// The question before a source goes.
fn question(look: &Look, main: &Main) -> Option<El> {
    let asking = main.asking_usage_source()?;
    let footer = row()
        .gap(8.0)
        .pt(4.0)
        .child(el().grow(1.0))
        .child(
            button(
                look,
                "usage-remove-cancel",
                "Cancel",
                ButtonVariant::Neutral,
                false,
                Main::keep_usage_source,
            )
            .autofocus()
            .press_on_return(),
        )
        .child(
            rune_kit::Button::new("Remove")
                .variant(ButtonVariant::Danger)
                .on_press(|app: &mut App, tx: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.remove_usage_source(tx.clock(), tx.double_click_interval());
                    }
                })
                .build(&look.kit)
                .key("usage-remove-confirm")
                .press_on_return(),
        );
    let panel = panel(
        look,
        "usage-remove",
        "alertdialog",
        &format!("Remove {}?", asking.label),
        "The saved connection and its credentials are removed from this environment.",
    )
    .on_mount(|app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.usage_source_question_shown(tx.clock());
        }
    })
    .modal(false, |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.keep_usage_source();
        }
    })
    .child(footer);
    Some(overlay("usage-remove-overlay", panel, Vec::new()))
}

/// Over the settings.
pub(crate) fn dialogs(look: &Look, main: &Main) -> Vec<El> {
    if main.providers_read_only() {
        return Vec::new();
    }
    add_dialog(look, main)
        .into_iter()
        .chain(question(look, main))
        .collect()
}

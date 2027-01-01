//! "Usage providers" on the providers page: the hubs and endpoints whose quota is shown beside the
//! providers. Words and order are those of the web app's `UsageProviderSettings` and
//! `AddUsageLimitSourceDialog`.

use rune::{El, Tx, col, row, text};
use rune_kit::TextInput;
use talia_native_client::providers as sources_of;
use talia_native_client::usage_sources::{Kind, Source};
use talia_native_parts::button::{Button, Variant};
use talia_native_parts::dialog::Dialog;

use crate::app::providers::SourceAt;
use crate::app::usage_sources::{Field, Form};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TITLE};
use crate::secret_source_view::{Referenced, reference_field, source_select};
use crate::settings_page::{group, setting};
use crate::sign_in_view::{asks, button, takes_away};

/// The dialog and the question.
const WIDE: f32 = 440.0;

fn act(app: &mut App, change: fn(&mut Main)) {
    if let Some(main) = app.main_mut() {
        change(main);
    }
}

fn add_button(look: &Look, key: &str, label: &str, kind: Kind) -> El {
    button(look, key, label, Variant::Secondary, false, move |main| {
        main.open_usage_source(kind)
    })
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
            Variant::Ghost,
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
    group(look, "Usage providers", rows)
        .actions(adds)
        .build(look.paint())
        .key("usage-sources")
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
        .on_edit(move |app: &mut App| app.field(|main| main.usage_source_mut(which)))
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

fn add_dialog(look: &Look, main: &Main) -> Vec<El> {
    let Some(form) = main.adding_usage_source() else {
        return Vec::new();
    };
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
    let foot =
        |key: &'static str, label: &str, variant: Variant, off: bool, press: fn(&mut Main)| {
            Button::new(label)
                .variant(variant)
                .disabled(off)
                .build(look.paint())
                .on_press(move |app: &mut App| act(app, press))
                .key(key)
        };
    let cancel = foot(
        "usage-source-cancel",
        "Cancel",
        Variant::Secondary,
        false,
        Main::close_usage_source,
    );
    let add = foot(
        "usage-source-add",
        if http { "Add source" } else { "Add hub" },
        Variant::Default,
        !main.can_add_usage_source(),
        Main::add_usage_source,
    );
    let close = |app: &mut App| act(app, Main::close_usage_source);
    let dialog = Dialog::new("usage-source-overlay", "usage-source-dialog", title, close)
        .wide(WIDE)
        .words(about)
        // What was typed is not lost by a press beside it.
        .closes_outside(form.is_untouched())
        .body([
            labelled(look, url_label, url),
            key,
            labelled(look, "Label (optional)", name),
        ])
        .foot([cancel, add])
        .bare()
        .build(look.paint());
    // The list of the secret providers opens over the dialog.
    [dialog].into_iter().chain(layer).collect()
}

/// The question before a source goes.
fn question(look: &Look, main: &Main) -> Option<El> {
    let asking = main.asking_usage_source()?;
    let no: (&str, fn(&mut Main)) = ("usage-remove-cancel", Main::keep_usage_source);
    let question = asks("usage-remove", &format!("Remove {}?", asking.label), no)
        .wide(WIDE)
        .words("The saved connection and its credentials are removed from this environment.")
        .act(takes_away(
            "usage-remove-confirm",
            "Remove",
            Main::remove_usage_source,
        ));
    Some(question.build(look.paint()))
}

/// Over the settings.
pub(crate) fn dialogs(look: &Look, main: &Main) -> Vec<El> {
    if main.providers_read_only() {
        return Vec::new();
    }
    let mut all = add_dialog(look, main);
    all.extend(question(look, main));
    all
}

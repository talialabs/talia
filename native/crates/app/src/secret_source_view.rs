//! "Value" or a secret provider beside a secret field, and the path that is read from the
//! provider: the web app's `SecretSourceInput`. Every page with such a field draws it from here.

use rune::{El, col, el, icon, row, text};
use rune_kit::{Select, SelectOption};
use talia_native_client::providers::{self as rules, Reference, Source};

use crate::app::providers::{Check, SourceAt, SourceDraft};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, TINY};

/// What a select shows for a value typed here: no provider's id starts so.
const TYPED: &str = "__stored__";

/// "Value" or a secret provider, beside a variable; nothing where there is nothing to pick. A
/// provider that is no longer offered stays listed by its id.
pub(crate) fn source_select(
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
    Some(
        col()
            .h(30.0)
            .center()
            .child(crate::settings_page::outlined(look, select)),
    )
}

/// One variable that is read from a provider, as it is drawn.
pub(crate) struct Referenced<'a> {
    pub key: String,
    pub label: String,
    /// The provider is one that can be picked.
    pub known: bool,
    pub committed: Option<&'a Reference>,
    pub draft: &'a SourceDraft,
}

/// The field of a path, with the check of it and what is wrong with it. The field is the page's
/// own, so that what is typed goes where the page keeps it.
pub(crate) fn reference_field(look: &Look, main: &Main, one: Referenced, field: Option<El>) -> El {
    let label = one.label;
    let field = field.map(|field| field.invalid(one.draft.invalid));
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
    let may = main.may_check_secrets();
    let (color, words) = if may {
        (color, words)
    } else {
        (look.faint, rules::CANNOT_CHECK)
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
    if !may || matches!(main.secret_check(reference), Some(Check::Checking)) {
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

//! Settings, Devices: the rows of the Expo and Simlock hosts and their dialog.

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{ButtonVariant, Select, SelectOption, TextInput};
use serde_json::Value;
use talia_native_client::device_settings as hosts;
use talia_native_client::device_settings_clouds::{self as clouds, Kind};
use talia_native_client::providers;

use crate::app::device_settings_clouds::{CloudEditor, KeyCheck};
use crate::app::providers::SourceAt;
use crate::app::{App, Main};
use crate::device_settings_view::{Source, editable_of, seen, source};
use crate::look::{Look, SMALL, SMALL_MEDIUM, TITLE};
use crate::secret_source_view::{Referenced, reference_field, source_select};
use crate::sign_in_view::{alert, button, over_window, words};
use crate::tools_view::managed;

/// What a select of projects shows for none of them.
const FROM_THREAD: &str = "__thread__";

pub(crate) const KINDS: [Kind; 2] = [Kind::Eas, Kind::Simlock];

fn badge(kind: Kind) -> &'static str {
    match kind {
        Kind::Eas => "Expo",
        Kind::Simlock => "Simlock",
    }
}

/// The buttons that open the dialog of a new host, for what the server offers.
pub(crate) fn adds(look: &Look, main: &Main) -> Vec<El> {
    let offered = KINDS.into_iter().filter(|kind| main.offers_cloud(*kind));
    offered
        .map(|kind| {
            let (key, label) = match kind {
                Kind::Eas => ("device-add-eas", "Add Expo host"),
                Kind::Simlock => ("device-add-simlock", "Add Simlock pool"),
            };
            let add = button(
                look,
                key,
                label,
                ButtonVariant::Neutral,
                !editable_of(main, kind.setting()),
                move |main| main.edit_cloud_host(kind, None),
            );
            managed(add, main.device_lock(kind.setting()).as_deref())
        })
        .collect()
}

/// One row for each saved host.
pub(crate) fn rows(look: &Look, main: &Main) -> Vec<El> {
    let mut rows = Vec::new();
    for kind in KINDS {
        for host in main.cloud_hosts(kind) {
            rows.push(host_row(look, main, kind, &host));
        }
    }
    rows
}

fn host_row(look: &Look, main: &Main, kind: Kind, host: &Value) -> El {
    let text_of = |key: &str| host[key].as_str().unwrap_or_default().to_owned();
    let (id, label) = (text_of("id"), text_of("label"));
    let (mut standing, platforms) = seen(main, &id);
    let service = main.devices.service.as_ref();
    let failed = standing
        .as_ref()
        .is_some_and(|standing| standing.tone == hosts::Tone::Error);
    let retry = (failed && service.is_some_and(|one| one.offers.host_retry)).then(|| {
        if let Some(standing) = standing.as_mut() {
            standing.label = "Can't connect";
        }
        let waiting = main.device_settings.retrying.contains(&id);
        let (id, label) = (id.clone(), label.clone());
        button(
            look,
            &format!("device-retry-{id}"),
            if waiting { "Retrying…" } else { "Retry" },
            ButtonVariant::Neutral,
            waiting || !main.changes_devices(),
            move |main| main.retry_saved_host(&id.clone(), &label),
        )
    });
    let off = !editable_of(main, kind.setting());
    let lock = main.device_lock(kind.setting());
    let of = id.clone();
    let edit = button(
        look,
        &format!("device-edit-{id}"),
        "Edit",
        ButtonVariant::Neutral,
        off,
        move |main| main.edit_cloud_host(kind, Some(&of)),
    );
    let of = id.clone();
    let remove = button(
        look,
        &format!("device-remove-{id}"),
        "Remove",
        ButtonVariant::Neutral,
        off,
        move |main| main.ask_remove_cloud_host(kind, &of),
    );
    let mut controls: Vec<El> = retry.into_iter().collect();
    controls.push(managed(edit, lock.as_deref()));
    controls.push(managed(remove, lock.as_deref()));
    let mut under = clouds::limits_words(kind, host);
    if kind == Kind::Simlock {
        under = format!("{} · {under}", text_of("gatewayUrl"));
    }
    let one = Source {
        key: format!("device-source-{id}"),
        name: &label,
        kind: Some(badge(kind)),
        under: &under,
        platforms,
        standing,
    };
    source(look, &one, controls)
}

/// Which field of the dialog an edit goes to.
#[derive(Clone, Copy)]
enum Of {
    Label,
    Url,
    Key,
    Path,
    Number(usize),
}

fn edited(of: Of) -> impl Fn(&mut App) -> &mut TextEdit + 'static {
    move |app: &mut App| {
        let editor = match &mut app.screen {
            crate::app::Screen::Main(main) => main.cloud_editor_mut(),
            crate::app::Screen::Pairing(_) => None,
        };
        let Some(editor) = editor else {
            return &mut app.nowhere;
        };
        match of {
            Of::Label => &mut editor.label,
            Of::Url => &mut editor.url,
            Of::Key => &mut editor.key,
            Of::Path => &mut editor.source.reference,
            Of::Number(at) => match editor.numbers.get_mut(at) {
                Some(one) => one,
                None => &mut app.nowhere,
            },
        }
    }
}

fn input(look: &Look, editor: &CloudEditor, field: TextInput, key: &str, of: Of) -> El {
    field
        .width(None)
        .disabled(editor.saving)
        .on_submit(|app: &mut App, _: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.save_cloud_host();
            }
        })
        .on_edit(edited(of))
        .build(&look.kit)
        .key(key.to_owned())
}

fn labelled(look: &Look, label: &str, key: &str, content: El) -> El {
    col()
        .key(format!("{key}-field"))
        .gap(5.0)
        .child(text(label.to_owned()).font(SMALL_MEDIUM).color(look.text))
        .child(content)
}

fn key_field(look: &Look, main: &Main, layer: &mut Vec<El>, editor: &CloudEditor) -> El {
    let label = match editor.kind {
        Kind::Eas => "Expo access token",
        Kind::Simlock => "Agent token",
    };
    let sources = providers::sources(main.server_config().value());
    let committed = editor.from.as_ref();
    let provider = editor.source.provider(committed);
    let select = source_select(
        look,
        main,
        layer,
        &sources,
        SourceAt::Device,
        ("device-key-source".to_owned(), label),
        provider,
    );
    let value = match provider {
        Some(provider) => {
            let one = Referenced {
                key: "device-key".to_owned(),
                label: label.to_owned(),
                known: sources.iter().any(|one| one.id == provider),
                committed,
                draft: &editor.source,
            };
            let path = TextInput::new(&editor.source.reference)
                .label(format!("{label} reference"))
                .placeholder(providers::placeholder(one.known))
                .on_blur(|app: &mut App, _: &mut Tx| {
                    if let Some(main) = app.main_mut() {
                        main.commit_reference(SourceAt::Device);
                    }
                });
            let path = input(look, editor, path, "device-key-reference", Of::Path);
            reference_field(look, main, one, Some(path))
        }
        None => {
            let placeholder = if editor.kept().is_some() && !main.cloud_token_moves() {
                "Saved. Type to replace it."
            } else {
                "Optional"
            };
            let typed = TextInput::new(&editor.key)
                .secure()
                .label(label)
                .placeholder(placeholder);
            input(look, editor, typed, "device-key", Of::Key)
        }
    };
    let clear = editor.has_key().then(|| {
        button(
            look,
            "device-key-clear",
            "Clear",
            ButtonVariant::Neutral,
            editor.saving,
            Main::clear_cloud_key,
        )
    });
    let line = row()
        .gap(6.0)
        .items_center()
        .children(select)
        .child(col().grow(1.0).min_w(0.0).child(value))
        .children(clear);
    labelled(look, label, "device-key", line)
}

fn check_line(look: &Look, main: &Main, editor: &CloudEditor) -> El {
    let check = editor.check();
    let (words_, wrong) = match check {
        Some(KeyCheck::Pending) => ("Checking…".to_owned(), false),
        Some(KeyCheck::SignedIn(account)) => (account.words.clone(), false),
        Some(KeyCheck::Accepted(said)) => (said.clone(), false),
        Some(KeyCheck::Failed(why)) => (why.clone(), true),
        None => (
            match editor.kind {
                Kind::Eas => "Check the Expo account before choosing a project.",
                Kind::Simlock => "Check the token before saving.",
            }
            .to_owned(),
            false,
        ),
    };
    let said = if wrong {
        alert(look, &words_)
    } else {
        words(look, words_)
    };
    let off = !main.changes_devices()
        || editor.saving
        || (editor.path_missing() && !editor.path_waits())
        || check == Some(&KeyCheck::Pending)
        || (editor.kind == Kind::Simlock && !clouds::is_origin(editor.url.text.trim()));
    let label = match editor.kind {
        Kind::Eas => "Check account",
        Kind::Simlock => "Check token",
    };
    let test = button(
        look,
        "device-key-check",
        label,
        ButtonVariant::Neutral,
        off,
        Main::check_cloud_key,
    );
    row()
        .gap(10.0)
        .items_center()
        .child(
            col()
                .key("device-key-result")
                .grow(1.0)
                .min_w(0.0)
                .child(said),
        )
        .child(test)
}

/// The Expo project: those the last check of the account listed.
fn project(look: &Look, layer: &mut Vec<El>, editor: &CloudEditor) -> El {
    let apps = match editor.check() {
        Some(KeyCheck::SignedIn(account)) => account.apps.as_slice(),
        _ => &[],
    };
    let mut entries = vec![SelectOption::new(FROM_THREAD, "From the thread's project")];
    entries.extend(
        apps.iter()
            .map(|(id, name)| SelectOption::new(id.clone(), name.clone())),
    );
    let current = editor.app.as_deref();
    if let Some(gone) = current.filter(|id| apps.iter().all(|(one, _)| one != id)) {
        entries.push(SelectOption::new(gone, gone));
    }
    let select = Select::options("device-project".to_owned(), entries)
        .label("Expo project".to_owned())
        .current(Some(current.unwrap_or(FROM_THREAD)))
        .open(editor.choosing_app)
        .on_toggle(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                let shown = main.cloud_editor().is_some_and(|one| one.choosing_app);
                main.show_cloud_apps(!shown);
            }
        })
        .on_close(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.show_cloud_apps(false);
            }
        })
        .on_choose(|app: &mut App, value, _| {
            let chosen = (value != FROM_THREAD).then(|| value.to_owned());
            if let Some(main) = app.main_mut() {
                main.choose_cloud_app(chosen);
            }
        })
        .build(&look.kit, layer);
    labelled(look, "Expo project", "device-project", col().child(select))
}

fn dialog(look: &Look, main: &Main, layer: &mut Vec<El>, window: (f32, f32)) -> Option<El> {
    let editor = main.cloud_editor()?;
    let new = editor.edited.is_none();
    let (title, about) = match (editor.kind, new) {
        (Kind::Eas, true) => ("Add Expo host", EAS_ABOUT),
        (Kind::Eas, false) => ("Edit Expo host", EAS_ABOUT),
        (Kind::Simlock, true) => ("Add Simlock host", SIMLOCK_ABOUT),
        (Kind::Simlock, false) => ("Edit Simlock host", SIMLOCK_ABOUT),
    };
    let name = TextInput::new(&editor.label).label("Name");
    let name = input(look, editor, name, "device-cloud-name", Of::Label).autofocus();
    let url = (editor.kind == Kind::Simlock).then(|| {
        let url = TextInput::new(&editor.url)
            .label("Gateway URL")
            .placeholder("https://gateway.example.ts.net:4700");
        let url = input(look, editor, url, "device-url", Of::Url);
        labelled(look, "Gateway URL", "device-url", url)
    });
    let key = key_field(look, main, layer, editor);
    let app = (editor.kind == Kind::Eas).then(|| project(look, layer, editor));
    let numbers = editor.kind.limits().iter().zip(&editor.numbers).enumerate();
    let numbers = numbers.map(|(at, (limit, edit))| {
        let field = TextInput::new(edit).label(limit.label);
        let field = input(look, editor, field, limit.key, Of::Number(at));
        labelled(look, limit.label, limit.key, field)
            .grow(1.0)
            .min_w(0.0)
    });
    let numbers = row().gap(10.0).children(numbers);
    let restarts = (!new).then(|| {
        words(
            look,
            "Saving restarts this host and stops what runs on it.".to_owned(),
        )
    });
    // A pool that has no address yet is not told so at once.
    let started = editor.kind == Kind::Eas || !editor.url.text.is_empty();
    let problem = editor.host().err().filter(|_| started);
    let problem = problem.map(|why| alert(look, why));
    let gone = main
        .cloud_editor_gone()
        .then(|| alert(look, "This device host no longer exists."));
    let moves = main.cloud_token_moves().then(|| alert(look, MOVES));
    let save = button(
        look,
        "device-cloud-save",
        if editor.saving {
            "Saving…"
        } else {
            "Save host"
        },
        ButtonVariant::Contrast,
        !(main.can_save_cloud_host() || editor.path_waits() && main.changes_devices()),
        Main::save_cloud_host,
    );
    let cancel = button(
        look,
        "device-cloud-cancel",
        "Cancel",
        ButtonVariant::Neutral,
        editor.saving,
        Main::close_cloud_editor,
    );
    let content = col()
        .gap(12.0)
        .child(text(title).role("heading").font(TITLE).color(look.title))
        .child(text(about).font(SMALL.lh(18.0)).color(look.muted).wrap())
        .child(labelled(look, "Name", "device-cloud-name", name))
        .children(url)
        .child(key)
        .child(check_line(look, main, editor))
        .children(app)
        .child(numbers)
        .children(restarts)
        .children(problem)
        .children(gone)
        .children(moves)
        .child(
            row()
                .key("buttons")
                .gap(8.0)
                .justify_end()
                .child(cancel)
                .child(save),
        );
    Some(over_window(
        look,
        title,
        500.0_f32.min(window.0 - 32.0),
        Main::close_cloud_editor,
        content,
    ))
}

const EAS_ABOUT: &str = "The environment's server signs in to Expo and starts the sessions, which \
    bill the Expo account. Without a token here it uses EXPO_TOKEN, then its eas login.";
const SIMLOCK_ABOUT: &str = "The environment's server leases devices from your Simlock gateway and \
    releases them when they close. A blank token uses the machine's \
    AGENT_DEVICE_DAEMON_AUTH_TOKEN when its AGENT_DEVICE_DAEMON_BASE_URL is this gateway.";
const MOVES: &str = "The saved token is for another gateway. Saving removes it; enter one for this \
    gateway.";

/// The dialog, and over it the list that is open in it.
pub(crate) fn dialogs(look: &Look, main: &Main, window: (f32, f32)) -> Vec<El> {
    let mut layer = Vec::new();
    let Some(dialog) = dialog(look, main, &mut layer, window) else {
        return Vec::new();
    };
    let mut all = vec![dialog];
    all.append(&mut layer);
    all
}

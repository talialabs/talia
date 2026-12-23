//! The rules of SnapShots on Linux beside the web app's own, recorded by
//! `tests/upstream/snapshot_linux.mjs`.

use std::path::PathBuf;

use serde_json::{Value, json};
use talia_native_client::snapshot::linux::{APP_ID, Backend, Compositor, edit, kdl, keys, setup};

fn recorded() -> Value {
    let text = include_str!("../upstream/expected/snapshot_linux.json");
    serde_json::from_str(text).expect("json")
}

fn cases<'a>(recorded: &'a Value, name: &str) -> &'a [Value] {
    let cases = recorded[name].as_array().expect("cases");
    assert!(!cases.is_empty(), "{name}");
    cases
}

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().expect(name)
}

/// What ours said, in the shape the web app's answer was recorded in.
fn said<T>(outcome: Result<T, keys::Unfit>, ok: impl FnOnce(T) -> Value) -> Value {
    match outcome {
        Ok(value) => json!({ "ok": ok(value) }),
        Err(error) => json!({ "error": error.0 }),
    }
}

fn theirs(case: &Value) -> Value {
    match case.get("error") {
        Some(error) => json!({ "error": error }),
        None => json!({ "ok": case["ok"] }),
    }
}

#[test]
fn keys_are_written_as_the_web_app_writes_them() {
    let recorded = recorded();
    for case in cases(&recorded, "triggers") {
        let shortcut = &case["shortcut"];
        let held = |name: &str| shortcut[name].as_bool() == Some(true);
        let chord = keys::Chord {
            key: text(shortcut, "key").to_owned(),
            meta: held("metaKey"),
            ctrl: held("ctrlKey"),
            shift: held("shiftKey"),
            alt: held("altKey"),
            primary: held("modKey"),
        };
        let ours = said(keys::portal_trigger(&chord), Value::from);
        assert_eq!(ours, theirs(case), "{case}");
    }
    for case in cases(&recorded, "keys") {
        let input = case["input"].as_str().unwrap_or(keys::DEFAULT_KEYS);
        let ours = said(keys::config_keys(input), |found| {
            json!({
                "label": found.label, "modifiers": found.modifiers,
                "key": found.key, "mask": found.mask,
            })
        });
        assert_eq!(ours, theirs(case), "{case}");
    }
    for case in cases(&recorded, "bindings") {
        let ours = keys::binding(format(text(case, "format")), APP_ID, text(case, "keys"));
        assert_eq!(ours.expect("a binding"), text(case, "binding"), "{case}");
    }
    assert_eq!(keys::niri_binding(APP_ID), text(&recorded, "niriBinding"));
}

fn format(name: &str) -> keys::Format {
    match name {
        "niri" => keys::Format::Niri,
        "hyprland" => keys::Format::Hyprland,
        "hyprland-lua" => keys::Format::HyprlandLua,
        other => panic!("{other}"),
    }
}

fn tree(node: &kdl::Node) -> Value {
    json!({
        "name": node.name,
        "header": node.header.iter().map(|token| &token.value).collect::<Vec<_>>(),
        "children": node.children.iter().map(tree).collect::<Vec<_>>(),
        "kept": node.kept,
    })
}

#[test]
fn a_niri_config_is_read_as_the_web_app_reads_it() {
    let recorded = recorded();
    for case in cases(&recorded, "trees") {
        let ours = said(kdl::read(text(case, "source")), |nodes| {
            nodes.iter().map(tree).collect()
        });
        assert_eq!(ours, theirs(case), "{case}");
    }
    for case in cases(&recorded, "includes") {
        let ours = said(edit::niri_includes(text(case, "source")), |includes| {
            includes
                .iter()
                .map(|include| json!({ "path": include.path, "optional": include.optional }))
                .collect()
        });
        assert_eq!(ours, theirs(case), "{case}");
    }
    for case in cases(&recorded, "conflicts") {
        let found = edit::niri_conflict(text(case, "source"), APP_ID, "Ctrl+Shift+2");
        assert_eq!(said(found, Value::from), theirs(case), "{case}");
    }
}

#[test]
fn a_config_is_changed_as_the_web_app_changes_it() {
    let recorded = recorded();
    for case in cases(&recorded, "edits") {
        let operation = match text(case, "operation") {
            "install" => edit::Operation::Install,
            "remove" => edit::Operation::Remove,
            other => panic!("{other}"),
        };
        let changed = edit::edit(
            text(case, "source"),
            format(text(case, "format")),
            APP_ID,
            operation,
            case["keys"].as_str(),
        );
        let ours = said(
            changed,
            |edit| json!({ "after": edit.after, "shortcut": edit.shortcut }),
        );
        assert_eq!(ours, theirs(case), "{case}");
    }
}

fn state(recorded: &Value) -> setup::State {
    let words = |name: &str| recorded[name].as_str().map(str::to_owned);
    let flag = |name: &str| recorded[name].as_bool();
    let backend = recorded["linuxBackend"].as_str().map(|name| match name {
        "screenshot-portal" => Backend::ScreenshotPortal,
        "gnome-extension" => Backend::GnomeExtension,
        "niri" => Backend::Niri,
        "kde" => Backend::Kde,
        "hyprland" => Backend::Hyprland,
        "picker" => Backend::Picker,
        other => panic!("{other}"),
    });
    let desktop = recorded["linuxDesktop"].as_str().map(|name| match name {
        "gnome" => Compositor::Gnome,
        "kde" => Compositor::Kde,
        "niri" => Compositor::Niri,
        "hyprland" => Compositor::Hyprland,
        other => panic!("{other}"),
    });
    let gnome = recorded.get("gnomeExtension").map(|extension| {
        use setup::ExtensionStatus as Status;
        setup::Extension {
            status: match text(extension, "status") {
                "not-installed" => Status::NotInstalled,
                "disabled" => Status::Disabled,
                "enabled" => Status::Enabled,
                "restart-required" => Status::RestartRequired,
                "update-required" => Status::UpdateRequired,
                "extensions-disabled" => Status::ExtensionsDisabled,
                "unsupported" => Status::Unsupported,
                "error" => Status::Error,
                other => panic!("{other}"),
            },
            message: text(extension, "message").to_owned(),
        }
    });
    let helper = |name: &str| {
        recorded.get(name).map(|helper| {
            use setup::HelperStatus as Status;
            setup::Helper {
                status: match text(helper, "status") {
                    "not-installed" => Status::NotInstalled,
                    "update-required" => Status::UpdateRequired,
                    "ready" => Status::Ready,
                    "error" => Status::Error,
                    other => panic!("{other}"),
                },
                message: text(helper, "message").to_owned(),
            }
        })
    };
    setup::State {
        mode: match text(recorded, "mode") {
            "portal" => setup::Mode::Portal,
            "unavailable" => setup::Mode::Unavailable,
            other => panic!("{other}"),
        },
        desktop,
        backend,
        gnome,
        kde: helper("kdeHelper"),
        hyprland: helper("hyprlandHelper"),
        shortcut: setup::Shortcut {
            registered: flag("shortcutRegistered") == Some(true),
            pending: flag("shortcutPending") == Some(true),
            can_retry: flag("shortcutCanRetry"),
            label: words("shortcutLabel"),
            message: words("shortcutMessage"),
            action_registered: flag("shortcutActionRegistered"),
            verified: flag("shortcutVerified") == Some(true),
        },
        shortcut_binding: words("shortcutBinding"),
        shortcut_config_path: None::<PathBuf>,
        message: words("message"),
    }
}

#[test]
fn the_page_says_of_a_desktop_what_the_web_app_says() {
    let recorded = recorded();
    let step = |step: setup::Step| match step {
        setup::Step::Access => "access",
        setup::Step::Shortcut => "shortcut",
    };
    for case in cases(&recorded, "states") {
        let state = state(&case["state"]);
        let kind = match state.kind() {
            setup::Kind::Direct => "direct",
            setup::Kind::Niri => "niri",
            setup::Kind::Kde => "kde",
            setup::Kind::Hyprland => "hyprland",
            setup::Kind::Portal => "portal",
            setup::Kind::Gnome => "gnome",
            setup::Kind::Picker => "picker",
        };
        assert_eq!(kind, text(case, "kind"), "{case}");
        assert_eq!(state.desktop_name(), case["desktop"].as_str(), "{case}");
        assert_eq!(
            Some(state.access_ready()),
            case["access"].as_bool(),
            "{case}"
        );
        assert_eq!(state.check_message(), text(case, "check"), "{case}");
        let ready = [false, true].map(|unsaved| state.shortcut_ready(unsaved));
        assert_eq!(json!(ready), case["ready"], "{case}");
        let steps = [None, Some(setup::Step::Access), Some(setup::Step::Shortcut)]
            .map(|asked| step(state.initial_step(asked)));
        assert_eq!(json!(steps), case["steps"], "{case}");
        // Where the web app has a helper of its own for Hyprland, talia takes `grim`.
        let status = [false, true].map(|enabled| {
            let ours = state.status(enabled);
            if ours == "Install grim to continue" {
                "Install the capture helper to continue".to_owned()
            } else {
                ours
            }
        });
        assert_eq!(json!(status), case["status"], "{case}");
        assert_eq!(
            state.shortcut_status().as_deref(),
            case["shortcutStatus"].as_str(),
            "{case}"
        );
        assert_eq!(state.setup_button(), text(case, "button"), "{case}");
        assert_eq!(state.description(), text(case, "description"), "{case}");
        let helper = state.helper_row().map(|row| {
            let tone = match row.tone {
                setup::Tone::Success => "success",
                setup::Tone::Warning => "warning",
                setup::Tone::Error => "error",
            };
            json!({
                "tone": tone, "label": row.label, "description": row.description,
                "needsSetup": row.needs_setup,
            })
        });
        assert_eq!(json!(helper), case["helper"], "{case}");
    }
}

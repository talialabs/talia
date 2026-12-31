//! The SnapShots page on a Linux desktop (`SnapShotSettings`, `SnapShotSetupDialog`,
//! `CaptureShortcutConfig`): what each desktop needs before talia may take a picture on it, and
//! the line in Niri's or Hyprland's config.

use rune::{El, Tx, col, row, text};
use talia_native_client::snapshot::linux::config::{Applied, Preview};
use talia_native_client::snapshot::linux::edit::Operation;
use talia_native_client::snapshot::linux::setup::{
    self, ExtensionStatus, HelperStatus, Kind, Tone,
};
use talia_native_client::snapshot::linux::{Action, Backend};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::app::snapshot_settings::{Choices, Step};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};
use crate::preferences_view::marked;
use crate::settings_page::{setting, switch};
use crate::snapshot_settings_view::{recorder, said, section, sound};

pub(crate) fn page(look: &Look, app: &App, main: &Main, desktop: &setup::State) -> El {
    let page = col().key("settings-snap-shot").gap(16.0);
    let choices = Choices::of(main.device());
    let on = choices.enabled;
    let status = if app.snap.linux.busy {
        "Updating capture settings…".to_owned()
    } else {
        desktop.status(on)
    };
    let toggle = switch(look, on)
        .key("snap-shot-enable")
        .label("Enable snapshots")
        .on_press(move |app: &mut App| app.set_snapshots_enabled(!on));
    let manage = on.then(|| {
        Button::new(desktop.setup_button())
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| app.open_snapshot_setup(Step::Access, true))
            .key("snap-shot-set-up")
    });
    let enable = col()
        .child(setting(
            look,
            "Enable snapshots",
            desktop.description(),
            None,
            vec![toggle],
        ))
        .child(
            col()
                .px(16.0)
                .pb(14.0)
                .gap(8.0)
                .items_start()
                .child(said(look, status).key("snap-shot-status"))
                .children(manage),
        );
    let mut capture = vec![marked(look, main, "snap-shot-enabled", enable)];
    // While it is set up, the dialog has the keys.
    if on && app.snap.step.is_none() {
        capture.push(shortcut_row(look, app, desktop));
    }
    // The portal hands over a file of its own, and only it knows whether that one stays.
    if on && from_the_portal(desktop) {
        let words = "Your desktop may keep a copy of each picture, often in Pictures or its \
                     Screenshots folder. talia leaves it there.";
        capture.push(
            col()
                .px(16.0)
                .py(14.0)
                .child(said(look, words).key("snap-shot-copies")),
        );
    }
    let page = page.child(section(look, "Capture", capture));
    if !on {
        return page;
    }
    let mut feedback = vec![sound(look, &choices)];
    // The extension is the one that can draw over another app's window.
    if desktop.backend == Some(Backend::GnomeExtension) {
        let flash = choices.flash;
        let toggle = switch(look, flash)
            .key("snap-shot-flash")
            .label("Flash captured window")
            .on_press(move |app: &mut App| app.set_snapshot_flash(!flash));
        feedback.push(setting(
            look,
            "Flash captured window",
            "Show a gentle cue on the captured window.",
            None,
            vec![toggle],
        ));
    }
    let page = page.child(section(look, "Feedback", feedback));
    match helper_row(look, desktop) {
        Some(helper) => page.child(section(look, "Advanced", vec![helper])),
        None => page,
    }
}

/// Whether the pictures are files the screenshot portal makes.
fn from_the_portal(desktop: &setup::State) -> bool {
    matches!(
        desktop.backend,
        Some(Backend::ScreenshotPortal | Backend::Picker)
    )
}

/// Whether the keys are a line of the desktop's own config.
pub(crate) fn in_config(desktop: &setup::State) -> bool {
    matches!(desktop.backend, Some(Backend::Niri | Backend::Hyprland))
}

fn shortcut_row(look: &Look, app: &App, desktop: &setup::State) -> El {
    let about = if desktop.backend == Some(Backend::Picker) {
        "Choose a window to capture from any app."
    } else {
        "Capture the window you're using without switching apps."
    };
    let control = if in_config(desktop) {
        Button::new("Change shortcut")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| app.open_snapshot_setup(Step::Shortcut, true))
            .key("snap-shot-change")
    } else {
        keys(look, app, desktop).items_end()
    };
    setting(look, "Shortcut", about, None, vec![control])
}

/// The recorder, what the desktop says of the keys, and its own dialog for them.
fn keys(look: &Look, app: &App, desktop: &setup::State) -> El {
    let may_ask = !in_config(desktop) && desktop.shortcut.can_retry != Some(false);
    let permissions = may_ask.then(|| {
        Button::new("Shortcut permissions")
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| app.configure_snapshot_shortcut())
            .key("snap-shot-permissions")
    });
    col()
        .gap(6.0)
        .child(recorder(look, app))
        .children(
            desktop
                .shortcut_status()
                .map(|words| said(look, words).key("snap-shot-desktop-said")),
        )
        .children(permissions)
}

fn helper_row(look: &Look, desktop: &setup::State) -> Option<El> {
    let helper = desktop.helper_row()?;
    let color = match helper.tone {
        Tone::Success => look.done,
        Tone::Warning => look.waiting,
        Tone::Error => look.failed,
    };
    let badge = text(helper.label)
        .font(SMALL)
        .color(color)
        .key("snap-shot-helper-state");
    let set_up = helper.needs_setup.then(|| {
        Button::new("Set up")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| app.open_snapshot_setup(Step::Access, true))
            .key("snap-shot-helper-set-up")
    });
    let mut controls = vec![badge];
    controls.extend(set_up);
    Some(setting(
        look,
        "Capture helper",
        &helper.description,
        None,
        controls,
    ))
}

/// The words of the access step.
fn access_words(desktop: &setup::State) -> (&'static str, String) {
    let fixed = |title: &'static str, about: &str| (title, about.to_owned());
    if desktop.message.is_some() {
        return fixed(
            "Let's try that again",
            "Couldn't check snapshots. Try again to continue.",
        );
    }
    match desktop.kind() {
        Kind::Gnome => match desktop.gnome.as_ref().map(|gnome| gnome.status) {
            Some(ExtensionStatus::NotInstalled) => fixed(
                "Install the extension",
                "The talia GNOME extension lets you capture other windows and bring them into \
                 your draft. Sign out once after installing.",
            ),
            Some(ExtensionStatus::RestartRequired) => fixed(
                "Extension installed",
                "Save your work, then sign out and back in. Your setup will be waiting here.",
            ),
            Some(ExtensionStatus::UpdateRequired) => fixed(
                "Update the extension",
                "Install the update, then sign out and back in.",
            ),
            Some(ExtensionStatus::ExtensionsDisabled) => fixed(
                "Allow GNOME extensions",
                "Open GNOME Extensions and turn on extensions, then check again.",
            ),
            Some(ExtensionStatus::Disabled) => fixed(
                "Enable the extension",
                "Enable talia SnapShots to start capturing windows.",
            ),
            Some(ExtensionStatus::Enabled) if desktop.access_ready() => {
                fixed("Capture is ready", "Next, choose your shortcut.")
            }
            Some(ExtensionStatus::Enabled) => fixed(
                "Check capture access",
                "The extension isn't ready yet. Try again in a moment.",
            ),
            Some(ExtensionStatus::Unsupported) => fixed(
                "Automatic capture isn't available",
                "Use Take snapshot from the command palette to choose a window.",
            ),
            Some(ExtensionStatus::Error) | None => fixed(
                "Couldn't set up the extension",
                "Check talia SnapShots in GNOME Extensions, then try again.",
            ),
        },
        Kind::Kde => match desktop.kde.as_ref().map(|helper| helper.status) {
            Some(HelperStatus::Ready) => fixed("Capture is ready", "Next, choose your shortcut."),
            Some(HelperStatus::Error) => fixed(
                "Let's fix capture access",
                "Try reinstalling the capture helper, then check again.",
            ),
            status => fixed(
                if status == Some(HelperStatus::UpdateRequired) {
                    "Update the capture helper"
                } else {
                    "Allow snapshots"
                },
                "talia's capture helper lets you capture other apps and return to your draft. \
                 It's included with talia.",
            ),
        },
        Kind::Hyprland => {
            let (title, words) = match &desktop.hyprland {
                Some(helper) if helper.status == HelperStatus::Ready => {
                    fixed("Capture is ready", "Next, choose your shortcut.")
                }
                Some(helper) => ("Allow snapshots", helper.message.clone()),
                None => fixed("Allow snapshots", "talia takes the picture with grim."),
            };
            // `grim` takes a part of the screen, not the window by itself.
            let over = "Anything lying over the window is in the picture too.";
            (title, format!("{words} {over}"))
        }
        Kind::Niri => fixed("Capture is ready", "Next, choose your shortcut."),
        Kind::Picker => fixed(
            "Choose a window each time",
            "Your desktop doesn't support automatic capture. You'll choose the window to \
             capture instead.",
        ),
        Kind::Portal | Kind::Direct => fixed(
            "Allow snapshots",
            "Your desktop may ask for permission when you first capture.",
        ),
    }
}

/// What the access step's main button does.
#[derive(Clone, Copy)]
enum Next {
    Set(Action),
    Check,
    Continue,
}

fn next_of(desktop: &setup::State) -> (&'static str, Next) {
    if desktop.message.is_some() {
        return ("Try again", Next::Check);
    }
    if desktop.access_ready() {
        return ("Continue", Next::Continue);
    }
    match desktop.kind() {
        Kind::Gnome => match desktop.gnome.as_ref().map(|gnome| gnome.status) {
            Some(ExtensionStatus::NotInstalled) => {
                ("Install extension", Next::Set(Action::InstallExtension))
            }
            Some(ExtensionStatus::UpdateRequired) => {
                ("Update extension", Next::Set(Action::InstallExtension))
            }
            Some(ExtensionStatus::Disabled) => {
                ("Enable extension", Next::Set(Action::EnableExtension))
            }
            _ => ("Check again", Next::Check),
        },
        Kind::Kde => match desktop.kde.as_ref().map(|helper| helper.status) {
            Some(HelperStatus::NotInstalled) => {
                ("Install helper", Next::Set(Action::InstallKdeHelper))
            }
            Some(HelperStatus::UpdateRequired) => {
                ("Update helper", Next::Set(Action::InstallKdeHelper))
            }
            _ => ("Check again", Next::Check),
        },
        _ => ("Check again", Next::Check),
    }
}

/// What is said and offered under "Advanced" at the access step.
fn access_advanced(look: &Look, desktop: &setup::State) -> Vec<El> {
    let mut rows = Vec::new();
    let messages = [
        desktop.message.as_deref(),
        desktop.gnome.as_ref().map(|gnome| gnome.message.as_str()),
        desktop.kde.as_ref().map(|helper| helper.message.as_str()),
    ];
    for (at, words) in messages.into_iter().enumerate() {
        if let Some(words) = words.filter(|words| !words.is_empty()) {
            rows.push(said(look, words).key(format!("snap-shot-message-{at}")));
        }
    }
    let mut action = |key: &'static str, label: &'static str, action: Action| {
        rows.push(
            Button::new(label)
                .variant(Variant::Ghost)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(move |app: &mut App| app.snapshot_setup(action))
                .key(key),
        );
    };
    if desktop.kind() == Kind::Gnome
        && desktop.gnome.as_ref().map(|gnome| gnome.status) == Some(ExtensionStatus::Enabled)
    {
        action(
            "snap-shot-extension-off",
            "Disable extension",
            Action::DisableExtension,
        );
    }
    if desktop.kind() == Kind::Kde {
        let status = desktop.kde.as_ref().map(|helper| helper.status);
        if matches!(status, Some(HelperStatus::Ready | HelperStatus::Error)) {
            action(
                "snap-shot-helper-again",
                "Reinstall helper",
                Action::InstallKdeHelper,
            );
        }
        if !matches!(status, None | Some(HelperStatus::NotInstalled)) {
            action(
                "snap-shot-helper-remove",
                "Remove capture helper",
                Action::RemoveKdeHelper,
            );
        }
    }
    rows
}

/// Lines that are new and lines that go, with two around them that stay.
fn changed<'a>(before: &'a str, after: &'a str) -> Vec<(char, &'a str)> {
    let before: Vec<&str> = before.lines().collect();
    let after: Vec<&str> = after.lines().collect();
    let same = |a: &[&str], b: &[&str]| a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let head = same(&before, &after);
    let tail = before[head..]
        .iter()
        .rev()
        .zip(after[head..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (old_end, new_end) = (before.len() - tail, after.len() - tail);
    let mut lines: Vec<(char, &str)> = before[head.saturating_sub(2)..head]
        .iter()
        .map(|line| (' ', *line))
        .collect();
    lines.extend(before[head..old_end].iter().map(|line| ('-', *line)));
    lines.extend(after[head..new_end].iter().map(|line| ('+', *line)));
    lines.extend(after[new_end..].iter().take(2).map(|line| (' ', *line)));
    lines
}

fn diff(look: &Look, preview: &Preview) -> El {
    let lines = changed(&preview.before, &preview.after)
        .into_iter()
        .enumerate()
        .map(|(at, (sign, line))| {
            let color = match sign {
                '+' => look.added,
                '-' => look.removed,
                _ => look.muted,
            };
            text(format!("{sign} {line}"))
                .font(SMALL.mono())
                .color(color)
                .wrap()
                .key(format!("snap-shot-line-{at}"))
        });
    col()
        .key("snap-shot-diff")
        .padding(12.0)
        .radius(values::CONTROL)
        .fill(look.code)
        .children(lines)
}

/// "Review changes", the change itself, and what became of it (`CaptureShortcutConfig`).
fn config(look: &Look, app: &App, desktop: &setup::State) -> El {
    let state = &app.snap.linux;
    let chord = Choices::of(&app.snapshot_device()).shortcut;
    let plain = |key: &'static str, label: &'static str, press: fn(&mut App)| {
        Button::new(label)
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(press)
            .key(key)
    };
    let review = |app: &mut App| {
        let keys = Choices::of(&app.snapshot_device()).shortcut;
        app.snap.linux.removing = false;
        app.preview_snapshot_config(Operation::Install, keys.map(|keys| keys.to_string()));
    };
    let body = col().key("snap-shot-config").gap(8.0).items_start();
    if state.busy {
        return body.child(said(look, "Working…").key("snap-shot-working"));
    }
    match (&state.preview, &state.applied) {
        (Some(Ok(preview)), _) => {
            let remove = preview.operation == Operation::Remove;
            if preview.before == preview.after {
                let words = if remove {
                    "There's no capture shortcut to remove."
                } else {
                    "This shortcut is already set up."
                };
                return body
                    .child(said(look, words).key("snap-shot-review"))
                    .child(plain("snap-shot-cancel", "Done", |app| {
                        app.snap.linux.preview = None;
                    }));
            }
            let words = if remove {
                "Review the change below, then remove your shortcut."
            } else {
                "Review the change below, then save your shortcut."
            };
            let save = Button::new(if remove {
                "Remove shortcut"
            } else {
                "Save shortcut"
            })
            .variant(Variant::Default)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| app.apply_snapshot_config())
            .key("snap-shot-save");
            body.child(said(look, words).key("snap-shot-review"))
                .child(said(look, preview.path.display().to_string()).key("snap-shot-path"))
                .children((preview.path != preview.resolved_path).then(|| {
                    let linked = format!(
                        "Linked to {}. The link will be kept.",
                        preview.resolved_path.display()
                    );
                    said(look, linked).key("snap-shot-linked")
                }))
                .child(diff(look, preview))
                .child(
                    said(
                        look,
                        "Only these changes will be saved. We'll keep a backup.",
                    )
                    .key("snap-shot-backup-note"),
                )
                .child(
                    row()
                        .key("snap-shot-config-buttons")
                        .gap(8.0)
                        .child(plain("snap-shot-cancel", "Cancel", |app| {
                            app.snap.linux.preview = None;
                        }))
                        .child(save),
                )
        }
        (Some(Err(why)), _) => body
            .child(said(look, "Couldn't prepare the changes.").key("snap-shot-review"))
            .child(said(look, why.clone()).key("snap-shot-why"))
            .child(plain("snap-shot-review-again", "Review changes", review)),
        (None, Some(applied)) => {
            let body = body.child(outcome(look, applied, state.removing, chord.as_ref()));
            body.child(plain("snap-shot-review-again", "Review changes", review))
        }
        (None, None) => {
            let words = "Allow talia to read your desktop settings. You'll review any changes \
                         here before saving.";
            let desktop_has = desktop.shortcut_binding.is_some() || chord.is_some();
            body.child(said(look, words).key("snap-shot-review"))
                .children(
                    desktop_has
                        .then(|| plain("snap-shot-review-changes", "Review changes", review)),
                )
        }
    }
}

fn outcome(
    look: &Look,
    applied: &Result<Applied, String>,
    removed: bool,
    chord: Option<&rune::Shortcut>,
) -> El {
    let words = match applied {
        Ok(Applied {
            warning: Some(_), ..
        }) => "Saved, but the shortcut needs attention. Check Advanced for help.".to_owned(),
        Ok(_) if removed => "Shortcut removed.".to_owned(),
        Ok(_) => chord.map_or_else(
            || "Shortcut saved.".to_owned(),
            |chord| format!("Use {chord} from another app to capture a window."),
        ),
        Err(_) => "Couldn't save your shortcut. Review the changes and try again.".to_owned(),
    };
    let more = match applied {
        Ok(Applied {
            warning: Some(warning),
            ..
        }) => Some((*warning).to_owned()),
        Ok(Applied {
            backup_path: Some(path),
            ..
        }) => Some(format!("Backup: {}", path.display())),
        Ok(_) => None,
        Err(why) => Some(why.clone()),
    };
    col()
        .key("snap-shot-outcome")
        .gap(4.0)
        .child(said(look, words).key("snap-shot-result"))
        .children(more.map(|more| said(look, more).key("snap-shot-result-more")))
}

/// The settings file, the line by hand, and taking it out again.
fn config_advanced(look: &Look, app: &App, desktop: &setup::State) -> Vec<El> {
    let mut rows = Vec::new();
    if let Some(path) = &desktop.shortcut_config_path {
        rows.push(said(look, format!("Settings file: {}", path.display())).key("snap-shot-file"));
    }
    if desktop.backend == Some(Backend::Niri) {
        rows.push(
            said(look, "talia also reads any files included by this file.")
                .key("snap-shot-includes"),
        );
    }
    if let Some(binding) = desktop.shortcut_binding.clone() {
        let copied = app.snap.linux.copied;
        rows.push(
            text(binding.clone())
                .font(SMALL.mono())
                .color(look.text)
                .wrap()
                .key("snap-shot-binding"),
        );
        rows.push(
            Button::new(if copied { "Copied" } else { "Copy shortcut" })
                .variant(Variant::Ghost)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(move |_: &mut App, tx: &mut Tx| {
                    tx.copy_then(binding.clone(), |app: &mut App, said, _| {
                        app.snap.linux.copied = said.is_ok();
                    });
                })
                .key("snap-shot-copy"),
        );
    }
    rows.push(
        Button::new("Remove shortcut…")
            .variant(Variant::Ghost)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(|app: &mut App| {
                app.snap.linux.removing = true;
                app.preview_snapshot_config(Operation::Remove, None);
            })
            .key("snap-shot-remove"),
    );
    if let Some(name) = desktop.desktop_name() {
        let words = format!(
            "Turn capture off in talia to stop it. Remove the shortcut from {name} to free up \
             the keys."
        );
        rows.push(said(look, words).key("snap-shot-off-note"));
    }
    rows
}

fn advanced(look: &Look, app: &App, rows: Vec<El>) -> Option<El> {
    if rows.is_empty() {
        return None;
    }
    let open = app.snap.linux.advanced;
    let toggle = Button::new("Advanced")
        .variant(Variant::Ghost)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(move |app: &mut App| app.snap.linux.advanced = !open)
        .key("snap-shot-advanced")
        .checked(open);
    Some(
        col()
            .key("snap-shot-advanced-part")
            .gap(6.0)
            .items_start()
            .child(toggle)
            .children(if open { rows } else { Vec::new() }),
    )
}

pub(crate) fn dialog(look: &Look, app: &App, desktop: &setup::State, step: Step) -> El {
    let title = desktop.desktop_name().map_or_else(
        || "Set up snapshots".to_owned(),
        |name| format!("Set up snapshots for {name}"),
    );
    let was_on = app.snap.was_on();
    let busy = app.snap.linux.busy;
    let (heading, words) = match step {
        Step::Access => access_words(desktop),
        Step::Shortcut => (
            "Choose your shortcut",
            if in_config(desktop) {
                "Click the shortcut, then press the keys you want."
            } else {
                "Choose your keys, then approve the permission prompt if asked."
            }
            .to_owned(),
        ),
    };
    let mut middle = Vec::new();
    let mut under = Vec::new();
    match step {
        Step::Access => {
            if app.snap.linux.checked && !busy {
                middle.push(said(look, desktop.check_message()).key("snap-shot-checked"));
            }
            under = access_advanced(look, desktop);
        }
        Step::Shortcut => {
            if in_config(desktop) {
                middle.push(recorder(look, app).items_start().key("snap-shot-keys"));
                middle.extend(
                    desktop
                        .shortcut_status()
                        .map(|words| said(look, words).key("snap-shot-desktop-said")),
                );
                middle.push(config(look, app, desktop));
                under = config_advanced(look, app, desktop);
            } else {
                middle.push(keys(look, app, desktop).items_start().key("snap-shot-keys"));
            }
        }
    }
    if app.snap.linux.error.is_some() {
        middle.push(
            said(
                look,
                "Couldn't finish this step. Try again or check Advanced for help.",
            )
            .key("snap-shot-error"),
        );
    }
    if let Some(error) = &app.snap.linux.error {
        under.push(said(look, error.clone()).key("snap-shot-error-more"));
    }
    let close = Button::new(if was_on { "Close" } else { "Finish later" })
        .variant(Variant::Secondary)
        .size(Size::Xs)
        .build(look.paint())
        .on_press(|app: &mut App| app.close_snapshot_setup(false))
        .key("snap-shot-later");
    let next = match step {
        _ if busy => Some(said(look, "Working…").key("snap-shot-busy")),
        Step::Access => {
            let (label, next) = next_of(desktop);
            Some(
                Button::new(label)
                    .variant(Variant::Default)
                    .size(Size::Xs)
                    .build(look.paint())
                    .on_press(move |app: &mut App| match next {
                        Next::Set(action) => app.snapshot_setup(action),
                        Next::Check => {
                            app.snap.linux.checked = true;
                            app.check_snapshot_desktop();
                        }
                        Next::Continue => app.open_snapshot_setup(Step::Shortcut, was_on),
                    })
                    .key("snap-shot-continue"),
            )
        }
        Step::Shortcut => (desktop.shortcut_ready(false)
            || Choices::of(&app.snapshot_device()).shortcut.is_none())
        .then(|| {
            Button::new("Done")
                .variant(Variant::Default)
                .size(Size::Xs)
                .build(look.paint())
                .on_press(|app: &mut App| app.close_snapshot_setup(true))
                .key("snap-shot-done")
        }),
    };
    let back = (step == Step::Shortcut).then(|| {
        Button::new("Back")
            .variant(Variant::Secondary)
            .size(Size::Xs)
            .build(look.paint())
            .on_press(move |app: &mut App| app.open_snapshot_setup(Step::Access, was_on))
            .key("snap-shot-back")
    });
    col()
        .key("snap-shot-setup")
        .role("dialog")
        .label("Set up snapshots")
        .gap(12.0)
        .padding(24.0)
        .radius(12.0)
        .border(1.0, look.line)
        .fill(look.raised)
        .child(
            text(title)
                .font(TITLE)
                .color(look.muted)
                .key("snap-shot-title"),
        )
        .child(
            text(heading)
                .font(TITLE)
                .color(look.text)
                .key("snap-shot-heading"),
        )
        .child(said(look, words).key("snap-shot-words"))
        .child(
            col()
                .key("snap-shot-step")
                .gap(8.0)
                .items_start()
                .children(middle),
        )
        .children(advanced(look, app, under))
        .child(
            row()
                .key("snap-shot-buttons")
                .gap(8.0)
                .pt(6.0)
                .justify_end()
                .children(back)
                .child(close)
                .children(next),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_shows_the_lines_that_differ_and_two_around_them() {
        let before = "a\nb\nc\nd\ne\nf\n";
        let after = "a\nb\nc\nnew\nd\ne\nf\n";
        assert_eq!(
            changed(before, after),
            [(' ', "b"), (' ', "c"), ('+', "new"), (' ', "d"), (' ', "e")]
        );
        assert_eq!(changed(after, before)[2], ('-', "new"));
        assert!(changed(before, before).iter().all(|(sign, _)| *sign == ' '));
    }
}

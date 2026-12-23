//! The SnapShots page (`SnapShotSettings.tsx`) and its set-up (`SnapShotSetupDialog.tsx`). A
//! system that cannot do a thing has no control for it.

use rune::privacy::{self, Permission};
use rune::{El, ShortcutError, col, row, text};
use rune_kit::{Button, ButtonVariant, ShortcutRecorder, shortcut_error_message};

use crate::app::notices::Notice;
use crate::app::snapshot_settings::{Bound, Choices, Sound, Step, unfit};
use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};
use crate::preferences_view::marked;
use crate::settings_page::{card, heading, setting, setting_noted, switch};

pub(crate) fn page(look: &Look, app: &App, main: &Main) -> El {
    let page = col().key("settings-snap-shot").gap(16.0);
    let choices = Choices::of(main.device());
    let Some(desktop) = app.snapshots.as_deref() else {
        let words = setting(
            look,
            "Enable snapshots",
            "Not supported on this platform.",
            None,
            Vec::new(),
        );
        return page.child(section(look, "Capture", vec![words]));
    };
    if desktop.linux().is_some() {
        return match &app.snap.linux.desktop {
            Some(desktop) => crate::snapshot_linux_view::page(look, app, main, desktop),
            // The thread that asks the desktop has not answered yet.
            None => page.child(said(look, "Checking this desktop…").key("snap-shot-looking")),
        };
    }
    if let Some(step) = app.snap.step {
        return page.child(setup(look, app, step));
    }
    let on = choices.enabled;
    let about = "Capture a window and attach it to your current draft.";
    let toggle = switch(look, on)
        .key("snap-shot-enable")
        .label("Enable snapshots")
        .on_press(move |app: &mut App| app.set_snapshots_enabled(!on));
    let enable = col()
        .child(setting(look, "Enable snapshots", about, None, vec![toggle]))
        .child(
            col()
                .px(16.0)
                .pb(14.0)
                .gap(8.0)
                .items_start()
                .child(said(look, status(app, &choices)).key("snap-shot-status"))
                .children((on && !complete(app)).then(|| {
                    button(
                        look,
                        "snap-shot-set-up",
                        "Set up",
                        ButtonVariant::Neutral,
                        |app| {
                            app.open_snapshot_setup(Step::Access, true);
                        },
                    )
                })),
        );
    let mut capture = vec![marked(look, main, "snap-shot-enabled", enable)];
    if on {
        capture.push(shortcut(look, app));
    }
    let page = page.child(section(look, "Capture", capture));
    if !on {
        return page;
    }
    let mut feedback = vec![sound(look, &choices)];
    if desktop.can_flash() {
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
    page.child(section(look, "Feedback", feedback))
}

pub(crate) fn section(look: &Look, name: &str, rows: Vec<El>) -> El {
    col()
        .key(format!("section-{name}"))
        .gap(10.0)
        .child(heading(look, name))
        .child(card(look, rows))
}

pub(crate) fn said(look: &Look, words: impl Into<String>) -> El {
    text(words.into())
        .role("status")
        .font(SMALL.lh(18.0))
        .color(look.muted)
        .wrap()
}

fn button(
    look: &Look,
    key: &'static str,
    label: &str,
    variant: ButtonVariant,
    press: fn(&mut App),
) -> El {
    Button::new(label)
        .variant(variant)
        .on_press(press)
        .build(&look.kit)
        .key(key)
}

/// The Mac has not said that this app may look at the screen.
fn may_not_look(app: &App) -> bool {
    app.snapshots
        .as_deref()
        .is_some_and(|desktop| desktop.needs_screen_recording())
        && !privacy::status(Permission::ScreenRecording).is_granted()
}

fn complete(app: &App) -> bool {
    // A shortcut that was cleared is a choice too.
    let cleared = Choices::of(&app.snapshot_device()).shortcut.is_none();
    !may_not_look(app) && (cleared || matches!(app.snap.bound, Bound::On | Bound::Binding))
}

fn status(app: &App, choices: &Choices) -> &'static str {
    if !choices.enabled {
        return "Turn this on to set up snapshots.";
    }
    if may_not_look(app) {
        return "Capture needs attention";
    }
    match app.snap.bound {
        Bound::Binding => "Waiting for shortcut permission",
        Bound::On => "Ready to capture",
        Bound::Off if choices.shortcut.is_none() => "Ready to capture",
        Bound::Off | Bound::Failed(_) => "Finish shortcut setup",
    }
}

/// What the system said of the shortcut.
fn of_shortcut(app: &App) -> Option<String> {
    if app.snap.recorder.is_recording() {
        return Some("Press your shortcut. Esc cancels.".to_owned());
    }
    if let Some(error) = app.main().and_then(Main::snapshot_refusal) {
        return Some(why(error));
    }
    Some(match &app.snap.bound {
        Bound::Off => return None,
        Bound::Binding => "Checking shortcut…".to_owned(),
        // Niri's and Hyprland's keys are a line of their config, saved or not.
        Bound::On if keys_in_config(app) => return None,
        Bound::On => "Shortcut saved".to_owned(),
        Bound::Failed(error) => why(error),
    })
}

fn keys_in_config(app: &App) -> bool {
    app.snap
        .linux
        .desktop
        .as_ref()
        .is_some_and(crate::snapshot_linux_view::in_config)
}

fn why(error: &ShortcutError) -> String {
    match error {
        ShortcutError::Conflict => "Another app already uses this shortcut.".to_owned(),
        ShortcutError::Unsupported => {
            "Global shortcuts aren't available in this session. Use Take snapshot from the \
             command palette, or choose another shortcut."
                .to_owned()
        }
        error => format!("The shortcut is not set: {error}."),
    }
}

pub(crate) fn recorder(look: &Look, app: &App) -> El {
    let state = &app.snap.recorder;
    let field = ShortcutRecorder::new("snap-shot-shortcut", state, |app: &mut App| {
        &mut app.snap.recorder
    })
    .label("SnapShot shortcut")
    .width(200.0)
    .error_message(|error, chord| match error {
        // Refused here, in words of its own; Rune's own refusal is for a chord without ⌘, ⌃
        // or ⌥.
        ShortcutError::InvalidAccelerator(words)
            if chord.is_some_and(|chord| chord.require_modifier().is_ok()) =>
        {
            words.clone()
        }
        error => shortcut_error_message(error, chord),
    })
    .on_change(|app: &mut App, chord, _| {
        let rules = app.main_mut().map(|main| main.rules());
        let rules = rules.as_deref().unwrap_or_default();
        if let Some(why) = chord.and_then(|chord| unfit(chord, rules)) {
            return Err(ShortcutError::InvalidAccelerator(why));
        }
        app.set_snapshot_shortcut(chord);
        Ok(())
    })
    .build(&look.kit);
    let again = matches!(app.snap.bound, Bound::Failed(_)).then(|| {
        button(
            look,
            "snap-shot-again",
            "Try again",
            ButtonVariant::Neutral,
            |app| {
                app.sync_snapshot_shortcut();
            },
        )
    });
    col()
        .gap(6.0)
        .items_end()
        .child(field)
        .children(of_shortcut(app).map(|words| said(look, words).key("snap-shot-bound")))
        .children(again)
}

fn shortcut(look: &Look, app: &App) -> El {
    let about = "Capture the window you're using without switching apps.";
    setting(look, "Shortcut", about, None, vec![recorder(look, app)])
}

pub(crate) fn sound(look: &Look, choices: &Choices) -> El {
    let one = |key: &'static str, label: &'static str, sound: Option<Sound>| {
        let chosen = choices.sound == sound;
        let variant = if chosen {
            ButtonVariant::Submit
        } else {
            ButtonVariant::Neutral
        };
        Button::new(label)
            .variant(variant)
            .on_press(move |app: &mut App| app.set_snapshot_sound(sound))
            .build(&look.kit)
            .key(key)
            .checked(chosen)
    };
    let choices = row()
        .gap(4.0)
        .child(one("snap-shot-whoosh", "Whoosh", Some(Sound::Whoosh)))
        .child(one("snap-shot-click", "Click", Some(Sound::Click)))
        .child(one("snap-shot-silent", "None", None));
    setting(
        look,
        "Sound",
        "Choose the sound played when capture starts.",
        None,
        vec![choices],
    )
}

/// One permission of the Mac's, with the button that asks for it.
fn permission(
    look: &Look,
    title: &str,
    about: &str,
    granted: bool,
    key: &'static str,
    ask: fn(&mut App),
    asked: Option<bool>,
) -> El {
    let control = if granted {
        said(look, "Allowed").key(key)
    } else {
        button(look, key, "Allow", ButtonVariant::Neutral, ask)
    };
    // What the press did, until the answer is known.
    let waiting = asked.filter(|_| !granted).map(|opened| {
        let words = if opened {
            format!(
                "Asked. If macOS asks, answer there. System Settings was opened: turn on talia \
                 under Privacy & Security, {title}."
            )
        } else {
            format!(
                "Asked. System Settings could not be opened: turn on talia there under Privacy \
                 & Security, {title}."
            )
        };
        said(look, words).key("snap-shot-asked")
    });
    setting_noted(look, title, about, waiting, None, vec![control])
}

fn allow(app: &mut App, which: Permission, title: &str) {
    // The system asks once; after that only its settings change the answer.
    privacy::request(which, |_| {});
    let opened = privacy::open_privacy_settings(which).is_ok();
    app.snap.asked.insert(which, opened);
    if !opened && let Some(main) = app.main_mut() {
        main.notify(
            Notice::error("Unable to open System Settings")
                .text(format!("Allow talia under Privacy & Security, {title}.")),
        );
    }
}

fn setup(look: &Look, app: &App, step: Step) -> El {
    let mac = app
        .snapshots
        .as_deref()
        .is_some_and(|desktop| desktop.needs_screen_recording());
    let waiting = may_not_look(app);
    let (title, words) = match step {
        Step::Access if waiting => (
            "Allow snapshots",
            "Allow each permission, then continue. macOS may ask you to restart talia.",
        ),
        Step::Access => (
            "Allow snapshots",
            "talia can capture the window you're using.",
        ),
        Step::Shortcut => (
            "Choose your shortcut",
            "Click the shortcut, then press the keys you want.",
        ),
    };
    let middle = match step {
        Step::Access if mac => Some(card(
            look,
            vec![permission(
                look,
                "Screen Recording",
                "Capture the window you're using.",
                !waiting,
                "snap-shot-allow-screen",
                |app| allow(app, Permission::ScreenRecording, "Screen Recording"),
                app.snap.asked.get(&Permission::ScreenRecording).copied(),
            )],
        )),
        Step::Access => None,
        Step::Shortcut => Some(recorder(look, app).items_start()),
    };
    let close = button(
        look,
        "snap-shot-later",
        if app.snap.was_on() {
            "Close"
        } else {
            "Finish later"
        },
        ButtonVariant::Neutral,
        |app| app.close_snapshot_setup(false),
    );
    let next = match step {
        Step::Access if waiting => None,
        Step::Access => Some(button(
            look,
            "snap-shot-continue",
            "Continue",
            ButtonVariant::Submit,
            |app| {
                let was_on = app.snap.was_on();
                app.open_snapshot_setup(Step::Shortcut, was_on);
            },
        )),
        // Not before the system has said that the shortcut is taken.
        Step::Shortcut => (!waiting
            && (app.snap.bound == Bound::On
                || Choices::of(&app.snapshot_device()).shortcut.is_none()))
        .then(|| {
            button(
                look,
                "snap-shot-done",
                "Done",
                ButtonVariant::Submit,
                |app| {
                    app.close_snapshot_setup(true);
                },
            )
        }),
    };
    let back = (step == Step::Shortcut).then(|| {
        button(
            look,
            "snap-shot-back",
            "Back",
            ButtonVariant::Neutral,
            |app| {
                let was_on = app.snap.was_on();
                app.open_snapshot_setup(Step::Access, was_on);
            },
        )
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
        .child(text("Set up snapshots").font(TITLE).color(look.muted))
        .child(text(title).font(TITLE).color(look.text))
        .child(said(look, words))
        .children(middle.map(|middle| middle.key("snap-shot-step")))
        .child(
            // Keyed, so that the buttons stay put when a step has something above them.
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

//! The SnapShots page (`SnapShotSettings.tsx`) and its set-up (`SnapShotSetupDialog.tsx`). A
//! system that cannot do a thing has no control for it.

use rune::privacy::{self, Permission};
use rune::{Color, El, ScrollSpec, ShortcutError, col, el, icon, row, text};
use rune_kit::{Button, ButtonVariant, ShortcutRecorder, shortcut_error_message};

use crate::app::notices::Notice;
use crate::app::snapshot_settings::{Bound, Choices, Sound, Step, lacks_text_leave, unfit};
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL, TITLE};
use crate::preferences_view::marked;
use crate::settings_page::{card, heading, setting, setting_noted, switch};

/// How wide the set-up is.
const WIDTH: f32 = 560.0;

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
    // While it is set up, the dialog has the keys and what the app may read.
    if on && app.snapshot_step().is_none() {
        capture.push(shortcut(look, app));
        let row = app_text(look, app, &choices);
        capture.push(marked(look, main, "snap-shot-accessibility", row));
    }
    let page = page.child(section(look, "Capture", capture));
    if !on {
        return page;
    }
    let chosen = sound(look, &choices);
    let mut feedback = vec![marked(look, main, "snap-shot-sound", chosen)];
    if desktop.can_flash() {
        let flash = choices.flash;
        let toggle = switch(look, flash)
            .key("snap-shot-flash")
            .label("Flash captured window")
            .on_press(move |app: &mut App| app.set_snapshot_flash(!flash));
        let row = setting(
            look,
            "Flash captured window",
            "Show a gentle cue on the captured window.",
            None,
            vec![toggle],
        );
        feedback.push(marked(look, main, "snap-shot-flash", row));
    }
    let moving = choices.animations;
    let toggle = switch(look, moving)
        .key("snap-shot-animations")
        .label("Animate snapshots")
        .on_press(move |app: &mut App| app.set_snapshot_animations(!moving));
    let title = "Animate snapshots";
    let about = "Animate captured windows into your draft.";
    let row = setting(look, title, about, None, vec![toggle]);
    feedback.push(marked(look, main, "snap-shot-animations", row));
    page.child(section(look, "Feedback", feedback))
}

/// Why the switch of the window's text is on and no text comes.
fn text_status(app: &App, choices: &Choices) -> Option<&'static str> {
    let desktop = app.snapshots.as_deref()?;
    if !desktop.can_read_text() {
        return Some("This desktop only provides a screenshot.");
    }
    may_not_read(app, choices).then_some(
        "Allow Accessibility in System Settings, then restart talia. Until then only the picture \
         is added.",
    )
}

fn app_text(look: &Look, app: &App, choices: &Choices) -> El {
    let reads = app
        .snapshots
        .as_deref()
        .is_some_and(|desktop| desktop.can_read_text());
    let on = reads && choices.text;
    // Where no text can be read there is no switch, only the words why.
    let toggle = reads.then(|| {
        switch(look, on)
            .key("snap-shot-text")
            .label("Include app text in snapshots")
            .on_press(move |app: &mut App| app.set_snapshot_text(!on))
    });
    let title = "Include app text in snapshots";
    let about = "Include text and controls when the app makes them available.";
    let control = toggle.into_iter().collect();
    col()
        .child(setting(look, title, about, None, control))
        .children(text_status(app, choices).map(|words| {
            col()
                .px(16.0)
                .pb(14.0)
                .child(said(look, words).key("snap-shot-text-status"))
        }))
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

/// The window's text is wanted and the Mac has not said that it may be read.
fn may_not_read(app: &App, choices: &Choices) -> bool {
    choices.text
        && app
            .snapshots
            .as_deref()
            .is_some_and(|desktop| desktop.can_read_text() && lacks_text_leave(desktop))
}

fn complete(app: &App) -> bool {
    let choices = Choices::of(&app.snapshot_device());
    // A shortcut that was cleared is a choice too.
    let cleared = choices.shortcut.is_none();
    !may_not_look(app)
        && !may_not_read(app, &choices)
        && (cleared || matches!(app.snap.bound, Bound::On | Bound::Binding))
}

fn status(app: &App, choices: &Choices) -> &'static str {
    if !choices.enabled {
        return "Turn this on to set up snapshots.";
    }
    if may_not_look(app) || may_not_read(app, choices) {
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
    let hear = |key: &'static str, label: &'static str, sound: Sound| {
        el().key(key)
            .role("button")
            .focusable(true)
            .label(label)
            .size(24.0, 24.0)
            .radius(6.0)
            .center()
            .hover_fill(look.hover)
            .child(icon(&icons::PLAY, 12.0).color(look.muted))
            .on_press(move |app: &mut App| app.play_snapshot_sound(sound))
    };
    let choices = row()
        .gap(4.0)
        .items_center()
        .child(one("snap-shot-whoosh", "Whoosh", Some(Sound::Whoosh)))
        .child(hear("snap-shot-play-whoosh", "Play Whoosh", Sound::Whoosh))
        .child(one("snap-shot-click", "Click", Some(Sound::Click)))
        .child(hear("snap-shot-play-click", "Play Click", Sound::Click))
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
    app.keep_snapshot_setup();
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

/// The set-up, over the window as in the web app (`SnapShotSetupDialog.tsx`): it holds the
/// keyboard, and Escape or a press beside it ends it as "Finish later" does.
pub(crate) fn dialog(look: &Look, app: &App, window: (f32, f32)) -> Option<El> {
    let desktop = app.snapshots.as_deref()?;
    let card = if desktop.linux().is_some() {
        let desktop = app.snap.linux.desktop.as_ref()?;
        crate::snapshot_linux_view::dialog(look, app, desktop, app.snap.step?)
    } else {
        setup(look, app, app.snapshot_step()?)
    };
    let card = card
        .w((window.0 - 48.0).min(WIDTH))
        .max_h(window.1 - 48.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .box_shadow(look.raised_shadow)
        .modal(true, |app: &mut App| {
            if !app.snap.linux.busy && !app.snapshot_testing() {
                app.close_snapshot_setup(false);
            }
        });
    Some(
        col()
            .key("snap-shot-over")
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

fn setup(look: &Look, app: &App, step: Step) -> El {
    let mac = app
        .snapshots
        .as_deref()
        .is_some_and(|desktop| desktop.needs_screen_recording());
    let choices = Choices::of(&app.snapshot_device());
    let reads = app
        .snapshots
        .as_deref()
        .is_some_and(|desktop| desktop.can_read_text());
    // Upstream continues only with every leave the settings ask for.
    let waiting = may_not_look(app) || may_not_read(app, &choices);
    let (title, words) = match step {
        Step::Access if waiting => (
            "Allow snapshots",
            "Allow each permission, then continue. macOS may ask you to restart talia.",
        ),
        Step::Access if mac => (
            "Allow snapshots",
            "Test a snapshot of the current window. If macOS asks to bypass its window picker, \
             choose Allow. The test image is discarded.",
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
    let screen = || {
        permission(
            look,
            "Screen Recording",
            "Capture the window you're using.",
            !may_not_look(app),
            "snap-shot-allow-screen",
            |app| allow(app, Permission::ScreenRecording, "Screen Recording"),
            app.snap.asked.get(&Permission::ScreenRecording).copied(),
        )
    };
    let accessibility = || {
        permission(
            look,
            "Accessibility",
            if choices.text {
                "Include text and controls from the captured app."
            } else {
                "Optional. Include text and controls from the captured app."
            },
            privacy::status(Permission::Accessibility).is_granted(),
            "snap-shot-allow-text",
            |app| allow(app, Permission::Accessibility, "Accessibility"),
            app.snap.asked.get(&Permission::Accessibility).copied(),
        )
    };
    let middle = match step {
        Step::Access if mac => {
            let mut rows = vec![screen()];
            rows.extend(reads.then(accessibility));
            // Without that leave, the text is switched off here to go on.
            rows.extend(reads.then(|| app_text(look, app, &choices)));
            Some(card(look, rows))
        }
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
        Step::Access if app.snapshot_testing() => {
            Some(said(look, "Working…").key("snap-shot-testing"))
        }
        Step::Access if mac => Some(button(
            look,
            "snap-shot-continue",
            "Test capture and continue",
            ButtonVariant::Submit,
            App::test_snapshot_capture,
        )),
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
        Step::Shortcut => (!may_not_look(app)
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
        .children(
            app.snapshot_test_failure()
                .filter(|_| step == Step::Access)
                .map(|why| said(look, why).role("alert").key("snap-shot-test-failed")),
        )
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

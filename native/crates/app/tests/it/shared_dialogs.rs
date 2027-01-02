//! The dialogs made of the shared part: a press beside one, and a window that is very small. What the
//! part itself does is proved in `talia-native-parts`.

use rune::{ElementInfo, Key, KeyEvent, PhysicalKeyCode, Runtime};
use talia_native::app::issues::IssueViews;
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::connect_switch_scenes::may_everything;
use talia_native::scenes;
use talia_native_client::first_run::Look;

use crate::double_press::{middle, press, wait};
use crate::held_keys::{ENTER, has_the_keyboard, hit};
use crate::starts::press_beside;
use crate::{FRAME, scene, scene_in, settle};

/// The one of that name, whatever its key says behind a colon.
fn seen(runtime: &Runtime<App>, name: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter().filter(|one| !one.exiting);
    all.find(|one| one.key.as_deref().and_then(|key| key.split(':').next()) == Some(name))
}

fn empties(runtime: &mut Runtime<App>, field: &str) {
    runtime.click(field);
    runtime.key(KeyEvent::from(Key::End));
    for _ in 0..40 {
        runtime.key(KeyEvent::from(Key::Backspace));
    }
    settle(runtime);
}

#[test]
fn a_press_beside_closes_what_holds_nothing_typed() {
    for (name, dialog) in [
        ("handoff", "handoff-dialog"),
        ("publish-done", "publish-dialog"),
        ("shortcut-sheet", "shortcut-sheet"),
        ("usage-model", "usage-model"),
        ("usage-source-add", "usage-source-dialog"),
        ("snapshot-settings-set-up", "snap-shot-setup"),
        ("browser-import", "browser-import"),
        ("generators-models", "generator-models-dialog"),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        assert!(seen(&runtime, dialog).is_some(), "{name}");
        press_beside(&mut runtime);
        assert!(seen(&runtime, dialog).is_none(), "{name}: it stays");
    }
}

#[test]
fn a_press_beside_loses_nothing_that_was_typed() {
    let mut runtime = scene("add-secret");
    press_beside(&mut runtime);
    assert!(seen(&runtime, "add-secret").is_some(), "the secret is lost");

    crate::still::forget();
    let mut runtime = scene("add-elsewhere");
    press_beside(&mut runtime);
    assert!(seen(&runtime, "add-dialog").is_some(), "the ticks are lost");

    crate::still::forget();
    let mut runtime = scene("generators-add");
    press_beside(&mut runtime);
    assert!(
        seen(&runtime, "generator-dialog").is_some(),
        "the key is lost"
    );

    crate::still::forget();
    let mut runtime = scene("voice-key");
    runtime.key(KeyEvent::from(Key::Text("a".to_owned())));
    settle(&mut runtime);
    press_beside(&mut runtime);
    assert!(
        seen(&runtime, "voice-key").is_some(),
        "the provider's key is lost"
    );

    crate::still::forget();
    let mut runtime = scene("usage-source-add");
    crate::providers::type_in(&mut runtime, "usage-key", "a");
    press_beside(&mut runtime);
    assert!(
        seen(&runtime, "usage-source-dialog").is_some(),
        "the key is lost"
    );

    crate::still::forget();
    let mut runtime = scene("publish");
    press_beside(&mut runtime);
    assert!(
        seen(&runtime, "publish-dialog").is_some(),
        "the name is lost"
    );
    empties(&mut runtime, "publish-name");
    press_beside(&mut runtime);
    assert!(seen(&runtime, "publish-dialog").is_none(), "it stays");
}

#[test]
fn a_press_beside_a_view_s_name_closes_it_only_as_it_was_offered() {
    let mut runtime = scene("issues");
    let open = |runtime: &mut Runtime<App>| {
        let main = runtime.state.main_mut().expect("the main screen");
        main.name_view::<IssueViews>(false);
        settle(runtime);
        assert!(seen(runtime, "view-dialog").is_some());
    };
    open(&mut runtime);
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    settle(&mut runtime);
    press_beside(&mut runtime);
    assert!(seen(&runtime, "view-dialog").is_some(), "the name is lost");
    runtime.key(KeyEvent::from(Key::Escape));
    settle(&mut runtime);
    assert!(seen(&runtime, "view-dialog").is_none());
    open(&mut runtime);
    press_beside(&mut runtime);
    assert!(seen(&runtime, "view-dialog").is_none(), "it stays");
}

/// It says that it can be closed, and "Cancel" is off.
#[test]
fn a_press_beside_closes_what_is_being_published() {
    let mut runtime = scene("publish");
    runtime.click("publish-submit");
    settle(&mut runtime);
    let cancel = seen(&runtime, "publish-cancel").expect("the dialog");
    assert!(cancel.disabled);
    press_beside(&mut runtime);
    assert!(seen(&runtime, "publish-dialog").is_none(), "it stays");
}

/// The first press was for what the question came over.
#[test]
fn a_double_click_does_not_clone_and_move() {
    let mut runtime = scene("add-elsewhere");
    let go = seen(&runtime, "add-go").expect("the button").rect;
    let files = |runtime: &mut Runtime<App>, files| {
        let main = runtime.state.main_mut().expect("the main screen");
        let form = main.handoff.add.as_mut().expect("the question");
        std::mem::replace(&mut form.files, files)
    };
    // While they are listed the button is off, so this press is for nothing.
    let listed = files(&mut runtime, None);
    settle(&mut runtime);
    press(&mut runtime, middle(go));
    files(&mut runtime, listed);
    runtime.update(|_, _| ());
    runtime.frame(FRAME);
    press(&mut runtime, middle(go));
    assert!(seen(&runtime, "add-dialog").is_some(), "it went unread");
    wait(&mut runtime, 1.1);
    press(&mut runtime, middle(go));
    settle(&mut runtime);
    assert!(seen(&runtime, "add-dialog").is_none(), "it stays");
}

/// It lies over the list, where several machines can have a route of that name.
#[test]
fn the_question_about_a_route_names_its_machine() {
    let runtime = scene("connect-routes-remove");
    let words = seen(&runtime, "remove-route-question-words").and_then(|one| one.text);
    let meant = "A route to Workshop: https://workshop.example.ts.net:8443";
    assert_eq!(words.as_deref(), Some(meant));
}

/// The questions about a machine and about a route to it.
#[test]
fn a_question_on_the_page_of_the_environments_takes_no_quick_press_and_goes_with_the_page() {
    for (name, question, [no, yes]) in [
        (
            "machine-off-question",
            "switch-off-question",
            ["switch-off-cancel", "switch-off-confirm"],
        ),
        (
            "connect-routes-remove",
            "remove-route-question",
            ["remove-route-cancel", "remove-route-confirm"],
        ),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        assert!(has_the_keyboard(&runtime, no), "{name}");
        let place = middle(seen(&runtime, yes).expect("the button").rect);
        // It comes anew, to a pointer that rests there.
        let machines = &mut runtime.state.machines;
        let off = machines.switching_off.take();
        let route = off.is_none();
        runtime.state.ask_to_remove_way(None);
        settle(&mut runtime);
        assert!(seen(&runtime, question).is_none(), "{name}");
        runtime.pointer_move(place[0], place[1]);
        runtime.update(move |app, _| {
            app.machines.switching_off = off;
            if route {
                app.ask_to_remove_way(Some(("workshop", "https://workshop.example.ts.net:8443")));
            }
        });
        runtime.frame(FRAME);
        press(&mut runtime, place);
        settle(&mut runtime);
        assert!(seen(&runtime, question).is_some(), "{name}: it went unread");
        runtime.key(KeyEvent::from(Key::Escape));
        settle(&mut runtime);
        assert!(seen(&runtime, question).is_none(), "{name}: it stays");
        let page = runtime.state.main().and_then(Main::settings_page);
        assert_eq!(page, Some(Page::Environments), "{name}");

        crate::still::forget();
        let mut runtime = scene(name);
        for page in [Page::General, Page::Environments] {
            let main = runtime.state.main_mut().expect("the main screen");
            main.open_settings(page);
            settle(&mut runtime);
            assert!(seen(&runtime, question).is_none(), "{name}: {page:?}");
        }
    }
}

#[test]
fn an_answer_on_its_way_dims_not_now() {
    for (name, held) in [("join-question", false), ("join-question-saving", true)] {
        crate::still::forget();
        let runtime = scene(name);
        let later = seen(&runtime, "join-later").expect("the button");
        assert_eq!(later.disabled, held, "{name}");
    }
}

/// So the second Return on a model's row closes them, and opens no prices.
#[test]
fn the_details_of_a_model_open_with_the_keyboard_at_their_cross() {
    let mut runtime = scene("usage");
    let row = "usage-model-row-claude-claude-opus-5-5";
    runtime.update(move |_, tx| tx.scroll_into_view(row));
    settle(&mut runtime);
    runtime.click(row);
    settle(&mut runtime);
    assert!(has_the_keyboard(&runtime, "usage-model-close"));
    runtime.key(KeyEvent::from(Key::Enter));
    settle(&mut runtime);
    assert!(seen(&runtime, "usage-model").is_none());
    assert!(seen(&runtime, "usage-prices").is_none());
}

/// What sends something to a company or deletes it opens with the keyboard at "Cancel".
#[test]
fn a_question_about_the_voice_begins_at_no() {
    for (name, no) in [
        ("voice-consent", "voice-cancel"),
        ("voice-key-remove", "voice-key-cancel"),
        ("speech-model-delete", "model-keep"),
        ("reader-consent", "reader-cancel"),
        ("reader-timing-delete", "reader-timing-keep"),
    ] {
        crate::still::forget();
        let runtime = scene(name);
        assert!(has_the_keyboard(&runtime, no), "{name}");
    }
}

/// A question is left with a button or Escape alone.
#[test]
fn a_press_beside_a_question_does_nothing() {
    for (name, card) in [
        ("join-question", "join-card"),
        ("usage-credit", "reset-credit"),
        ("scheduled-delete", "delete-task"),
        ("terminal-close", "terminal-close"),
        ("voice-consent", "voice-consent"),
        ("voice-key-remove", "voice-key"),
        ("speech-model-delete", "model-delete-question"),
        ("reader-consent", "reader-consent"),
        ("reader-timing-delete", "reader-timing-question"),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        press_beside(&mut runtime);
        assert!(seen(&runtime, card).is_some(), "{name}");
    }
}

#[test]
fn every_button_of_a_foot_is_in_the_smallest_window() {
    let small = (400.0, 360.0);
    for (name, card, buttons) in [
        ("add-secret", "add-secret", ["secret-cancel", "secret-add"]),
        ("add-elsewhere", "add-dialog", ["add-cancel", "add-go"]),
        (
            "usage-source-add",
            "usage-source-dialog",
            ["usage-source-cancel", "usage-source-add"],
        ),
        (
            "usage-source-remove",
            "usage-remove",
            ["usage-remove-cancel", "usage-remove-confirm"],
        ),
        (
            "issues-view-name",
            "view-dialog",
            ["view-cancel", "view-keep"],
        ),
        (
            "handoff",
            "handoff-dialog",
            ["handoff-cancel", "handoff-move"],
        ),
        (
            "publish",
            "publish-dialog",
            ["publish-cancel", "publish-submit"],
        ),
        (
            "publish-done",
            "publish-dialog",
            ["publish-open", "publish-close"],
        ),
        ("join-question", "join-card", ["join-later", "join-add"]),
        (
            "join-question-no-match",
            "join-card",
            ["join-later", "join-reject"],
        ),
        (
            "usage-credit",
            "reset-credit",
            ["keep-credit", "confirm-credit"],
        ),
        (
            "scheduled-delete",
            "delete-task",
            ["task-delete-no", "task-delete-yes"],
        ),
        (
            "usage-model",
            "usage-model",
            ["usage-model-close", "usage-model-set-price"],
        ),
        (
            "shortcut-sheet",
            "shortcut-sheet",
            ["shortcut-sheet-close"; 2],
        ),
        (
            "settings-maintenance-ask",
            "delete-now-question",
            ["delete-now-cancel", "delete-now-confirm"],
        ),
        (
            "settings-maintenance-ask-changed",
            "delete-now-question",
            ["delete-now-changed", "delete-now-confirm"],
        ),
        (
            "settings-maintenance-background",
            "background-dialog",
            ["background-reset-all", "background-done"],
        ),
        (
            "settings-maintenance-database-ask",
            "database-question",
            ["database-cancel", "database-confirm"],
        ),
        (
            "settings-maintenance-old-tool-calls",
            "old-tool-calls-question",
            ["old-tool-calls-cancel", "old-tool-calls-confirm"],
        ),
        (
            "settings-diagnostics-stop",
            "signal-question",
            ["signal-cancel", "signal-confirm"],
        ),
        (
            "settings-local-environment",
            "local-environment-question",
            ["local-environment-cancel", "local-environment-confirm"],
        ),
        (
            "machine-off-question",
            "switch-off-question",
            ["switch-off-cancel", "switch-off-confirm"],
        ),
        (
            "connect-routes-remove",
            "remove-route-question",
            ["remove-route-cancel", "remove-route-confirm"],
        ),
        (
            "connect-deregister",
            "connect-deregister-question",
            ["connect-deregister-cancel", "connect-deregister-confirm"],
        ),
        (
            "connect-sign-out",
            "connect-sign-out-question",
            ["connect-sign-out-cancel", "connect-sign-out-confirm"],
        ),
        (
            "snapshot-settings-set-up",
            "snap-shot-setup",
            ["snap-shot-later"; 2],
        ),
        (
            "snapshot-settings-linux-gnome",
            "snap-shot-setup",
            ["snap-shot-later", "snap-shot-continue"],
        ),
        (
            "snapshot-settings-linux-niri",
            "snap-shot-setup",
            ["snap-shot-back", "snap-shot-done"],
        ),
        (
            "settings-browser-clear",
            "browser-profile-question",
            ["browser-profile-cancel", "browser-profile-confirm"],
        ),
        (
            "browser-import",
            "browser-import",
            ["browser-import-leave", "browser-import-start"],
        ),
        (
            "browser-import-problem",
            "browser-import",
            ["browser-import-error", "browser-import-start"],
        ),
        (
            "generators-remove",
            "remove-generator",
            ["generator-keep", "generator-remove-confirm"],
        ),
        (
            "generators-add",
            "generator-dialog",
            ["generator-cancel", "generator-connect"],
        ),
        (
            "generators-use",
            "generator-dialog",
            ["generator-back", "generator-done"],
        ),
        (
            "generators-models",
            "generator-models-dialog",
            ["generator-refresh", "generator-models-done"],
        ),
        (
            "terminal-close",
            "terminal-close",
            ["close-cancel", "close-confirm"],
        ),
        (
            "voice-consent",
            "voice-consent",
            ["voice-cancel", "voice-use"],
        ),
        (
            "voice-key",
            "voice-key",
            ["voice-key-cancel", "voice-key-save"],
        ),
        (
            "voice-key-remove",
            "voice-key",
            ["voice-key-cancel", "voice-key-save"],
        ),
        (
            "speech-model-delete",
            "model-delete-question",
            ["model-keep", "model-delete-yes"],
        ),
        (
            "reader-consent",
            "reader-consent",
            ["reader-cancel", "reader-use"],
        ),
        (
            "reader-timing-delete",
            "reader-timing-question",
            ["reader-timing-keep", "reader-timing-remove"],
        ),
        (
            "appearance-package-remove",
            "remove-themes",
            ["theme-leaving-cancel", "theme-leaving-remove"],
        ),
        (
            "pull-stack-question",
            "stack-question",
            ["stack-cancel", "stack-confirm"],
        ),
        (
            "access-tailscale-setup",
            "tailscale-question",
            ["tailscale-no", "tailscale-yes"],
        ),
        (
            "access-tailscale-refused",
            "tailscale-question",
            ["tailscale-question-error", "tailscale-yes"],
        ),
        (
            "access-tailscale-disable",
            "tailscale-question",
            ["tailscale-no", "tailscale-yes"],
        ),
    ] {
        crate::still::forget();
        let runtime = scene_in(name, small, || scenes::NOW);
        for key in [card].into_iter().chain(buttons) {
            let one = seen(&runtime, key).unwrap_or_else(|| panic!("{name}: no {key}"));
            let [x, y, wide, high] = one.rect;
            let inside = x >= 0.0 && y >= 0.0 && x + wide <= small.0 && y + high <= small.1;
            assert!(inside, "{name}: {key} at {:?}", one.rect);
            let whole = { one.rect.iter().zip(one.visible) }.all(|(a, b)| (a - b).abs() < 1.0);
            assert!(whole, "{name}: {key} is cut to {:?}", one.visible);
        }
    }
}

/// Both choices of "Publish repository", under each other, over a foot that stays.
#[test]
fn both_choices_of_a_new_repository_can_be_read_in_the_smallest_window() {
    let small = (400.0, 360.0);
    let mut runtime = scene_in("publish", small, || scenes::NOW);
    let whole = |one: &ElementInfo| {
        let mut sides = one.rect.iter().zip(one.visible);
        sides.all(|(a, b)| (a - b).abs() < 1.0)
    };
    let choices = ["publish-visibility", "publish-protocol"];
    let mut read = [false; 2];
    for _ in 0..40 {
        for (choice, read) in choices.iter().zip(&mut read) {
            *read |= seen(&runtime, choice).is_some_and(|one| whole(&one));
        }
        for button in ["publish-cancel", "publish-submit"] {
            let one = seen(&runtime, button).unwrap_or_else(|| panic!("no {button}"));
            assert!(whole(&one), "{button} is cut to {:?}", one.visible);
        }
        runtime.wheel(200.0, 180.0, -20.0);
        settle(&mut runtime);
    }
    assert_eq!(read, [true; 2], "{choices:?}");
    let [who, how] = choices.map(|key| seen(&runtime, key).expect("a choice").rect);
    assert!(who[1] + who[3] <= how[1], "{who:?} lies over {how:?}");
    let words = |words: &str| {
        let mut all = runtime.elements().into_iter();
        let found = all.find(|one| one.text.as_deref() == Some(words));
        found.unwrap_or_else(|| panic!("no {words}")).rect
    };
    for ([x, _, wide, _], [left, right]) in [(who, ["Private", "Public"]), (how, ["SSH", "HTTPS"])]
    {
        let ([a, _, long, _], [b, _, last, _]) = (words(left), words(right));
        let apart = x <= a && a + long <= b && b + last <= x + wide;
        assert!(apart, "{left} and {right} in {wide}");
    }
}

#[test]
fn a_file_to_copy_is_named_once() {
    let runtime = scene("add-elsewhere");
    let drawn = runtime.elements().into_iter();
    let names = drawn.filter(|one| one.text.as_deref() == Some("notes/local.md"));
    assert_eq!(names.count(), 1);
    let tick = seen(&runtime, "add-file").expect("the first tick");
    assert_eq!(tick.accessible_name.as_deref(), Some(".env"));
}

/// Forms with their own buttons in what scrolls. Each of them is higher than the window.
#[test]
fn page_down_reaches_the_buttons_of_a_form_in_the_smallest_window() {
    let small = (400.0, 360.0);
    for (name, button) in [
        ("settings-devices-pool", "device-cloud-save"),
        ("settings-devices-add", "device-save"),
        ("link-asked-list", "answer-link"),
        ("project-icon-picker", "icon-save"),
    ] {
        crate::still::forget();
        let mut runtime = scene_in(name, small, || scenes::NOW);
        if name == "link-asked-list" {
            // Its list of machines is open, and has the keys.
            runtime.key(KeyEvent::from(Key::Escape));
            settle(&mut runtime);
        }
        let before = seen(&runtime, button).unwrap_or_else(|| panic!("{name}: no {button}"));
        let end = before.rect[1] + before.rect[3];
        assert!(end > small.1, "{name}: {button} ends at {end} already");
        for _ in 0..40 {
            runtime.key(KeyEvent::from(Key::PageDown));
            runtime.frame(FRAME);
        }
        settle(&mut runtime);
        let one = seen(&runtime, button).unwrap_or_else(|| panic!("{name}: no {button}"));
        let whole = { one.rect.iter().zip(one.visible) }.all(|(a, b)| (a - b).abs() < 1.0);
        let ([_, y, _, high], shown) = (one.rect, one.visible);
        assert!(
            whole,
            "{name}: {button} at {y}, {high} high, is cut to {shown:?}"
        );
        assert!(y >= 0.0 && y + high <= small.1, "{name}: {button} at {y}");
    }
}

/// They scroll with the form, and are in sight without that.
#[test]
fn the_buttons_of_the_usage_prices_are_in_sight_in_the_smallest_window() {
    let runtime = scene_in("usage-prices", (400.0, 360.0), || scenes::NOW);
    for button in ["prices-close", "prices-discard", "prices-save"] {
        let one = seen(&runtime, button).unwrap_or_else(|| panic!("no {button}"));
        let whole = { one.rect.iter().zip(one.visible) }.all(|(a, b)| (a - b).abs() < 1.0);
        assert!(
            whole,
            "{button} at {:?} is cut to {:?}",
            one.rect, one.visible
        );
    }
}

#[test]
fn no_icon_and_no_color_is_cut_off_in_a_narrow_window() {
    for (wide, columns) in [(1360.0, 8), (400.0, 7), (320.0, 5)] {
        crate::still::forget();
        let mut runtime = scene_in("project-icon-picker", (wide, 860.0), || scenes::NOW);
        for tab in ["icon-tab-icons", "icon-tab-emoji"] {
            runtime.click(tab);
            settle(&mut runtime);
            let card = seen(&runtime, "Choose project icon")
                .expect("the dialog")
                .rect;
            let all = runtime.elements();
            let cells = |one: &&ElementInfo| {
                let key = one.key.as_deref().unwrap_or_default();
                let grid = ["icon-grid/", "emoji-grid/"];
                let in_grid = grid.iter().any(|grid| one.path.contains(grid));
                one.role == "radio" && (key.starts_with("color-") || in_grid)
            };
            let cells: Vec<&ElementInfo> = all.iter().filter(cells).collect();
            assert!(cells.len() > 20, "{tab} in {wide}: {}", cells.len());
            for one in &cells {
                let [x, _, w, _] = one.rect;
                let inside = x >= card[0] && x + w <= card[0] + card[2] - 16.0;
                assert!(inside, "{tab} in {wide}: {:?} at {x}", one.key);
            }
            let top = cells.iter().filter(|one| one.rect[2] >= 40.0);
            let mut places: Vec<f32> = top.map(|one| one.rect[0]).collect();
            places.sort_by(f32::total_cmp);
            places.dedup_by(|a, b| (*a - *b).abs() < 1.0);
            assert_eq!(places.len(), columns, "{tab} in {wide}: {places:?}");
        }
    }
}

/// The second press of a double click, and one beside the question: neither takes anything away.
#[test]
fn what_is_removed_in_the_settings_takes_a_press_that_was_meant_for_it() {
    for (name, opener, no, yes) in [
        (
            "settings-tools",
            "mcp-harbour-docs/actions/mcp-remove",
            "mcp-remove-no",
            "mcp-remove-yes",
        ),
        (
            "settings-secrets",
            "secret-remove-work",
            "secret-remove-no",
            "secret-remove-yes",
        ),
        (
            "settings-devices",
            "device-remove-attic",
            "device-remove-no",
            "device-remove-yes",
        ),
        ("access", "revoke-phone", "revoke-no", "revoke-yes"),
        (
            "providers-second",
            "provider-delete",
            "remove-cancel",
            "remove-confirm",
        ),
        (
            "usage-sources",
            "usage-source-remove-cliproxy-lamp.example.net-8318",
            "usage-remove-cancel",
            "usage-remove-confirm",
        ),
        (
            "settings-browser",
            "browser-profile-clear:default",
            "browser-profile-cancel",
            "browser-profile-confirm",
        ),
        (
            "settings-maintenance",
            "delete-now",
            "delete-now-cancel",
            "delete-now-confirm",
        ),
        (
            "settings-maintenance-database",
            "database-reclaim",
            "database-cancel",
            "database-confirm",
        ),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        runtime.update(move |_, tx| tx.scroll_into_view(opener.to_owned()));
        settle(&mut runtime);
        let before = crate::window::actions(&runtime).len();
        runtime.click(opener);
        runtime.frame(FRAME);
        runtime.click(yes);
        settle(&mut runtime);
        press_beside(&mut runtime);
        assert!(seen(&runtime, yes).is_some(), "{name}: it was answered");
        assert_eq!(crate::window::actions(&runtime).len(), before, "{name}");
        assert!(has_the_keyboard(&runtime, no), "{name}");
        crate::threads::say_to(&mut runtime, yes);
        assert!(crate::window::actions(&runtime).len() > before, "{name}");
    }
}

/// The same where a voice is sent to a company, and where a key or a model of it goes.
#[test]
fn a_question_about_the_voice_takes_a_press_that_was_meant_for_it() {
    for (name, opener, no, yes) in [
        (
            "voice-consent",
            "voice-destination:xai:",
            "voice-cancel",
            "voice-use",
        ),
        (
            "voice-key-remove",
            "key-remove-xai",
            "voice-key-cancel",
            "voice-key-save",
        ),
        (
            "speech-model-delete",
            "model-delete",
            "model-keep",
            "model-delete-yes",
        ),
        // xAI reads there already: choosing it again asks nothing.
        (
            "reader-consent",
            "reader:elevenlabs",
            "reader-cancel",
            "reader-use",
        ),
        (
            "reader-timing-delete",
            "reader-timing-delete",
            "reader-timing-keep",
            "reader-timing-remove",
        ),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        runtime.click(no);
        settle(&mut runtime);
        assert!(seen(&runtime, yes).is_none(), "{name}");
        // From a list, where the question is about a provider.
        let opener = if let Some((list, option)) = opener.split_once(':') {
            crate::dictation::click(&mut runtime, &format!("{list}-trigger"));
            let wanted = format!("{list}-option-{option}");
            let options = runtime.elements().into_iter().filter_map(|one| one.key);
            let mut options = options.filter(|key| key.starts_with(&wanted));
            options.next().expect("the option")
        } else {
            if opener == "model-delete" {
                runtime.update(|_, tx| tx.scroll_center("speech-model-list".to_owned()));
                settle(&mut runtime);
            }
            opener.to_owned()
        };
        let shown = opener.clone();
        runtime.update(move |_, tx| tx.scroll_into_view(shown));
        settle(&mut runtime);
        let before = crate::window::actions(&runtime).len();
        let heard = |runtime: &Runtime<App>| {
            seen(runtime, yes).is_none_or(|one| one.disabled)
                || crate::window::actions(runtime).len() > before
        };
        runtime.click(&opener);
        runtime.frame(FRAME);
        assert!(seen(&runtime, yes).is_some(), "{name}: it is not asked");
        runtime.click(yes);
        settle(&mut runtime);
        assert!(!heard(&runtime), "{name}: answered by a press at once");
        crate::threads::say_to(&mut runtime, yes);
        assert!(heard(&runtime), "{name}: a later press is not heard");
    }
}

/// Each says no by Return and by Escape, goes with its page, and a press beside it does nothing.
#[test]
fn what_removes_or_closes_something_in_the_settings_goes_with_its_page() {
    let open = |name: &str| {
        crate::still::forget();
        let mut runtime = scene(name);
        // That of the themes by its button: its scene has a fan of variants open behind it, which no
        // press leaves open, and the keyboard is elsewhere then.
        if name == "appearance-package" {
            crate::appearance::click(&mut runtime, "theme-remove-collection-reef");
        }
        runtime
    };
    for (name, card, no) in [
        ("generators-remove", "remove-generator", "generator-keep"),
        (
            "appearance-package",
            "remove-themes",
            "theme-leaving-cancel",
        ),
        (
            "access-tailscale-disable",
            "tailscale-question",
            "tailscale-no",
        ),
    ] {
        for key in [Key::Enter, Key::Escape] {
            let mut runtime = open(name);
            assert!(seen(&runtime, card).is_some(), "{name}");
            assert!(has_the_keyboard(&runtime, no), "{name}");
            press_beside(&mut runtime);
            assert!(seen(&runtime, card).is_some(), "{name}: it was lost");
            runtime.key(KeyEvent::from(key));
            settle(&mut runtime);
            assert!(seen(&runtime, card).is_none(), "{name}: it stays");
        }
        let mut runtime = open(name);
        let page = crate::window::main_of(&runtime).settings_page();
        for page in [Some(Page::General), page] {
            let page = page.expect("the page of the scene");
            runtime.update(move |app, _| {
                app.main_mut().expect("the main screen").open_settings(page);
            });
            settle(&mut runtime);
            assert!(seen(&runtime, card).is_none(), "{name}: on {page:?}");
        }
    }
}

/// It ends the way of every device that uses the address.
#[test]
fn the_second_press_on_the_switch_of_tailscale_closes_no_address() {
    let mut runtime = scene("access-tailscale-on");
    runtime.update(|_, tx| tx.scroll_into_view("tailscale-switch"));
    settle(&mut runtime);
    runtime.click("tailscale-switch");
    runtime.frame(FRAME);
    runtime.click("tailscale-yes");
    settle(&mut runtime);
    assert!(runtime.state.tailnet.question().is_some());
    assert!(has_the_keyboard(&runtime, "tailscale-no"));
    crate::threads::say_to(&mut runtime, "tailscale-yes");
    assert!(runtime.state.tailnet.question().is_none());
}

/// Another port is not lost by a press beside the question; the one that is offered is no loss.
#[test]
fn a_press_beside_the_question_of_tailscale_loses_no_port_that_was_typed() {
    for typed in [false, true] {
        crate::still::forget();
        let mut runtime = scene("access-tailscale-setup");
        if typed {
            runtime.click("tailscale-port");
            runtime.key(KeyEvent::from(Key::End));
            runtime.key(KeyEvent::from(Key::Text("1".to_owned())));
            settle(&mut runtime);
        }
        press_beside(&mut runtime);
        assert_eq!(seen(&runtime, "tailscale-question").is_some(), typed);
    }
}

/// The question about Tailscale is on this computer's page alone: the page of another machine takes it
/// away, and it does not come up by itself when this one's is there again.
#[test]
fn the_question_of_tailscale_goes_with_its_machine() {
    let mut runtime = scene("light");
    runtime.update(|app, _| {
        app.put_aside_scripted("env-far");
        let (_, fill) = { scenes::ALL.iter() }
            .find(|(name, _)| *name == "access-tailscale-setup")
            .expect("the scene");
        fill(app);
        app.name_scripted("env-here");
        app.show_as_own();
    });
    settle(&mut runtime);
    assert!(seen(&runtime, "tailscale-question").is_some());
    for (machine, about) in [("env-far", Some("env-far")), ("env-here", None)] {
        runtime.update(move |app, _| app.open_settings_of(machine, Page::Access));
        settle(&mut runtime);
        let main = crate::window::main_of(&runtime);
        assert_eq!(main.settings_page(), Some(Page::Access));
        assert_eq!(main.settings_about(), about);
        assert!(seen(&runtime, "tailscale-question").is_none(), "{machine}");
        assert!(runtime.state.tailnet.question().is_none(), "{machine}");
    }
    // The page asks anew what may be done here, and shows the switch once the server has said.
    runtime.update(|app, _| {
        let main = app.main_mut().expect("the main screen");
        may_everything(main, "loopback-browser");
    });
    settle(&mut runtime);
    assert!(seen(&runtime, "tailscale-switch").is_some());
    assert!(seen(&runtime, "tailscale-question").is_none());
}

/// `tailscale` answers what was asked about the usual port.
fn tailscale_says(runtime: &mut Runtime<App>, look: &Look) {
    let look = look.clone();
    runtime.update(move |app, _| app.tailscale_says(443, look));
    runtime.frame(FRAME);
    assert!(!is_looking(runtime), "the answer was not heard");
}

fn is_looking(runtime: &Runtime<App>) -> bool {
    { runtime.state.tailnet.question() }.is_some_and(|question| question.checking())
}

/// The server can be published at the usual port.
fn is_free() -> Look {
    Look {
        address: Some("https://box.example.ts.net".to_owned()),
        ..Look::default()
    }
}

/// The ring goes to the button that says yes, also while that is at work.
fn tab_to_yes(runtime: &mut Runtime<App>) {
    for _ in 0..10 {
        if has_the_keyboard(runtime, "tailscale-yes") {
            return;
        }
        hit(runtime, PhysicalKeyCode::Tab, false);
    }
    panic!("Tab never reaches the button");
}

/// Return in the field looks at the port, also where that was done and the button says what it does.
#[test]
fn return_in_the_port_of_tailscale_opens_nothing() {
    let refused = Look {
        refused: Some("Tailscale Funnel is on for port 443.".to_owned()),
        ..Look::default()
    };
    for (name, look) in [
        ("access-tailscale-setup", is_free()),
        ("access-tailscale-refused", refused),
    ] {
        crate::still::forget();
        let mut runtime = scene(name);
        runtime.click("tailscale-port");
        settle(&mut runtime);
        for pause in [0.0, 0.1, 0.5, 1.2] {
            wait(&mut runtime, pause);
            hit(&mut runtime, ENTER, false);
            assert!(is_looking(&runtime), "{name}: after {pause} s");
            // Once more while it looks, and held until long after the answer.
            hit(&mut runtime, ENTER, false);
            assert!(is_looking(&runtime), "{name}: after {pause} s");
            tailscale_says(&mut runtime, &look);
            for _ in 0..15 {
                wait(&mut runtime, 0.1);
                hit(&mut runtime, ENTER, true);
            }
            let asks = runtime.state.tailnet.question().is_some();
            assert!(asks, "{name}: after {pause} s");
            assert!(!is_looking(&runtime), "{name}: a held key looks again");
            assert!(runtime.state.tailnet.problem().is_none(), "{name}");
        }
    }
}

/// "Check" becomes "Restart and enable" under the ring: a key that stays down does not press that, nor
/// does a second one at once. One that comes when it can have been read does.
#[test]
fn return_held_on_check_opens_nothing() {
    for repeat in [true, false] {
        crate::still::forget();
        let mut runtime = scene("access-tailscale-refused");
        tab_to_yes(&mut runtime);
        hit(&mut runtime, ENTER, false);
        assert!(is_looking(&runtime));
        // "Check" itself hears one that comes right after a no.
        let no = Look {
            refused: Some("Tailscale Funnel is on for port 443.".to_owned()),
            ..Look::default()
        };
        tailscale_says(&mut runtime, &no);
        hit(&mut runtime, ENTER, false);
        assert!(is_looking(&runtime), "Check did not hear it");
        tailscale_says(&mut runtime, &is_free());
        let ready = |runtime: &Runtime<App>| {
            { runtime.state.tailnet.question() }.is_some_and(|question| question.is_ready())
        };
        assert!(ready(&runtime));
        assert!(has_the_keyboard(&runtime, "tailscale-yes"));
        for _ in 0..if repeat { 20 } else { 3 } {
            hit(&mut runtime, ENTER, repeat);
            assert!(ready(&runtime), "held: {repeat}");
            wait(&mut runtime, 0.1);
        }
        wait(&mut runtime, 1.2);
        hit(&mut runtime, ENTER, false);
        assert!(runtime.state.tailnet.question().is_none(), "never heard");
    }
}

/// The answer to a question that was closed is no yes to the one that was opened after it.
#[test]
fn an_answer_of_tailscale_that_comes_late_opens_nothing() {
    let mut runtime = scene("access-tailscale-off");
    runtime.update(|_, tx| tx.scroll_into_view("tailscale-switch"));
    settle(&mut runtime);
    let open = |runtime: &mut Runtime<App>| {
        runtime.click("tailscale-switch");
        runtime.frame(FRAME);
        assert!(is_looking(runtime));
    };
    open(&mut runtime);
    runtime.update(|app, _| app.close_tailnet_question());
    runtime.frame(FRAME);
    // Nobody asks any more.
    tailscale_says(&mut runtime, &is_free());
    assert!(runtime.state.tailnet.question().is_none());
    wait(&mut runtime, 1.2);

    open(&mut runtime);
    runtime.update(|app, _| app.close_tailnet_question());
    wait(&mut runtime, 1.2);
    open(&mut runtime);
    tab_to_yes(&mut runtime);
    tailscale_says(&mut runtime, &is_free());
    hit(&mut runtime, ENTER, false);
    assert!(runtime.state.tailnet.question().is_some(), "at once");
    // The answer to the second one changes nothing any more.
    tailscale_says(&mut runtime, &is_free());
    hit(&mut runtime, ENTER, false);
    assert!(runtime.state.tailnet.question().is_some(), "at the second");
    assert!(runtime.state.tailnet.problem().is_none());
}

/// That threads are interrupted stands last in it, under the edge of a low window.
#[test]
fn a_low_window_says_that_the_question_of_tailscale_goes_on() {
    let bar = |runtime: &Runtime<App>| {
        let all = runtime.elements().into_iter();
        let mut bars = all.filter(|one| one.key.as_deref() == Some("thumb"));
        let found = bars.find(|one| one.path.contains("tailscale-question-body-scroll-area"));
        found.map(|one| one.rect)
    };
    let runtime = scene_in("access-tailscale-setup", (700.0, 320.0), || scenes::NOW);
    let [_, y, _, high] = seen(&runtime, "tailscale-question-body")
        .expect("what scrolls")
        .rect;
    let last = seen(&runtime, "tailscale-restarts").expect("the last of it");
    assert!(last.rect[1] + last.rect[3] > y + high, "all of it is seen");
    let [_, top, wide, long] = bar(&runtime).expect("a bar");
    assert!(wide > 0.0 && long > 0.0 && long < high);
    assert!(top >= y && top + long <= y + high);
}

/// What is pressed to do the thing stands last, in a card as in a dialog, and Tab comes to it last.
#[test]
fn the_main_button_of_a_card_stands_last_and_tab_comes_to_it_last() {
    for (name, no, yes) in [
        ("secret", "decline", "save"),
        ("secret-fields", "decline", "save"),
        ("handoff-card", "not-now", "move"),
        ("keybindings-new", "keybinding-cancel", "keybinding-save"),
        ("connect-route-add-ssh", "ssh-close", "ssh-add"),
    ] {
        crate::still::forget();
        let runtime = scene(name);
        let all = runtime.elements();
        let at = |key: &str| {
            let found = all.iter().position(|one| one.key.as_deref() == Some(key));
            found.unwrap_or_else(|| panic!("no {key} in {name}"))
        };
        // They come in the order of the tree, which is that of Tab.
        assert!(at(no) < at(yes), "{name}: Tab");
        let [left, right] = [no, yes].map(|key| all[at(key)].rect);
        assert!((left[1] - right[1]).abs() < 0.5, "{name}: two lines");
        assert!(left[0] + left[2] <= right[0], "{name}: {left:?} {right:?}");
    }
}

/// Two forms on one page: only that of SSH, which was opened last, has a button filled black.
#[test]
fn a_page_with_the_form_for_ssh_has_one_main_button() {
    let fill = |name: &str, key: &str| {
        crate::still::forget();
        seen(&scene(name), key).expect("the button").fill
    };
    let main = fill("connect-route-add-ssh", "ssh-add");
    assert_eq!(fill("connect-route-add", "connect"), main);
    assert_ne!(fill("connect-route-add-ssh", "connect"), main);
}

/// The columns of the prices go on at the right of a narrow window: they can be scrolled to, and a
/// bar says so. In a wide one there is nothing to say.
#[test]
fn the_prices_of_models_can_be_reached_in_a_narrow_window() {
    // Both bars are always there: one with nothing to scroll has no length, and nobody sees it. That
    // of the lines is then four points wide and none high, so which one it is says its place.
    let bar = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        let along = all.find(|one| {
            one.key.as_deref() == Some("thumb")
                && one.path.contains("/prices-table-scroll-area/scroll-bar-x/")
        });
        let [_, _, wide, high] = along.expect("the bar of the columns").rect;
        wide > 0.0 && high > 0.0
    };
    let mut narrow = scene_in("usage-prices", (400.0, 800.0), || scenes::NOW);
    let table = seen(&narrow, "prices-table").expect("the table").rect;
    let add = |runtime: &Runtime<App>| seen(runtime, "prices-add").expect("its last column").rect;
    let inside = |at: [f32; 4]| at[0] >= table[0] && at[0] + at[2] <= table[0] + table[2] + 0.5;
    assert!(!inside(add(&narrow)), "nothing is out of sight");
    assert!(bar(&narrow), "nothing says that there is more");
    // The keyboard is where the person looks, and Tab brings what it comes to into sight. What takes
    // a row's prices away stands in the last column.
    let focused = |runtime: &Runtime<App>| {
        let mut all = runtime.elements().into_iter();
        all.find(|one| one.focused).expect("the keyboard")
    };
    let first = focused(&narrow);
    assert!(
        first.path.contains("price-model:claude-sonnet-5-5-Alias"),
        "{}",
        first.path
    );
    assert!(first.rect[0] < table[0] + table[2], "{:?}", first.rect);
    let last = "price-model:claude-sonnet-5-5-act";
    for _ in 0..12 {
        if focused(&narrow).key.as_deref() == Some(last) {
            break;
        }
        narrow.key(KeyEvent::from(Key::Tab));
        settle(&mut narrow);
        let at = focused(&narrow);
        assert!(inside(at.rect), "{}: {:?} in {table:?}", at.path, at.rect);
    }
    assert_eq!(focused(&narrow).key.as_deref(), Some(last));

    crate::still::forget();
    let wide = scene("usage-prices");
    assert!(!bar(&wide), "a bar in a wide window");
    assert_eq!(focused(&wide).key.as_deref(), Some("prices-add"));
}

/// A press beside "Commit changes" or "Save plan" closes it only where nothing would be lost.
#[test]
fn a_press_beside_keeps_what_was_typed_for_a_commit_or_a_plan() {
    for (name, dialog, field) in [
        ("commit", "commit-dialog", "commit-message"),
        ("plan-save", "plan-save-dialog", "plan-path"),
    ] {
        for types in [false, true] {
            crate::still::forget();
            let mut runtime = scene(name);
            if types {
                runtime.click(field);
                runtime.key(KeyEvent::from(Key::Text("a".to_owned())));
                settle(&mut runtime);
            }
            press_beside(&mut runtime);
            assert_eq!(seen(&runtime, dialog).is_some(), types, "{name}");
        }
    }
}

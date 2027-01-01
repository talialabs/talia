//! The dialogs made of the shared part: a press beside one, and a window that is very small. What the
//! part itself does is proved in `talia-native-parts`.

use rune::{ElementInfo, Key, KeyEvent, Runtime};
use talia_native::app::issues::IssueViews;
use talia_native::app::settings::Page;
use talia_native::app::{App, Main};
use talia_native::scenes;

use crate::double_press::{middle, press, wait};
use crate::held_keys::has_the_keyboard;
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

/// A question is left with a button or Escape alone.
#[test]
fn a_press_beside_a_question_does_nothing() {
    for (name, card) in [
        ("join-question", "join-card"),
        ("usage-credit", "reset-credit"),
        ("scheduled-delete", "delete-task"),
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

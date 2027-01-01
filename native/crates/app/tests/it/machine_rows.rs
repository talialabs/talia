//! Settings, "Environments": what a machine's row says of its version, and the update of that one
//! machine. Against made-up servers: nothing here runs an installer.

use std::cell::Cell;
use std::collections::BTreeMap;

use rune::{ElementInfo, Runtime, clipboard};
use serde_json::{Value, json};
use talia_native::app::settings::Page;
use talia_native::app::{App, Main, Server};
use talia_native::scenes;
use talia_native::updates_scenes::{NEW, OLD, may, talia, updates_to_newest};
use talia_native_client::Action;
use talia_native_client::updates::{APP_VERSION, UPDATE_COMMAND, UPDATE_SERVER_PROGRESS};

use crate::updates::{label, press, says};
use crate::{scene, scene_in, scene_timed, settle, still};

thread_local! {
    /// How long the question has been there, in milliseconds.
    static PASSED: Cell<i64> = const { Cell::new(0) };
}

fn element(runtime: &Runtime<App>, key: &str) -> Option<ElementInfo> {
    let mut all = runtime.elements().into_iter();
    all.find(|one| !one.exiting && one.key.as_deref() == Some(key))
}

/// Whether a text with exactly these words is drawn. `says` looks at what elements are called, and
/// a message is called by its title.
fn reads(runtime: &Runtime<App>, words: &str) -> bool {
    let mut all = runtime.elements().into_iter();
    all.any(|one| !one.exiting && one.text.as_deref() == Some(words))
}

/// The second line of a machine's row, with the version that follows it in a text of its own.
fn state_of(runtime: &Runtime<App>, id: &str) -> String {
    let key = format!("machine-state:{id}");
    let mut all = { runtime.elements().into_iter() }
        .filter(|one| !one.exiting)
        .skip_while(|one| one.key.as_deref() != Some(&*key));
    let mut next = || all.next().and_then(|one| one.text).unwrap_or_default();
    let (state, more) = (next(), next());
    if more.starts_with("· ") {
        format!("{state} {more}")
    } else {
        state
    }
}

fn screen<'a>(runtime: &'a Runtime<App>, id: &str) -> &'a Main {
    let app = &runtime.state;
    let screen = match id {
        "lighthouse" => app.main(),
        id => app.machines.parked(id),
    };
    screen.expect("a screen")
}

/// How often the server of this machine was asked to update itself.
fn asked(runtime: &Runtime<App>, id: &str) -> usize {
    let Server::Scripted(actions) = &screen(runtime, id).server else {
        return 0;
    };
    let updates = actions.iter().filter(|action| {
        matches!(action, Action::Follow { follow, .. } if follow.method == UPDATE_SERVER_PROGRESS)
    });
    updates.count()
}

#[test]
fn a_row_names_the_version_of_a_machine_that_is_behind_and_what_can_be_done() {
    let runtime = scene("machines-behind");
    let said = state_of(&runtime, "harbour");
    assert!(said.starts_with("Connected · "), "{said}");
    assert!(said.ends_with(&format!(" · talia {OLD}")), "{said}");
    let to = format!("Update available: talia {OLD} → {NEW}");
    let helps = |words: &str| {
        let mut all = runtime.elements().into_iter();
        all.any(|one| {
            one.help
                .is_some_and(|help| help.starts_with(&said) && help.contains(words))
        })
    };
    assert!(helps(&to));
    assert_eq!(
        label(&runtime, "machine-update:harbour").as_deref(),
        Some(format!("Update Harbour to {NEW}").as_str())
    );
    let help = element(&runtime, "machine-update:harbour").and_then(|one| one.help);
    let help = help.unwrap_or_default();
    assert!(
        help.contains("running threads will be interrupted"),
        "{help}"
    );
    // One that was started by hand says what to do there, and one without a connection nothing.
    assert!(runtime.find("machine-update:workshop").is_none());
    assert!(runtime.find("machine-update-says:workshop").is_some());
    assert!(!state_of(&runtime, "cellar").contains("talia "));
    assert!(runtime.find("machine-update:cellar").is_none());
}

#[test]
fn no_button_of_a_row_is_cut_off_in_a_narrow_window() {
    let runtime = scene_in("machines-behind", (400.0, 860.0), || scenes::NOW);
    for key in ["machine-pair:cellar", "machine-more:cellar"] {
        let one = element(&runtime, key).expect("a button");
        let [x, _, w, _] = one.rect;
        assert!(x + w <= 384.0, "{key} ends at {}", x + w);
    }
    for (name, ids) in [
        (
            "machines-apart",
            [
                "machine-update:harbour",
                "machine-update:attic",
                "machine-update:workshop",
            ]
            .as_slice(),
        ),
        (
            "connect-apart",
            ["connect-update:attic", "connect-update:barn"].as_slice(),
        ),
    ] {
        let runtime = scene_in(name, (400.0, 860.0), || scenes::NOW);
        for key in ids {
            let one = element(&runtime, key).expect("a button");
            let [x, _, w, _] = one.rect;
            assert!(x >= 0.0 && x + w <= 384.0, "{key} ends at {}", x + w);
        }
    }
}

/// All rows of a list are laid out alike: their buttons beside the name, or in a narrow window one
/// line of them under it, and whatever stands below begins where the name does.
#[test]
fn the_buttons_of_every_row_stand_at_the_same_place() {
    for (name, wide, ids) in [
        (
            "machines-behind",
            400.0,
            ["lighthouse", "workshop", "cellar"],
        ),
        (
            "machines-behind",
            1100.0,
            ["lighthouse", "workshop", "cellar"],
        ),
        (
            "machines-behind-long",
            1100.0,
            ["lighthouse", "workshop", "cellar"],
        ),
    ] {
        let runtime = scene_in(name, (wide, 1400.0), || scenes::NOW);
        let rect = |key: String| element(&runtime, &key).expect("there").rect;
        let begins = rect("machine-state:lighthouse".to_owned())[0];
        for id in ids {
            let state = rect(format!("machine-state:{id}"));
            let pin = rect(format!("machine-pin:{id}"));
            let more = rect(format!("machine-more:{id}"));
            let middle = |one: [f32; 4]| one[1] + one[3] / 2.0;
            assert!((middle(pin) - middle(more)).abs() < 2.0, "{id}: one line");
            if wide < 480.0 {
                assert!((pin[0] - begins).abs() < 1.0, "{id}: {} {begins}", pin[0]);
                assert!(pin[1] > state[1] + state[3], "{id}: under the name");
            } else {
                let last = rect("machine-more:lighthouse".to_owned());
                assert!((more[0] - last[0]).abs() < 1.0, "{id}: at the right");
                assert!(state[0] + state[2] <= pin[0], "{id}: over its buttons");
            }
        }
        let says = rect("machine-update-says:workshop".to_owned());
        assert!((says[0] - begins).abs() < 1.0, "{} {begins}", says[0]);
    }
}

/// A window made narrower takes the keyboard off no button: in every kind of row each control has the
/// same place in the tree at both widths.
#[test]
fn a_narrower_window_moves_no_control_of_a_row_in_the_tree() {
    for name in [
        "machines-behind",
        "machines-behind-running",
        "machines-apart",
        "machine-off",
        "machine-permissions",
        "offline-row-banner",
        "offline-row-details",
        "ssh-row-away",
        "connect-own-shut",
        "connect-routes-list",
        "connect-routes-paired",
    ] {
        let places = |wide: f32| {
            still::forget();
            let runtime = scene_in(name, (wide, 1400.0), || scenes::NOW);
            let mut places = BTreeMap::new();
            for one in runtime.elements() {
                if let Some(key) = one.key.filter(|_| one.path.contains("/machine:")) {
                    places.insert(key.to_string(), one.path.to_string());
                }
            }
            places
        };
        let (wide, narrow) = (places(1100.0), places(400.0));
        for places in [&wide, &narrow] {
            let pin = { places.keys() }.any(|key| key.starts_with("machine-pin:"));
            assert!(pin, "{name} shows no row");
        }
        for (key, place) in &wide {
            // A narrow row may leave something out.
            if let Some(there) = narrow.get(key) {
                assert_eq!(place, there, "{name}: {key}");
            }
        }
    }
    still::forget();
}

/// Long addresses are cut in one line: none goes on to a second one or under the edge.
#[test]
fn a_long_address_keeps_one_line_in_a_narrow_window() {
    let ids = ["lighthouse", "harbour", "attic", "workshop", "cellar"];
    for (name, size) in [
        ("machines-behind-long", (400.0, 860.0)),
        ("machines-behind-long", (1200.0, 860.0)),
        ("connect-routes-at-home", (400.0, 860.0)),
    ] {
        let runtime = scene_in(name, size, || scenes::NOW);
        let lines: Vec<ElementInfo> = { runtime.elements().into_iter() }
            .filter(|one| {
                let key = one.key.as_deref().unwrap_or_default();
                key.starts_with("machine-state:") || key.starts_with("route-address:")
            })
            .collect();
        assert!(lines.len() >= 3, "{name}");
        for one in lines {
            let [x, _, w, h] = one.rect;
            let key = one.key.unwrap_or_default();
            assert!(h < 20.0, "{key} is {h} high");
            assert!(w > 90.0, "{key} is {w} wide");
            assert!(x + w <= size.0 - 32.0, "{key} ends at {}", x + w);
        }
    }
    // What is cut is still said whole.
    let runtime = scene_in("machines-behind-long", (400.0, 860.0), || scenes::NOW);
    let all = ids.map(|id| state_of(&runtime, id));
    assert!(all[0].contains(".ts.net:8443 · talia "), "{}", all[0]);
    assert!(all[1].contains(".ts.net:8444 · talia "), "{}", all[1]);
    // The version gives way before the address does.
    let attic = element(&runtime, "machine-state:attic").expect("its line");
    let wide = scene_in("machines-behind-long", (1200.0, 860.0), || scenes::NOW);
    let there = element(&wide, "machine-state:attic").expect("its line");
    assert!((attic.rect[2] - there.rect[2]).abs() < 1.0);
}

#[test]
fn a_machine_as_new_as_this_app_says_no_version() {
    let mut runtime = scene("machines-behind");
    runtime.update(|app, _| {
        let main = app.scripted_aside("harbour").expect("a screen");
        main.set_config(&talia("Harbour", &updates_to_newest(NEW)));
    });
    settle(&mut runtime);
    assert!(!state_of(&runtime, "harbour").contains("talia "));
    assert!(runtime.find("machine-update:harbour").is_none());
    assert!(runtime.find("machine-update:attic").is_some());
}

#[test]
fn the_press_updates_the_machine_of_its_row_alone() {
    let mut runtime = scene("machines-behind");
    press(&mut runtime, "machine-update:harbour");
    assert_eq!(asked(&runtime, "harbour"), 1);
    assert_eq!(
        (asked(&runtime, "lighthouse"), asked(&runtime, "attic")),
        (0, 0)
    );
    // The shown machine is the same one as before.
    assert_eq!(
        runtime.state.machines.current.as_deref(),
        Some("lighthouse")
    );
    assert!(runtime.find("machine-update:harbour").is_none());
    assert_eq!(
        label(&runtime, "machine-harbour-update-stage").as_deref(),
        Some("Downloading…")
    );
    assert!(runtime.find("machine-update:attic").is_some());
}

/// Three machines that this app cannot talk to, each with what helps there.
#[test]
fn a_machine_of_another_version_says_which_end_is_to_be_updated() {
    let mut runtime = scene("machines-apart");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    let words = |runtime: &Runtime<App>, id: &str| {
        let key = format!("machine-update:{id}");
        label(runtime, &key).unwrap_or_default()
    };
    assert_eq!(words(&runtime, "harbour"), "Update: Harbour");
    assert_eq!(words(&runtime, "attic"), "Copy update command for Attic");
    assert_eq!(
        words(&runtime, "workshop"),
        "Update this app to connect to Workshop"
    );
    assert!(reads(&runtime, "Attic runs an older talia"));
    assert!(reads(&runtime, "Workshop runs a newer talia"));

    press(&mut runtime, "machine-update:attic");
    let copied = board.text().map(|text| text.to_string());
    assert_eq!(copied.as_deref(), Some(UPDATE_COMMAND));
    let said = format!("Run `{UPDATE_COMMAND}` on Attic. Then press Reconnect.");
    assert!(says(&runtime, "Update command copied") && reads(&runtime, &said));

    // Its machine is told, and not the server, which would not understand it.
    press(&mut runtime, "machine-update:harbour");
    assert_eq!(asked(&runtime, "harbour"), 0);
    assert!(runtime.find("machine-update:harbour").is_none());
    assert_eq!(
        label(&runtime, "machine-harbour-update-stage").as_deref(),
        Some("Downloading…")
    );

    press(&mut runtime, "machine-update:workshop");
    let main = runtime.state.main().expect("the shown machine");
    assert_eq!(main.settings_page(), Some(Page::About));
}

/// The same in the list of the account, for machines that are not saved here.
#[test]
fn a_machine_of_the_account_says_which_end_is_to_be_updated() {
    let mut runtime = scene("connect-apart");
    let board = clipboard::memory();
    runtime.use_clipboard(&board);
    assert!(runtime.find("connect-add:attic").is_none());
    assert_eq!(
        label(&runtime, "connect-update:attic").as_deref(),
        Some("Copy update command for Attic")
    );
    assert_eq!(
        label(&runtime, "connect-update:barn").as_deref(),
        Some("Update this app to connect to Barn")
    );
    for words in [
        "Talia Connect · Not added · Runs an older talia",
        "Talia Connect · Not added · Runs a newer talia",
    ] {
        assert!(reads(&runtime, words), "{words}");
    }
    press(&mut runtime, "connect-update:attic");
    let copied = board.text().map(|text| text.to_string());
    assert_eq!(copied.as_deref(), Some(UPDATE_COMMAND));
    let said = format!("Run `{UPDATE_COMMAND}` on Attic. Then it can be added here.");
    assert!(says(&runtime, "Update command copied") && reads(&runtime, &said));
    press(&mut runtime, "connect-update:barn");
    let main = runtime.state.main().expect("the shown machine");
    assert_eq!(main.settings_page(), Some(Page::About));
}

/// Without opening anything, also where the window is narrow.
#[test]
fn a_machine_that_lets_this_device_in_without_talia_connect_says_so_and_until_when() {
    for (name, key, there) in [
        ("connect-out", "machine-without-connect:studio", true),
        (
            "connect-environments",
            "machine-without-connect:studio",
            false,
        ),
    ] {
        let runtime = scene_in(name, (400.0, 860.0), || scenes::NOW);
        let said = element(&runtime, key);
        assert_eq!(said.is_some(), there, "{name}");
        let Some(said) = said else {
            continue;
        };
        let words = said.text.unwrap_or_default();
        assert!(
            words.starts_with("Talia Connect cannot be reached. This machine lets this device in"),
            "{words}"
        );
        assert!(words.contains(" until "), "{words}");
        let [x, _, w, _] = said.rect;
        assert!(x >= 0.0 && x + w <= 384.0, "it ends at {}", x + w);
    }
}

#[test]
fn a_restart_for_an_update_is_not_a_failed_connection() {
    let runtime = scene("machines-behind-running");
    let said = state_of(&runtime, "attic");
    assert!(said.starts_with("Restarting · "), "{said}");
    assert!(runtime.find("machine-why:attic").is_none());
    assert!(runtime.find("machine-pair:attic").is_none());
    assert_eq!(
        label(&runtime, "machine-attic-update-stage").as_deref(),
        Some("Restarting…")
    );
    // The machine that is not updated and cannot be reached is not said to restart.
    assert!(state_of(&runtime, "cellar").starts_with("Not connected · "));
}

#[test]
fn a_failed_update_is_said_in_its_row_and_tried_again_or_put_away_there() {
    let mut runtime = scene("machines-behind-running");
    assert!(says(&runtime, "The download did not finish."));
    press(&mut runtime, "machine-harbour-retry-update");
    assert_eq!(asked(&runtime, "harbour"), 2);
    assert_eq!(asked(&runtime, "lighthouse"), 1);

    let mut runtime = scene("machines-behind-running");
    press(&mut runtime, "machine-harbour-dismiss-update");
    assert!(screen(&runtime, "harbour").updates.run().is_none());
    assert!(screen(&runtime, "lighthouse").updates.run().is_some());
    assert!(runtime.find("machine-update:harbour").is_some());
}

/// Its press would restart an app on another machine, so it is asked about, also when that machine
/// is not the shown one.
#[test]
fn a_desktop_app_of_another_machine_is_asked_about_and_that_one_hears_the_answer() {
    let mut runtime = scene("machines-behind-desktop");
    assert!(runtime.find("update-question").is_some());
    assert!(!screen(&runtime, "lighthouse").updates.confirming());
    press(&mut runtime, "update-question-cancel");
    assert!(runtime.find("update-question").is_none());
    assert!(!screen(&runtime, "harbour").updates.confirming());
    assert_eq!(asked(&runtime, "harbour"), 0);

    let mut runtime = scene_timed("machines-behind-desktop", || scenes::NOW + PASSED.get());
    // Time to read it.
    PASSED.set(600);
    crate::threads::wait_out_a_double_click(&mut runtime);
    press(&mut runtime, "update-question-confirm");
    assert_eq!(asked(&runtime, "harbour"), 1);
    assert_eq!(asked(&runtime, "lighthouse"), 0);
}

#[test]
fn a_session_that_may_not_update_a_machine_cannot_press_in_its_row() {
    let mut runtime = scene("machines-behind");
    runtime.update(|app, _| {
        let main = app.scripted_aside("harbour").expect("a screen");
        main.updates = Default::default();
        let mut config = talia("Harbour", &json!({"kind": "npx"}));
        config["environment"]["serverVersion"] = json!("0.1.16");
        config["environment"]["capabilities"]["serverSelfUpdate"] = json!("respawn");
        config["environment"]["capabilities"]["serverSelfUpdateProgress"] = json!(true);
        main.set_config(&config);
    });
    settle(&mut runtime);
    // What the session may do is not known.
    press(&mut runtime, "machine-update:harbour");
    assert_eq!(asked(&runtime, "harbour"), 0);
    assert!(says(&runtime, "Checking what this session may do…"));
}

#[test]
fn sharing_and_access_names_the_version_and_updates_the_server() {
    let mut runtime = scene("access-behind");
    assert!(runtime.find("environment-version").is_some());
    let named = label(&runtime, "access-update-server");
    assert_eq!(named, Some(format!("Update to {APP_VERSION}")));
    press(&mut runtime, "access-update-server");
    assert_eq!(asked(&runtime, "lighthouse"), 1);
}

/// The changes of the settings that this machine was asked for.
fn changes(runtime: &Runtime<App>, id: &str) -> Vec<Value> {
    let Server::Scripted(actions) = &screen(runtime, id).server else {
        return Vec::new();
    };
    let changes = actions.iter().filter_map(|action| match action {
        Action::Call { call, .. } if call.method == "server.updateSettings" => {
            Some(call.payload["patch"].clone())
        }
        _ => None,
    });
    changes.collect()
}

#[test]
fn a_sign_chosen_in_a_row_is_that_machines_and_the_found_one_is_not_kept() {
    let mut runtime = scene("machine-menu");
    press(&mut runtime, "machine-sign:cloud");
    assert_eq!(
        changes(&runtime, "harbour"),
        [json!({"environmentIcon": "cloud"})]
    );
    assert!(changes(&runtime, "lighthouse").is_empty());
    assert!(runtime.find("machine-sign:cloud").is_none());

    // It was found to be a Mac mini.
    let mut runtime = scene("machine-menu");
    press(&mut runtime, "machine-sign:mac-mini");
    assert_eq!(
        changes(&runtime, "harbour"),
        [json!({"environmentIcon": null})]
    );
}

#[test]
fn a_sign_cannot_be_chosen_without_the_right_or_the_connection() {
    let mut runtime = scene("machines-behind");
    press(&mut runtime, "machine-more:harbour");
    may(&mut runtime.state, "harbour", &["orchestration:read"]);
    runtime.update(|app, _| app.show_machine_signs(true));
    settle(&mut runtime);
    assert!(runtime.find("machine-sign-locked").is_some());
    press(&mut runtime, "machine-sign:cloud");
    assert!(changes(&runtime, "harbour").is_empty());

    let mut runtime = scene("machines-behind");
    press(&mut runtime, "machine-more:cellar");
    runtime.update(|app, _| app.show_machine_signs(true));
    settle(&mut runtime);
    assert!(runtime.find("machine-sign-locked").is_some());
}

#[test]
fn the_mcp_url_of_a_machine_is_copied_from_its_row() {
    let mut runtime = scene("machines-behind");
    let board = rune::clipboard::memory();
    runtime.use_clipboard(&board);
    press(&mut runtime, "machine-more:cellar");
    press(&mut runtime, "machine-copy-mcp");
    let copied = board.text().expect("the address was copied");
    assert_eq!(&*copied, "https://cellar.example.test/mcp");
    assert!(says(&runtime, "MCP URL copied"));
    assert!(runtime.find("machine-copy-mcp").is_none());
}

#[test]
fn a_row_lists_what_this_app_may_do_at_its_machine() {
    let mut runtime = scene("machine-permissions");
    let allowed = |runtime: &Runtime<App>| {
        let all = runtime.elements();
        let inside = all.iter().filter(|one| {
            one.path.contains("machine-permissions-list:harbour")
                && one.text.as_deref() == Some("Allowed")
        });
        inside.count()
    };
    assert_eq!(allowed(&runtime), 3);
    press(&mut runtime, "machine-permissions:harbour");
    assert!(runtime.find("machine-permissions-list:harbour").is_none());

    // Nothing is claimed of a machine without a connection.
    press(&mut runtime, "machine-permissions:cellar");
    let all = runtime.elements();
    let mut words = all.iter().filter_map(|one| one.text.as_deref());
    assert!(words.any(|words| words.starts_with("Connect to this environment to view")));
}

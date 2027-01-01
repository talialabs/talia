//! What agents are given: MCP servers, in Settings, Tools. The dialog and the questions on made-up
//! data, and the whole path through the real server with stand-ins of the test's own.

use std::io::{BufRead as _, BufReader};
use std::path::Path;
use std::process::{Child, Command, Stdio};

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::app::tools::Field;
use talia_native::{SIZE, host_with};
use talia_native_client::thread::Kind;
use talia_native_client::{Action, Call, Event, NOT_REACHED, Refusal, Store};
use talia_native_testing::{Home, Server};

use crate::server::{now, until};
use crate::window::{actions, main_of};
use crate::{FRAME, enter, scene, settle};

/// A made-up secret. Nothing may show it once it is saved.
const SECRET: &str = "lamp-key-7f3a";

fn click(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// Types into a field; a line break is Return.
fn write(runtime: &mut Runtime<App>, key: &str, words: &str) {
    click(runtime, key);
    for letter in words.chars() {
        let key = match letter {
            '\n' => Key::Enter,
            letter => Key::Text(letter.to_string()),
        };
        runtime.key(KeyEvent::from(key));
    }
    settle(runtime);
}

/// Every word on the screen, and every label.
fn said(runtime: &Runtime<App>) -> String {
    let words = (runtime.elements().into_iter()).flat_map(|element| {
        [element.text, element.accessible_name]
            .into_iter()
            .flatten()
    });
    words.collect::<Vec<_>>().join("\n")
}

fn there(runtime: &Runtime<App>, key: &str) -> bool {
    runtime.find(key).is_some()
}

/// The calls that change or finish something, in order: all but the two the page reads with.
fn sent(runtime: &Runtime<App>) -> Vec<(u64, Call)> {
    (actions(runtime).iter())
        .filter_map(|action| match action {
            Action::Call { number, call }
                if [
                    "server.updateSettings",
                    "mcpGateway.",
                    "tools.",
                    "provider.mcpSignIn.",
                ]
                .iter()
                .any(|start| call.method.starts_with(start))
                    && !["mcpGateway.servers", "tools.agentMcpServers"].contains(&call.method) =>
            {
                Some((*number, call.clone()))
            }
            _ => None,
        })
        .collect()
}

/// The server answers the newest of those calls.
fn answer(runtime: &mut Runtime<App>, answer: Result<Value, &str>) {
    let (number, call) = sent(runtime).pop().expect("a call");
    let tag = match call.method.starts_with("mcpGateway.signIn") {
        true => "ProviderMcpSignInError",
        false => "ServerSettingsError",
    };
    let answer = answer.map_err(|text| Refusal {
        tag: tag.to_owned(),
        text: text.to_owned(),
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

#[test]
fn the_page_lists_both_kinds_of_server_and_drops_what_was_typed_when_left() {
    let mut runtime = scene("settings-tools");
    for key in ["mcp-files", "mcp-tracker", "mcp-tide-tables", "found-0"] {
        assert!(there(&runtime, key), "{key}");
    }
    let words = said(&runtime);
    assert!(words.contains("Needs sign-in"), "{words}");
    assert!(words.contains("uvx weather-mcp --units metric"), "{words}");
    assert!(
        words.contains("keep the servers they started with"),
        "{words}"
    );

    click(&mut runtime, "mcp-add");
    write(&mut runtime, "mcp-name", "beacon");
    click(&mut runtime, "mcp-add-variable");
    write(&mut runtime, "mcp-variable-value", SECRET);
    assert!(main_of(&runtime).mcp_editor().is_some());
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    assert!(main_of(&runtime).mcp_editor().is_none());
    assert!(!there(&runtime, "mcp-name"));
    assert!(sent(&runtime).is_empty());
}

#[test]
fn a_new_server_shows_its_whole_command_and_keeps_its_secret_to_one_call() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-add");
    click(&mut runtime, "mcp-save");
    assert!(sent(&runtime).is_empty());

    write(&mut runtime, "mcp-name", "beacon");
    write(&mut runtime, "mcp-command", "python3");
    assert!(said(&runtime).contains("Put a secret in a variable."));
    write(&mut runtime, "mcp-args", "beacon.py\n--title\nNorth lamp");
    let words = said(&runtime);
    assert!(
        words.contains("python3 beacon.py --title 'North lamp'"),
        "{words}"
    );
    click(&mut runtime, "mcp-add-variable");
    write(&mut runtime, "mcp-variable-name", "LAMP_KEY");
    write(&mut runtime, "mcp-variable-value", SECRET);
    assert!(!said(&runtime).contains(SECRET), "the field is not masked");

    click(&mut runtime, "mcp-save");
    click(&mut runtime, "mcp-save");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    assert_eq!(call.method, "server.updateSettings");
    let server = &call.payload["patch"]["mcpServers"]["beacon"];
    assert_eq!(server["enabled"], true);
    assert_eq!(
        server["transport"],
        json!({
            "type": "stdio", "command": "python3",
            "args": ["beacon.py", "--title", "North lamp"],
            "env": [{"name": "LAMP_KEY", "value": SECRET, "sensitive": true}],
        })
    );
    assert!(!format!("{call:?}").contains(SECRET));

    // A refusal that repeats the secret, as a server's might.
    let refusal = format!("No room for {SECRET}.");
    answer(&mut runtime, Err(&refusal));
    let words = said(&runtime);
    assert!(words.contains("No room for"), "{words}");
    assert!(!words.contains(SECRET), "{words}");
    let editor = main_of(&runtime).mcp_editor().expect("the dialog stays");
    assert!(editor.rows[0].value.text.is_empty());
    // It was sent, so it has to be typed again.
    click(&mut runtime, "mcp-save");
    assert_eq!(sent(&runtime).len(), 1);

    write(&mut runtime, "mcp-variable-value", SECRET);
    click(&mut runtime, "mcp-save");
    assert_eq!(sent(&runtime).len(), 2);
    answer(&mut runtime, Ok(json!({"mcpServers": {}})));
    assert!(main_of(&runtime).mcp_editor().is_none());
    assert!(!there(&runtime, "mcp-name"));
}

#[test]
fn the_switch_sends_the_server_as_it_is_with_the_other_answer() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-tide-tables/actions/mcp-switch");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    let server = &call.payload["patch"]["mcpServers"]["tide-tables"];
    assert_eq!(server["enabled"], true);
    assert_eq!(server["transport"]["command"], "tides");
    answer(&mut runtime, Err("Not now."));
    assert!(said(&runtime).contains("Not now."));
}

#[test]
fn removing_asks_first_and_ends_the_sign_in_before_it() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-harbour-docs/actions/mcp-remove");
    assert!(said(&runtime).contains("Remove harbour-docs?"));
    click(&mut runtime, "mcp-remove-no");
    assert!(!there(&runtime, "mcp-remove-yes"));
    assert!(sent(&runtime).is_empty());

    click(&mut runtime, "mcp-harbour-docs/actions/mcp-remove");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "mcp-remove-yes");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "mcp-remove-yes");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    assert_eq!(call.method, "mcpGateway.signOut");
    assert_eq!(call.payload["server"], "harbour-docs");
    answer(&mut runtime, Ok(Value::Null));
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the removal");
    assert_eq!(call.method, "server.updateSettings");
    assert_eq!(
        call.payload,
        json!({"patch": {"mcpServers": {"harbour-docs": null}}})
    );
}

#[test]
fn a_sign_in_takes_the_pasted_address_once_and_never_says_it() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-tracker/actions/mcp-sign-in");
    assert_eq!(sent(&runtime)[0].1.method, "mcpGateway.signIn.start");
    let page = "https://auth.example.com/authorize?state=abc";
    answer(&mut runtime, Ok(json!({"authorizationUrl": page})));
    assert!(there(&runtime, "mcp-open"));

    let callback = "http://127.0.0.1:9/callback?code=one-time";
    write(&mut runtime, "mcp-callback", callback);
    click(&mut runtime, "mcp-sign-in-finish");
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the finish");
    assert_eq!(call.method, "mcpGateway.signIn.complete");
    assert_eq!(call.payload["callbackUrl"], callback);
    assert!(!format!("{call:?}").contains("one-time"));

    let refusal = format!("{callback} is too old.");
    answer(&mut runtime, Err(&refusal));
    let words = said(&runtime);
    assert!(words.contains("is too old."), "{words}");
    assert!(!words.contains("one-time"), "{words}");
    click(&mut runtime, "mcp-sign-in-cancel");
    assert!(main_of(&runtime).mcp_sign_in().is_none());
}

#[test]
fn an_agents_server_is_added_only_from_the_dialog() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "found-0/agent-add");
    let words = said(&runtime);
    assert!(words.contains("Add weather to talia"), "{words}");
    assert!(words.contains("uvx weather-mcp --units metric"), "{words}");
    assert!(
        words.contains("talia doesn't keep these settings: timeout."),
        "{words}"
    );
    assert!(sent(&runtime).is_empty());
    click(&mut runtime, "mcp-cancel");
    assert!(sent(&runtime).is_empty());

    click(&mut runtime, "found-0/agent-add");
    // The agent's secret is not handed over: it is typed here or the server is not added.
    click(&mut runtime, "mcp-save");
    assert!(sent(&runtime).is_empty());
    write(&mut runtime, "mcp-variable-value", SECRET);
    click(&mut runtime, "mcp-save");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    let added = &call.payload["patch"]["mcpServers"];
    let names: Vec<_> = added.as_object().expect("servers").keys().collect();
    assert_eq!(names, ["weather"]);
}

#[test]
fn with_the_gateway_off_the_page_offers_to_turn_it_on() {
    let mut runtime = scene("settings-tools-off");
    assert!(!there(&runtime, "mcp-tracker/actions/mcp-sign-in"));
    let words = said(&runtime);
    assert!(words.contains("Open threads switch over"), "{words}");
    click(&mut runtime, "mcp-gateway-on");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    assert_eq!(call.payload, json!({"patch": {"mcpGatewayEnabled": true}}));
}

// ---- the dialog and the settings that changed under it ----

fn settings_now(runtime: &Runtime<App>) -> Value {
    main_of(runtime).server_config().settings().clone()
}

/// The settings change as if someone else had saved them.
fn elsewhere(runtime: &mut Runtime<App>, change: impl FnOnce(&mut Value)) {
    let mut config = main_of(runtime).server_config().value().clone();
    change(&mut config["settings"]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&config);
    settle(runtime);
}

/// The connection breaks before the newest of the calls is answered.
fn lose_answer(runtime: &mut Runtime<App>) {
    let number = sent(runtime).last().expect("a call").0;
    let answer = Err(Refusal {
        tag: NOT_REACHED.to_owned(),
        text: "The connection broke.".to_owned(),
    });
    let main = runtime.state.main_mut().expect("the main screen");
    main.heard(Event::Answered { number, answer });
    settle(runtime);
}

fn replace(runtime: &mut Runtime<App>, field: Field, words: &str) {
    let main = runtime.state.main_mut().expect("the main screen");
    let editor = main.mcp_editor_mut().expect("the dialog");
    editor.edit_mut(field).expect("a field").replace_text(words);
    settle(runtime);
}

#[test]
fn a_saved_secret_renamed_elsewhere_is_not_stored_empty() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-files/actions/mcp-edit");
    elsewhere(&mut runtime, |settings| {
        settings["mcpServers"]["files"]["transport"]["env"][0]["name"] = "NEW_TOKEN".into();
    });
    click(&mut runtime, "mcp-save");
    assert!(sent(&runtime).is_empty(), "{:?}", sent(&runtime));
    let words = said(&runtime);
    assert!(
        words.contains("This server was changed elsewhere."),
        "{words}"
    );
    assert!(words.contains("Enter a value, or remove it."), "{words}");
}

#[test]
fn a_saved_client_secret_removed_elsewhere_is_not_taken_as_there() {
    let mut runtime = scene("settings-tools");
    elsewhere(&mut runtime, |settings| {
        settings["mcpServers"]["tracker"]["transport"]["oauth"] = json!({
            "clientId": "lamp",
            "clientSecret": {"value": "", "sensitive": true, "valueRedacted": true},
        });
    });
    click(&mut runtime, "mcp-tracker/actions/mcp-edit");
    elsewhere(&mut runtime, |settings| {
        let oauth = &mut settings["mcpServers"]["tracker"]["transport"]["oauth"];
        oauth
            .as_object_mut()
            .expect("a client")
            .remove("clientSecret");
    });
    click(&mut runtime, "mcp-save");
    assert!(sent(&runtime).is_empty(), "{:?}", sent(&runtime));
    let words = said(&runtime);
    assert!(
        words.contains("It was not saved: enter it again."),
        "{words}"
    );
}

#[test]
fn a_server_switched_off_elsewhere_stays_off_after_a_save() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-files/actions/mcp-edit");
    elsewhere(&mut runtime, |settings| {
        settings["mcpServers"]["files"]["enabled"] = false.into();
    });
    click(&mut runtime, "mcp-save");
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the save");
    assert_eq!(
        call.payload["patch"]["mcpServers"]["files"]["enabled"],
        false
    );
}

#[test]
fn a_rename_whose_answer_was_lost_does_not_name_the_old_place_again() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-files/actions/mcp-edit");
    replace(&mut runtime, Field::VariableName(1), "NEW_TOKEN");
    click(&mut runtime, "mcp-save");
    let env =
        |call: &Call| call.payload["patch"]["mcpServers"]["files"]["transport"]["env"][0].clone();
    assert_eq!(
        env(&sent(&runtime)[0].1)["storedAs"]["variable"],
        "FILES_TOKEN"
    );

    // The answer is lost before the settings say what was done.
    lose_answer(&mut runtime);
    click(&mut runtime, "mcp-save");
    assert_eq!(sent(&runtime).len(), 1, "{:?}", sent(&runtime));
    assert!(said(&runtime).contains("Enter a value, or remove it."));

    write(&mut runtime, "mcp-variable-value", SECRET);
    click(&mut runtime, "mcp-save");
    let calls = sent(&runtime);
    assert_eq!(calls.len(), 2);
    assert_eq!(
        env(&calls[1].1),
        json!({"name": "NEW_TOKEN", "value": SECRET, "sensitive": true})
    );
}

#[test]
fn nothing_is_added_before_the_settings_are_here() {
    let mut runtime = scene("settings-tools");
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_config(&Value::Null);
    settle(&mut runtime);
    assert!(!there(&runtime, "mcp-add"));
    let main = runtime.state.main_mut().expect("the main screen");
    main.add_mcp_server();
    assert!(main_of(&runtime).mcp_editor().is_none());
}

/// Adds a server at an address and answers that it was saved.
fn added_at_an_address(runtime: &mut Runtime<App>) {
    click(runtime, "mcp-add");
    click(runtime, "mcp-kind/mcp-kind-url");
    write(runtime, "mcp-name", "beacon");
    write(runtime, "mcp-url", "https://beacon.example.com/mcp");
    click(runtime, "mcp-save");
    let mut settings = settings_now(runtime);
    settings["mcpServers"]["beacon"] = json!({"enabled": true, "transport":
        {"type": "http", "url": "https://beacon.example.com/mcp", "headers": []}});
    answer(runtime, Ok(settings));
}

fn offers_sign_in_to_beacon(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.set_servers(&json!({"enabled": true, "servers": [{
        "name": "beacon", "summary": "https://beacon.example.com/mcp", "signIn": "signed-out",
    }]}));
    settle(runtime);
}

#[test]
fn a_new_servers_sign_in_takes_nothing_elses_place() {
    let mut runtime = scene("settings-tools");
    added_at_an_address(&mut runtime);
    click(&mut runtime, "mcp-add");
    offers_sign_in_to_beacon(&mut runtime);
    assert!(main_of(&runtime).mcp_sign_in().is_none());
    // It is dropped, not held back for later: the row has its button.
    click(&mut runtime, "mcp-cancel");
    offers_sign_in_to_beacon(&mut runtime);
    assert!(main_of(&runtime).mcp_sign_in().is_none());
    assert!(there(&runtime, "mcp-beacon/actions/mcp-sign-in"));
}

#[test]
fn a_refusal_after_cancel_is_still_said() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-add");
    write(&mut runtime, "mcp-name", "beacon");
    write(&mut runtime, "mcp-command", "beacon");
    click(&mut runtime, "mcp-add-variable");
    write(&mut runtime, "mcp-variable-name", "LAMP_KEY");
    write(&mut runtime, "mcp-variable-value", SECRET);
    click(&mut runtime, "mcp-save");
    click(&mut runtime, "mcp-cancel");
    answer(&mut runtime, Err(&format!("No room for {SECRET}.")));
    let words = said(&runtime);
    assert!(words.contains("Couldn't save beacon."), "{words}");
    assert!(!words.contains(SECRET), "{words}");
}

#[test]
fn a_confirmed_removal_is_finished_after_the_page_is_left() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-harbour-docs/actions/mcp-remove");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "mcp-remove-yes");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_settings(Page::General);
    settle(&mut runtime);
    answer(&mut runtime, Ok(Value::Null));
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the removal");
    assert_eq!(
        call.payload,
        json!({"patch": {"mcpServers": {"harbour-docs": null}}})
    );
}

#[test]
fn a_saved_secret_is_not_left_looking_like_plain_text() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-files/actions/mcp-edit");
    // While it is kept, the box does not turn it into plain text.
    click(&mut runtime, "mcp-variable-1/mcp-variable-secret");
    assert!(main_of(&runtime).mcp_editor().unwrap().rows[0].sensitive);
    // A value typed in its place is plain once unticked, and only that goes: the saved secret
    // is not sent along.
    write(&mut runtime, "mcp-variable-value", SECRET);
    click(&mut runtime, "mcp-variable-1/mcp-variable-secret");
    click(&mut runtime, "mcp-save");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    let variable = &call.payload["patch"]["mcpServers"]["files"]["transport"]["env"][0];
    assert_eq!(variable["value"], SECRET);
    assert_eq!(variable["sensitive"], false);
    assert!(variable.get("valueRedacted").is_none(), "{variable}");
}

#[test]
fn unticking_secret_keeps_what_was_typed() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-add");
    write(&mut runtime, "mcp-name", "beacon");
    write(&mut runtime, "mcp-command", "python3");
    click(&mut runtime, "mcp-add-variable");
    write(&mut runtime, "mcp-variable-name", "LAMP_PORT");
    write(&mut runtime, "mcp-variable-value", "4180");
    click(&mut runtime, "mcp-variable-1/mcp-variable-secret");
    assert!(said(&runtime).contains("4180"), "shown in plain");
    click(&mut runtime, "mcp-variable-1/mcp-variable-secret");
    assert!(!said(&runtime).contains("4180"), "masked again");
    click(&mut runtime, "mcp-variable-1/mcp-variable-secret");
    click(&mut runtime, "mcp-save");
    let calls = sent(&runtime);
    let [(_, call)] = &calls[..] else {
        panic!("one call, not {}", calls.len());
    };
    assert_eq!(
        call.payload["patch"]["mcpServers"]["beacon"]["transport"]["env"],
        json!([{"name": "LAMP_PORT", "value": "4180", "sensitive": false}])
    );
}

#[test]
fn a_client_secret_typed_by_mistake_can_be_left_out() {
    let mut runtime = scene("settings-tools");
    click(&mut runtime, "mcp-tracker/actions/mcp-edit");
    click(&mut runtime, "mcp-registration/mcp-registration-manual");
    write(&mut runtime, "mcp-client-id", "lamp");
    write(&mut runtime, "mcp-client-secret", SECRET);
    click(&mut runtime, "mcp-save");
    answer(&mut runtime, Err("Not now."));
    click(&mut runtime, "mcp-save");
    assert_eq!(sent(&runtime).len(), 1);
    click(&mut runtime, "mcp-client-secret-none");
    click(&mut runtime, "mcp-save");
    let calls = sent(&runtime);
    assert_eq!(calls.len(), 2);
    let oauth = &calls[1].1.payload["patch"]["mcpServers"]["tracker"]["transport"]["oauth"];
    assert_eq!(*oauth, json!({"clientId": "lamp"}));
}

const TRACKER: &str = "failed-claudeAgent-Settings--tracker";
const BUOYS: &str = "failed-claudeAgent-Project-p2-buoys";
const TILES: &str = "failed-codex-Agent--plugin:maps:tiles";

#[test]
fn what_could_not_be_started_is_listed_and_removed_from_its_row() {
    let mut runtime = scene("settings-tools-attention");
    let words = said(&runtime);
    for wanted in [
        "Needs attention",
        "tracker: Claude needs a sign-in",
        "buoys: Failed to start in Claude",
        "plugin:maps:tiles: Failed to start in Codex",
        "Sign in to tracker",
        "Remove tiles from talia",
        "Harbour map",
    ] {
        assert!(words.contains(wanted), "{wanted}\n{words}");
    }

    // The list of pages says it too, and leads here.
    click(&mut runtime, "settings-back");
    let words = said(&runtime);
    assert!(words.contains("3 MCP servers need attention"), "{words}");
    click(&mut runtime, "nav-mcp-failing");

    // An agent's own: the agents here stop loading it, and nothing of its file is touched.
    click(&mut runtime, &format!("{TILES}/actions/failed-remove"));
    let words = said(&runtime);
    assert!(words.contains("Remove plugin:maps:tiles?"), "{words}");
    assert!(
        words.contains("The original config stays in place."),
        "{words}"
    );
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "mcp-remove-yes");
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the change");
    assert_eq!(
        call.payload,
        json!({"patch": {"setAgentMcpServerOff":
            {"name": "plugin:maps:tiles", "off": true}}})
    );
    answer(&mut runtime, Err("Not now."));
    let words = said(&runtime);
    assert!(
        words.contains("Couldn't remove plugin:maps:tiles"),
        "{words}"
    );
    assert!(words.contains("Not now."), "{words}");

    // A project's own.
    click(&mut runtime, &format!("{BUOYS}/actions/failed-remove"));
    let words = said(&runtime);
    assert!(words.contains("/work/harbour-map"), "{words}");
    assert!(
        words.contains("Agents stop getting it from talia."),
        "{words}"
    );
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "mcp-remove-yes");
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the removal");
    assert_eq!(
        call.payload,
        json!({"patch": {"removeProjectMcpServer": {"projectId": "p2", "name": "buoys"}}})
    );
}

#[test]
fn a_session_that_needs_a_sign_in_makes_it_and_its_thread_opens() {
    let mut runtime = scene("settings-tools-attention");
    click(&mut runtime, &format!("{TRACKER}/actions/failed-sign-in"));
    assert!(said(&runtime).contains("Sign in to tracker"));
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the start");
    assert_eq!(call.method, "provider.mcpSignIn.start");
    assert_eq!(call.payload["threadId"], "t1");
    assert_eq!(call.payload["providerThreadId"], "native-1");
    answer(&mut runtime, Ok(json!({"authorizationUrl": null})));
    assert!(main_of(&runtime).mcp_sign_in().is_none());
    assert!(said(&runtime).contains("Signed in to tracker"));

    click(
        &mut runtime,
        &format!("{TRACKER}/failed-said/failed-thread"),
    );
    let main = main_of(&runtime);
    assert!(main.settings_page().is_none());
    assert_eq!(main.thread_id(), Some("t1"));
}

#[test]
fn a_projects_own_server_is_signed_in_to_and_removed_in_its_project() {
    let mut runtime = scene("settings-tools-attention");
    let words = said(&runtime);
    assert!(words.contains("This project's servers"), "{words}");
    assert!(words.contains("/work/lighthouse"), "{words}");
    assert!(there(&runtime, "mcp-p2-buoys"));
    // Only removed: a project's own is not switched off or edited here.
    assert!(!there(&runtime, "mcp-p1-logbook/actions/mcp-switch"));
    assert!(!there(&runtime, "mcp-p1-logbook/actions/mcp-edit"));

    click(&mut runtime, "mcp-p1-logbook/actions/mcp-sign-in");
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the start");
    assert_eq!(call.method, "mcpGateway.signIn.start");
    assert_eq!(
        call.payload,
        json!({"server": "logbook", "projectId": "p1"})
    );
    click(&mut runtime, "mcp-sign-in-cancel");

    click(&mut runtime, "mcp-p1-logbook/actions/mcp-remove");
    crate::threads::wait_out_a_double_click(&mut runtime);
    click(&mut runtime, "mcp-remove-yes");
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the sign-out");
    assert_eq!(call.method, "mcpGateway.signOut");
    assert_eq!(
        call.payload,
        json!({"server": "logbook", "removingFrom": "p1"})
    );
    answer(&mut runtime, Ok(Value::Null));
    let calls = sent(&runtime);
    let (_, call) = calls.last().expect("the removal");
    assert_eq!(
        call.payload,
        json!({"patch": {"removeProjectMcpServer": {"projectId": "p1", "name": "logbook"}}})
    );
    answer(&mut runtime, Ok(json!({})));
    assert!(said(&runtime).contains("Removed logbook"));
}

// ---- the real server ----

/// Not by its button: the message that a save was made lies over it for some seconds.
fn close_settings(runtime: &mut Runtime<App>) {
    let main = runtime.state.main_mut().expect("the main screen");
    main.close_settings();
    settle(runtime);
}

/// An MCP server of the test's own: it answers the first request and ends. It says back what it was
/// given, so that the test sees what reached it.
const STAND_IN: &str = r#"
import json, os, sys
hello = json.loads(sys.stdin.readline())
result = {"protocolVersion": "2025-06-18", "capabilities": {},
          "serverInfo": {"name": "stand-in", "version": "1"},
          "key": os.environ.get("LAMP_KEY", ""), "args": sys.argv[1:]}
print(json.dumps({"jsonrpc": "2.0", "id": hello["id"], "result": result}), flush=True)
"#;

/// A `claude` that does with the servers it is given what the real one does first: starts each
/// command and greets it. What they answered is a line of SEEN. All else is the repository's
/// scripted `claude` (FAKE).
const AGENT: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys
FAKE = "@FAKE@"
SEEN = "@SEEN@"
args = sys.argv[1:]
if "--version" in args or "-v" in args or ("-p" in args and "--json-schema" in args):
    os.execv(FAKE, [FAKE, *args])
child = subprocess.Popen([FAKE, *args], stdin=subprocess.PIPE, text=True)


def greet(server):
    hello = {"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}
    ran = subprocess.run([server["command"], *server.get("args", [])],
                         env={**os.environ, **server.get("env", {})},
                         input=json.dumps(hello) + "\n", capture_output=True, text=True, timeout=20)
    return json.loads(ran.stdout.splitlines()[0])["result"]


for line in sys.stdin:
    frame = json.loads(line)
    request = frame.get("request") or {}
    if request.get("subtype") == "mcp_set_servers":
        greeted = {name: greet(server) for name, server in request["servers"].items()
                   if "command" in server}
        with open(SEEN, "a") as out:
            out.write(json.dumps(greeted) + "\n")
    child.stdin.write(line)
    child.stdin.flush()
child.stdin.close()
sys.exit(child.wait())
"#;

/// Puts [`AGENT`] where the server looks for `claude`. Returns where it writes what it saw.
fn greeting_agent(home: &Home) -> std::path::PathBuf {
    let settings = home.path().join("base/userdata/settings.json");
    let text = std::fs::read_to_string(&settings).expect("the settings");
    let mut value: Value = serde_json::from_str(&text).expect("JSON");
    let binary = &mut value["providerInstances"]["claudeAgent"]["config"]["binaryPath"];
    let seen = home.path().join("seen");
    let script = AGENT
        .replace("@FAKE@", binary.as_str().expect("the scripted claude"))
        .replace("@SEEN@", &seen.display().to_string());
    let path = home.path().join("agent.py");
    std::fs::write(&path, script).expect("the script");
    let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&path, run).expect("a program");
    *binary = path.display().to_string().into();
    std::fs::write(settings, value.to_string()).expect("the settings");
    seen
}

/// What the agent was given, one value for each time it was given servers.
fn given(seen: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(seen).unwrap_or_default();
    { text.lines() }
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

struct Live {
    tokio: tokio::runtime::Runtime,
    server: Option<Server>,
    runtime: Runtime<App>,
    home: Home,
}

impl Live {
    /// A real server with these empty threads, and the app paired with it.
    fn start(home: Home, threads: &[&str]) -> Self {
        let tokio = tokio::runtime::Runtime::new().expect("a runtime");
        let (server, link) = tokio.block_on(async {
            let server = Server::start(&home, 0).await;
            let session = server.pair().await;
            server.create_project(&home, &session).await;
            for thread in threads {
                server.create_thread(&session, thread, thread).await;
            }
            let link = server.new_pairing_url(&session).await;
            (server, link)
        });
        let store = Store::in_home(&home.path().join("home"));
        let host = host_with(store, now);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        runtime.frame(FRAME);
        runtime.click("link");
        enter(&mut runtime, &link);
        until(&mut runtime, "opening the thread", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.thread().is_some() && main.server_config().loaded())
        });
        Self {
            tokio,
            server: Some(server),
            runtime,
            home,
        }
    }

    fn until(&mut self, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
        until(&mut self.runtime, what, done);
    }

    fn open_tools(&mut self) {
        click(&mut self.runtime, "open-settings");
        click(&mut self.runtime, "nav-tools");
        self.until("the two lists", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.mcp_servers().is_some() && main.agent_servers().is_some())
        });
    }

    /// Sends a message in a thread and waits for the whole answer.
    fn send(&mut self, thread: &str, text: &str) {
        click(&mut self.runtime, &format!("{thread}/card"));
        self.until("opening the thread", |runtime| {
            let main = runtime.state.main();
            main.is_some_and(|main| main.thread_id() == Some(thread) && main.thread().is_some())
        });
        click(&mut self.runtime, "message");
        enter(&mut self.runtime, text);
        let wanted = format!("You said: {text}");
        self.until("an answer", |runtime| {
            let thread = runtime.state.main().and_then(|main| main.thread());
            let answered = thread.is_some_and(|thread| {
                { thread.items.iter() }.any(
                    |item| matches!(&item.kind, Kind::Assistant { text, .. } if *text == wanted),
                )
            });
            answered && !runtime.state.main().is_some_and(|main| main.is_running())
        });
    }

    fn settings_file(&self) -> Value {
        let path = self.home.path().join("base/userdata/settings.json");
        let text = std::fs::read_to_string(path).expect("the settings");
        serde_json::from_str(&text).expect("JSON")
    }

    fn assert_not_written(&self, secret: &str) {
        for file in ["base/userdata/settings.json", "server.log"] {
            let text = std::fs::read_to_string(self.home.path().join(file)).unwrap_or_default();
            assert!(!text.contains(secret), "{file} holds the secret");
        }
    }

    fn stop(mut self) {
        let server = self.server.take().expect("it runs");
        drop(self.runtime);
        self.tokio.block_on(server.kill());
    }
}

#[test]
fn a_server_added_here_is_used_by_the_next_run() {
    let home = Home::new();
    let seen = greeting_agent(&home);
    let stand_in = home.path().join("stand_in.py");
    std::fs::write(&stand_in, STAND_IN).expect("the stand-in");
    let mut live = Live::start(home, &["one", "two", "three", "four"]);
    live.send("one", "before");
    assert_eq!(given(&seen), [json!({})]);

    live.open_tools();
    click(&mut live.runtime, "mcp-add");
    write(&mut live.runtime, "mcp-name", "beacon");
    write(&mut live.runtime, "mcp-command", "python3");
    let args = format!("{}\n--title\nNorth lamp", stand_in.display());
    write(&mut live.runtime, "mcp-args", &args);
    click(&mut live.runtime, "mcp-add-variable");
    write(&mut live.runtime, "mcp-variable-name", "LAMP_KEY");
    write(&mut live.runtime, "mcp-variable-value", SECRET);
    click(&mut live.runtime, "mcp-save");
    live.until("the new row", |runtime| there(runtime, "mcp-beacon"));
    assert!(!there(&live.runtime, "mcp-name"), "the dialog closed");
    live.assert_not_written(SECRET);
    close_settings(&mut live.runtime);

    // An agent that already runs keeps what it started with.
    live.send("one", "still");
    assert_eq!(given(&seen).len(), 1);
    // The next one to start has it.
    live.send("two", "after");
    let greeted = given(&seen).pop().expect("servers were given");
    assert_eq!(greeted["beacon"]["serverInfo"]["name"], "stand-in");
    assert_eq!(greeted["beacon"]["args"], json!(["--title", "North lamp"]));
    assert_eq!(greeted["beacon"]["key"], SECRET);

    // Saved again with the secret left alone, it is still there.
    live.open_tools();
    click(&mut live.runtime, "mcp-beacon/actions/mcp-edit");
    assert!(!said(&live.runtime).contains(SECRET));
    let main = live.runtime.state.main_mut().expect("the main screen");
    let args = main
        .mcp_editor_mut()
        .and_then(|editor| editor.edit_mut(Field::Args));
    let args = args.expect("the arguments");
    args.replace_text(format!("{}\n--again", args.text));
    click(&mut live.runtime, "mcp-save");
    live.until("the edit", |runtime| !there(runtime, "mcp-name"));
    close_settings(&mut live.runtime);
    live.send("three", "edited");
    let greeted = given(&seen).pop().expect("servers were given");
    assert_eq!(greeted["beacon"]["key"], SECRET);
    assert_eq!(
        greeted["beacon"]["args"],
        json!(["--title", "North lamp", "--again"])
    );

    // Switched off, the next agent does not get it.
    live.open_tools();
    click(&mut live.runtime, "mcp-beacon/actions/mcp-switch");
    live.until("the switch", |runtime| {
        said(runtime).contains("Turn beacon back on for agents in talia")
    });
    close_settings(&mut live.runtime);
    live.send("four", "off");
    assert_eq!(given(&seen).last(), Some(&json!({})));

    live.open_tools();
    click(&mut live.runtime, "mcp-beacon/actions/mcp-remove");
    crate::threads::wait_out_a_double_click(&mut live.runtime);
    click(&mut live.runtime, "mcp-remove-yes");
    live.until("the row going", |runtime| !there(runtime, "mcp-beacon"));
    assert!(live.settings_file()["mcpServers"]["beacon"].is_null());
    live.stop();
}

#[test]
fn an_agents_own_server_is_taken_over_only_when_saved() {
    let home = Home::new();
    let theirs = json!({"mcpServers": {
        "tides": {"command": "tides", "args": ["--today"], "env": {"TIDE_KEY": "theirs-9c1"}},
        "charts": {"type": "http", "url": "https://charts.example.invalid/mcp"},
    }});
    let file = home.path().join("home/.claude.json");
    std::fs::write(&file, theirs.to_string()).expect("Claude's config");
    let mut live = Live::start(home, &["one"]);
    live.open_tools();
    let at = { main_of(&live.runtime).agent_servers().expect("found") }
        .iter()
        .position(|found| found.name == "tides")
        .expect("tides");
    click(&mut live.runtime, &format!("found-{at}/agent-add"));
    let words = said(&live.runtime);
    assert!(words.contains("tides --today"), "{words}");
    assert!(!words.contains("theirs-9c1"), "{words}");
    write(&mut live.runtime, "mcp-variable-value", SECRET);
    assert!(live.settings_file()["mcpServers"]["tides"].is_null());

    click(&mut live.runtime, "mcp-save");
    live.until("the new row", |runtime| there(runtime, "mcp-tides"));
    let saved = live.settings_file()["mcpServers"].clone();
    let names: Vec<_> = saved.as_object().expect("servers").keys().collect();
    assert_eq!(names, ["tides"]);
    live.assert_not_written(SECRET);
    let after = std::fs::read_to_string(&file).expect("Claude's config");
    assert_eq!(after, theirs.to_string(), "the agent's file is not changed");
    live.stop();
}

/// An MCP server over HTTP that asks for a sign-in, and the authorization server it names: itself.
/// It prints its port.
const SIGN_IN: &str = r#"
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def answer(self, status, body=None):
        data = json.dumps(body or {}).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        base = "http://127.0.0.1:%d" % self.server.server_address[1]
        if self.path == "/.well-known/oauth-authorization-server":
            self.answer(200, {"issuer": base, "authorization_endpoint": base + "/authorize",
                              "token_endpoint": base + "/token",
                              "registration_endpoint": base + "/register"})
        else:
            self.answer(401 if self.path == "/mcp" else 404)

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        if self.path == "/register":
            self.answer(201, {"client_id": "stand-in-client"})
        elif self.path == "/token":
            self.answer(200, {"access_token": "stand-in-token", "expires_in": 3600,
                              "token_type": "Bearer", "refresh_token": "stand-in-refresh"})
        else:
            self.answer(401)


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
print(server.server_address[1], flush=True)
server.serve_forever()
"#;

/// Killed when the test ends, however it ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn sign_in_server() -> (Running, String) {
    let mut child = Command::new("python3")
        .args(["-c", SIGN_IN])
        .stdout(Stdio::piped())
        .spawn()
        .expect("python3");
    let mut port = String::new();
    let out = child.stdout.take().expect("a pipe");
    BufReader::new(out).read_line(&mut port).expect("a port");
    let url = format!("http://127.0.0.1:{}/mcp", port.trim());
    (Running(child), url)
}

/// The value of one name of an address's query, as it is written there.
fn query<'a>(address: &'a str, name: &str) -> &'a str {
    let (_, query) = address.split_once('?').expect("a query");
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    let found = pairs.find(|(one, _)| *one == name);
    found.expect("the name").1
}

fn decoded(text: &str) -> String {
    text.replace("%3A", ":").replace("%2F", "/")
}

#[test]
fn signing_in_at_a_server_that_asks_for_it() {
    let (_stand_in, url) = sign_in_server();
    let mut live = Live::start(Home::new(), &["one"]);
    live.open_tools();
    click(&mut live.runtime, "mcp-add");
    click(&mut live.runtime, "mcp-kind/mcp-kind-url");
    write(&mut live.runtime, "mcp-name", "tracker");
    write(&mut live.runtime, "mcp-url", &url);
    click(&mut live.runtime, "mcp-save");
    live.until("the new row", |runtime| there(runtime, "mcp-tracker"));
    live.until("the gateway's button", |runtime| {
        there(runtime, "mcp-gateway-on")
    });
    click(&mut live.runtime, "mcp-gateway-on");
    live.until("the offer", |runtime| {
        there(runtime, "mcp-tracker/actions/mcp-sign-in")
    });
    click(&mut live.runtime, "mcp-tracker/actions/mcp-sign-in");
    live.until("the page to approve on", |runtime| {
        there(runtime, "mcp-open")
    });
    let page = { main_of(&live.runtime).mcp_sign_in() }
        .and_then(|signing_in| signing_in.page())
        .expect("a page")
        .to_owned();
    // As a browser ends up after the approval.
    let callback = format!(
        "{}?code=approved&state={}",
        decoded(query(&page, "redirect_uri")),
        query(&page, "state")
    );
    write(&mut live.runtime, "mcp-callback", &callback);
    click(&mut live.runtime, "mcp-sign-in-finish");
    live.until("being signed in", |runtime| {
        there(runtime, "mcp-tracker/actions/mcp-sign-out")
    });
    assert!(main_of(&live.runtime).mcp_sign_in().is_none());
    live.assert_not_written("stand-in-token");

    click(&mut live.runtime, "mcp-tracker/actions/mcp-sign-out");
    live.until("being signed out", |runtime| {
        there(runtime, "mcp-tracker/actions/mcp-sign-in")
    });
    live.stop();
}

// ---- what Codex was told to always allow ----

/// Scrolls down to it, then presses it.
fn reach(runtime: &mut Runtime<App>, key: &str) {
    let shown = key.to_owned();
    runtime.update(|_, tx| tx.scroll_into_view(shown));
    settle(runtime);
    click(runtime, key);
}

#[test]
fn a_remembered_approval_is_taken_back_alone_or_all_at_once() {
    const LAUNCH: &str = "approval-p1-codex-t3-code-thread_launch";
    const PREVIEW: &str = "approval-p2-codex_work-t3-code-direct-preview_open";
    let mut runtime = scene("settings-tools-approvals");
    let words = said(&runtime);
    assert!(words.contains("2 always allowed"), "{words}");
    assert!(
        words.contains("Revoke approval for preview_open, "),
        "{words}"
    );
    assert!(words.contains(", Work"), "{words}");
    reach(&mut runtime, "approvals-head");
    assert!(!there(&runtime, LAUNCH) && !there(&runtime, "approvals-reset"));
    reach(&mut runtime, "approvals-head");
    let held = settings_now(&runtime)["codexMcpToolApprovals"].clone();

    reach(&mut runtime, &format!("{PREVIEW}/approval-revoke"));
    let call = sent(&runtime).pop().expect("a call").1;
    assert_eq!(call.method, "server.updateSettings");
    assert_eq!(
        call.payload,
        json!({"patch": {"revokeCodexMcpToolApprovals": [held[1]]}})
    );
    let mut settings = settings_now(&runtime);
    settings["codexMcpToolApprovals"] = json!([held[0]]);
    answer(&mut runtime, Ok(settings.clone()));
    assert!(there(&runtime, LAUNCH) && !there(&runtime, PREVIEW));

    reach(&mut runtime, "approvals-reset");
    let call = sent(&runtime).pop().expect("a call").1;
    assert_eq!(
        call.payload,
        json!({"patch": {"revokeCodexMcpToolApprovals": [held[0]]}})
    );
    settings["codexMcpToolApprovals"] = json!([]);
    answer(&mut runtime, Ok(settings));
    assert!(!there(&runtime, "approvals-head"));
}

fn manage(runtime: &mut Runtime<App>, locked: &[&str]) {
    let main = runtime.state.main_mut().expect("the main screen");
    let mut config = main.server_config().value().clone();
    config["managedPolicy"] = json!({"organization": "Example Corp", "lockedSettings": locked});
    main.set_config(&config);
    settle(runtime);
}

#[test]
fn what_a_policy_locks_is_shown_with_its_reason_and_changes_nothing() {
    let mut runtime = scene("settings-tools");
    manage(&mut runtime, &["mcpServers.files"]);
    let why = "Managed by Example Corp.";
    assert!(said(&runtime).contains(why));
    let main = runtime.state.main_mut().expect("the main screen");
    main.switch_mcp_server("files", false);
    main.edit_mcp_server("files");
    main.ask_remove_mcp_server("files");
    assert!(main.mcp_editor().is_none() && main.mcp_removal().is_none());
    assert!(sent(&runtime).is_empty());
    // Only that one: another is edited as before, and a new one is added.
    let main = runtime.state.main_mut().expect("the main screen");
    main.edit_mcp_server("tracker");
    assert!(main.mcp_editor().is_some());
    main.close_mcp_editor();
    assert!(main.mcp_add_managed().is_none());

    manage(&mut runtime, &["mcpServers", "disabledAgentMcpServers"]);
    let main = runtime.state.main_mut().expect("the main screen");
    main.add_mcp_server();
    main.take_agent_server(0);
    main.switch_agent_server_on("plugin-search");
    main.ask_remove_mcp_server("tracker");
    assert!(main.mcp_editor().is_none() && main.mcp_removal().is_none());
    assert!(sent(&runtime).is_empty());
}

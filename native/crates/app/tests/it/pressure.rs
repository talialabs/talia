//! The sign at the foot of the sidebar that a machine is short of something, its list, and
//! "Dismiss notice".

use rune::{Key, KeyEvent, Runtime};
use serde_json::{Value, json};
use talia_native::app::{App, Server, poll};
use talia_native_client::releases::Newer;
use talia_native_client::turns::banners::FORCE_STOP;
use talia_native_client::{Action, Event, Refusal};

use crate::window::{actions, main_of, toasted};
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn key(runtime: &mut Runtime<App>, key: Key) {
    runtime.key(KeyEvent::from(key));
    settle(runtime);
}

fn focused(runtime: &Runtime<App>) -> Option<String> {
    let elements = runtime.elements();
    let focused = elements.iter().find(|one| one.focused);
    focused
        .and_then(|one| one.key.as_deref())
        .map(str::to_owned)
}

/// The server says this of itself from now on.
fn told(runtime: &mut Runtime<App>, server: &'static str, change: impl FnOnce(&mut Value)) {
    runtime.update(move |app, tx| {
        let main = app.screen_of_mut(server).expect("a paired server");
        let mut config = main.server_config().value().clone();
        change(&mut config);
        main.set_config(&config);
        poll(app, 0.0, tx);
    });
    settle(runtime);
}

/// Every name and word on screen under the list of the sign.
fn listed(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let under = elements
        .iter()
        .filter(|one| one.path.contains("pressure-list"));
    under
        .filter_map(|one| one.label.clone().or_else(|| one.text.clone()))
        .collect()
}

fn sign(runtime: &Runtime<App>) -> Option<String> {
    let elements = runtime.elements();
    let sign = { elements.iter() }.find(|one| one.key.as_deref() == Some("host-pressure"));
    sign.and_then(|sign| sign.label.clone())
}

#[test]
fn an_overloaded_machine_has_a_sign_that_is_dismissed_for_an_hour() {
    let mut runtime = scene("pressure");
    assert_eq!(sign(&runtime).as_deref(), Some("Desk is overloaded"));
    press(&mut runtime, "host-pressure");
    let words = listed(&runtime).join("\n");
    for said in [
        "Desk is overloaded",
        "Some tasks are waiting for a free CPU.",
        "3.5 cores",
        "1 core",
        "codex (shared)",
        "Until it clears",
        "Until tomorrow",
    ] {
        assert!(words.contains(said), "no {said} in {words}");
    }
    // The keyboard is in the list, and Escape gives it back to the sign; Return opens it again.
    assert_eq!(focused(&runtime).as_deref(), Some("pressure-list"));
    key(&mut runtime, Key::Escape);
    assert!(listed(&runtime).is_empty());
    assert_eq!(focused(&runtime).as_deref(), Some("host-pressure"));
    key(&mut runtime, Key::Enter);
    assert_eq!(focused(&runtime).as_deref(), Some("pressure-list"));
    // Tab goes on to the first line, and Return presses it.
    key(&mut runtime, Key::Tab);
    let line = focused(&runtime).expect("a line of the list");
    assert!(line.starts_with("pressure-agent:env-desk:"), "{line}");
    key(&mut runtime, Key::Enter);
    assert!(listed(&runtime).is_empty(), "the thread is opened");
    press(&mut runtime, "host-pressure");
    press(&mut runtime, "pressure-hour");
    assert_eq!(sign(&runtime), None);
    assert!(listed(&runtime).is_empty());
}

#[test]
fn space_pages_the_list_and_a_press_on_its_edge_leaves_it_open() {
    let mut runtime = scene("pressure-machines");
    // More agents than the list is high.
    for server in ["env-desk", "env-tower"] {
        told(&mut runtime, server, |config| {
            let agents = &mut config["hostPressure"]["heaviestAgents"];
            let one = agents[0].clone();
            *agents = json!(vec![one; 12]);
        });
    }
    press(&mut runtime, "host-pressure");
    let place = |runtime: &Runtime<App>, key: &str| {
        let mut elements = runtime.elements().into_iter();
        let found = elements.find(|one| one.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let [left, top, ..] = place(&runtime, "pressure-list");
    let (x, y) = (left + 4.0, top + 40.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    settle(&mut runtime);
    assert_eq!(focused(&runtime).as_deref(), Some("pressure-list"));
    let before = place(&runtime, "pressure-hour")[1];
    assert!(before > top + 420.0, "the list is longer than it is high");
    key(&mut runtime, Key::Text(" ".to_owned()));
    runtime.frame(1.0);
    settle(&mut runtime);
    let after = place(&runtime, "pressure-hour")[1];
    assert!(after < before, "from {before} to {after}");
}

#[test]
fn the_warning_stands_before_the_sign_of_a_newer_version() {
    let mut runtime = scene("pressure");
    runtime.update(|app, _| {
        app.releases.found(Newer {
            version: "99.0.0".to_owned(),
            page: "https://example.test/releases".to_owned(),
            notes: String::new(),
            folder: None,
        });
    });
    settle(&mut runtime);
    let elements = runtime.elements();
    let left = |key: &str| {
        let found = elements.iter().find(|one| one.key.as_deref() == Some(key));
        found.expect("a sign in the foot").rect[0]
    };
    assert!(left("host-pressure") < left("release"));
}

#[test]
fn the_list_does_not_open_again_by_itself() {
    let mut runtime = scene("pressure");
    press(&mut runtime, "host-pressure");
    told(&mut runtime, "env-desk", |config| {
        config["hostPressure"]["cpu"] = json!("none");
    });
    assert_eq!(sign(&runtime), None);
    told(&mut runtime, "env-desk", |config| {
        config["hostPressure"]["cpu"] = json!("severe");
    });
    assert_eq!(sign(&runtime).as_deref(), Some("Desk is overloaded"));
    assert!(listed(&runtime).is_empty());

    // Nor with the sidebar, which went while it was open.
    press(&mut runtime, "host-pressure");
    for hidden in [true, false] {
        runtime.update(move |app, tx| {
            app.main_mut().expect("the main screen").sidebar_hidden = hidden;
            poll(app, 0.0, tx);
        });
        settle(&mut runtime);
    }
    assert!(sign(&runtime).is_some());
    assert!(listed(&runtime).is_empty());
}

#[test]
fn move_is_offered_only_where_the_server_says_what_blocks_one() {
    let mut runtime = scene("pressure");
    let rows = &main_of(&runtime).view.shell.threads;
    let idle = rows.iter().find(|row| row.listed && !row.is_running());
    let thread = idle.expect("a thread at rest").id.clone();
    let id = thread.clone();
    told(&mut runtime, "env-desk", move |config| {
        config["environment"]["capabilities"]["peerLinks"] = json!(true);
        config["hostPressure"]["heaviestAgents"][0]["threadId"] = json!(id);
    });
    let offer = format!("pressure-agent:env-desk:{thread}:move");
    press(&mut runtime, "host-pressure");
    assert!(
        runtime.find(&offer).is_none(),
        "an older server does not say"
    );
    told(&mut runtime, "env-desk", |config| {
        config["environment"]["capabilities"]["threadHandoffBlocked"] = json!(true);
    });
    assert!(runtime.find(&offer).is_some());
}

#[test]
fn a_refused_force_stop_on_another_machine_is_told_on_the_screen_in_front() {
    let mut runtime = scene("pressure-machines");
    told(&mut runtime, "env-tower", |config| {
        config["hostPressure"]["heaviestAgents"] = json!([
            {"threadId": "far", "agent": "claude", "memoryBytes": 1, "cpuCores": 2}
        ]);
    });
    press(&mut runtime, "host-pressure");
    press(&mut runtime, "pressure-agent:env-tower:far:stop");
    runtime.update(|app, tx| {
        let tower = app.screen_of_mut("env-tower").expect("the other server");
        let Server::Scripted(asked) = &tower.server else {
            panic!("a scene has no server");
        };
        let number = asked.iter().find_map(|action| match action {
            Action::Call { number, call } if call.method == FORCE_STOP => Some(*number),
            _ => None,
        });
        let number = number.expect("Tower was asked to stop it");
        let answer = Err(Refusal {
            tag: String::new(),
            text: "It is not running.".into(),
        });
        tower.heard(Event::Answered { number, answer });
        poll(app, 0.0, tx);
    });
    settle(&mut runtime);
    let (title, text) = toasted(&runtime).expect("a message");
    assert_eq!(title, "Could not force stop the agent");
    assert!(text.contains("It is not running."), "{text}");
}

#[test]
fn a_heavy_agent_is_force_stopped_and_opened_from_the_list() {
    let mut runtime = scene("pressure");
    let thread = main_of(&runtime).view.shell.threads[0].id.clone();
    press(&mut runtime, "host-pressure");
    let line = format!("pressure-agent:env-desk:{thread}");
    press(&mut runtime, &format!("{line}:stop"));
    let stops: Vec<_> = (actions(&runtime).iter())
        .filter_map(|action| match action {
            Action::Call { call, .. } if call.method == FORCE_STOP => Some(call.payload.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(stops, [serde_json::json!({"threadId": thread})]);
    press(&mut runtime, &line);
    assert_eq!(main_of(&runtime).thread_id(), Some(thread.as_str()));
    assert!(listed(&runtime).is_empty(), "the list closes");
}

#[test]
fn two_overloaded_machines_share_one_sign_until_it_clears() {
    let mut runtime = scene("pressure-machines");
    assert_eq!(sign(&runtime).as_deref(), Some("2 machines are overloaded"));
    press(&mut runtime, "host-pressure");
    let words = listed(&runtime).join("\n");
    for said in ["Machine overloaded", "Desk", "Tower"] {
        assert!(words.contains(said), "no {said} in {words}");
    }
    // Where the machines have different problems, each one's stand on one line.
    runtime.click("pressure-scrim");
    settle(&mut runtime);
    told(&mut runtime, "env-tower", |config| {
        config["hostPressure"]["memory"] = json!("severe");
        config["hostPressure"]["severeSince"]["memory"] = json!(1_000);
    });
    press(&mut runtime, "host-pressure");
    let words = listed(&runtime);
    let line = "Low on memory · Machine overloaded";
    assert!(words.iter().any(|one| one == line), "{words:?}");
    press(&mut runtime, "pressure-until-clear");
    assert_eq!(sign(&runtime), None);
}

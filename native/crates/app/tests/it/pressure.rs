//! The sign at the foot of the sidebar that a machine is short of something, its list, and
//! "Dismiss notice".

use rune::Runtime;
use talia_native::app::App;
use talia_native_client::Action;
use talia_native_client::turns::banners::FORCE_STOP;

use crate::window::{actions, main_of};
use crate::{scene, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

/// Every name and word on screen under the list of the sign.
fn listed(runtime: &Runtime<App>) -> Vec<String> {
    let elements = runtime.elements();
    let under = elements
        .iter()
        .filter(|one| one.path.contains("pressure-list"));
    under.filter_map(|one| one.label.clone()).collect()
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
    press(&mut runtime, "pressure-hour");
    assert_eq!(sign(&runtime), None);
    assert!(listed(&runtime).is_empty());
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
    press(&mut runtime, "pressure-until-clear");
    assert_eq!(sign(&runtime), None);
}

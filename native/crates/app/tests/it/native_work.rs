//! "Subagent work": what the helpers of an Antigravity subagent did, in a window of its own.

use rune::Runtime;
use serde_json::json;
use talia_native::app::App;
use talia_native::scenes;
use talia_native_client::Action;
use talia_native_client::rpc::Refusal;

use crate::ways::reply;
use crate::window::actions;
use crate::{scene, scene_in, settle};

fn press(runtime: &mut Runtime<App>, key: &str) {
    runtime.click(key);
    settle(runtime);
}

/// Every word on screen, one element to a line.
fn words(runtime: &Runtime<App>) -> String {
    let elements = runtime.elements().into_iter();
    elements
        .filter_map(|one| one.text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The numbers of the requests for the work, oldest first.
fn asked(runtime: &Runtime<App>) -> Vec<u64> {
    let asked = actions(runtime).iter().filter_map(|action| match action {
        Action::Call { number, call } if call.method == "orchestration.getNativeChildWork" => {
            assert_eq!(call.payload, json!({"threadId": "t1"}));
            Some(*number)
        }
        _ => None,
    });
    asked.collect()
}

#[test]
fn only_an_antigravity_subagent_offers_its_work() {
    assert!(scene("subagent-thread").find("subagent-work").is_none());
}

#[test]
fn the_window_shows_each_helper_and_reads_again_on_refresh() {
    let mut runtime = scene("subagent-work");
    let shown = words(&runtime);
    for part in [
        "Read only. These subagents cannot take messages.",
        "Gauger",
        "Earlier steps are not shown.",
        "Planner response",
        "Tool call · Running",
        "read_file tank/dipstick.txt",
        "No transcript yet.",
    ] {
        assert!(shown.contains(part), "{part} not in {shown}");
    }
    press(&mut runtime, "native-work-close");
    assert!(!words(&runtime).contains("Gauger"));

    // Opened again, it is read again, and says nothing old meanwhile.
    press(&mut runtime, "subagent-work");
    assert!(words(&runtime).contains("Loading…"));
    let before = asked(&runtime);
    press(&mut runtime, "native-work-refresh");
    assert_eq!(asked(&runtime), before, "not twice at a time");
    let number = *before.last().expect("asked");
    reply(&mut runtime, number, Ok(json!({"children": []})));
    assert!(words(&runtime).contains("The provider has no record"));

    press(&mut runtime, "native-work-refresh");
    let number = *asked(&runtime).last().expect("asked again");
    let refusal = Refusal {
        tag: "OrchestrationV2GetNativeChildWorkError".to_owned(),
        text: "{}".to_owned(),
    };
    reply(&mut runtime, number, Err(refusal));
    let shown = words(&runtime);
    assert!(
        shown.contains("Failed to read the subagent's work."),
        "{shown}"
    );
}

#[test]
fn the_window_does_not_stay_over_another_thread() {
    let mut runtime = scene("subagent-work");
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread("t2");
    settle(&mut runtime);
    assert!(runtime.find("native-work").is_none());
    let main = runtime.state.main_mut().expect("the main screen");
    main.open_thread("t1");
    settle(&mut runtime);
    assert!(runtime.find("native-work").is_none());
}

#[test]
fn a_tight_message_area_has_the_arrow_of_open_parent_alone() {
    for (width, words) in [(400.0, false), (1360.0, true)] {
        let runtime = scene_in("subagent-bar-long", (width, 860.0), || scenes::NOW);
        let all = runtime.elements();
        let open = |one: &str| all.iter().any(|it| it.text.as_deref() == Some(one));
        assert_eq!(open("Open parent"), words, "at {width}");
        assert!(open("Completed in 59m 59s"), "at {width}");
        let named = all
            .iter()
            .any(|it| it.accessible_name.as_deref() == Some("Open parent"));
        assert!(named, "at {width}");
    }
}

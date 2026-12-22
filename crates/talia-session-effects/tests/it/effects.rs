//! Every recorded scenario makes the same calls and sends the same commands at
//! the same time as upstream. tests/upstream/record.sh records them again.

use talia_app::Registry;
use talia_kernel::EffectTable;
use talia_session_effects::Effects;

use crate::world::{World, recording};

#[tokio::test]
async fn does_what_upstream_does() {
    let recording = recording();
    assert!(recording.scenarios.len() > 100);
    let mut wrong = Vec::new();
    for scenario in recording.scenarios {
        let (name, theirs) = (scenario.name.clone(), scenario.upstream.clone());
        let world = World::new(&recording.thread, scenario);
        let ours = world.play(None).await;
        if ours != theirs {
            wrong.push(format!("{name}\nours     {ours}\nupstream {theirs}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// The thread was deleted while the effect waited for the turn to end.
#[tokio::test]
async fn a_cancelled_stop_sends_no_command() {
    let recording = recording();
    let mut scenarios = recording.scenarios.into_iter();
    let scenario = scenarios.find(|s| s.name == "stop, nothing is heard");
    let world = World::new(&recording.thread, scenario.expect("the scenario"));
    let played = world.play(Some(300)).await;
    assert_eq!(played["commands"], serde_json::json!([]));
    assert_eq!(played["took"], 300);
}

/// Upstream would send the agent the text behind the link. Until that is built
/// the message starts a turn of its own, which tells the user.
#[tokio::test]
async fn a_message_with_a_context_link_is_not_steered() {
    let recording = recording();
    let mut scenarios = recording.scenarios.into_iter();
    let mut scenario = scenarios.find(|s| s.name == "steer").expect("the scenario");
    let text = "See [a.rs](t3-context://v1/mention/mention_1).";
    scenario.records["messages"][0]["text"] = serde_json::json!(text);
    let played = World::new(&recording.thread, scenario).play(None).await;
    assert_eq!(played["calls"], serde_json::json!([]));
    assert_eq!(played["commands"][0]["type"], "message.dispatch");
    assert_eq!(played["commands"][0]["text"], text);
    assert_eq!(played["failed"], serde_json::Value::Null);
}

#[test]
fn registers_every_effect_it_handles() {
    let mut app = Registry::new();
    app.add(&talia_session_effects::SessionEffects);
    let effects = app.slot::<EffectTable>();
    for kind in Effects::TYPES {
        assert!(effects.get(kind).is_some(), "{kind}");
    }
}

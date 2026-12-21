//! The provider list against the one upstream's server gave for the same
//! machine (`fixtures/upstream-config.json`, made by `oracle/regenerate.sh`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::DateTimeUtc;
use talia_prims::ManualClock;
use talia_providers::Timeouts;

use crate::machine::{self, Machine};

/// Their CLIs never answer, so they are checked with short limits.
const HANGING: [&str; 2] = ["init_hangs", "version_hangs"];

fn by_id<'a>(list: &'a [Value], id: &str) -> &'a Value {
    list.iter()
        .find(|provider| provider["instanceId"] == id)
        .unwrap_or_else(|| panic!("no instance {id}"))
}

fn ids(list: &[Value]) -> Vec<&str> {
    list.iter()
        .map(|provider| provider["instanceId"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn the_list_is_upstreams() {
    let recording = machine::read("upstream-config.json");
    let settled = recording["settled"].as_array().unwrap();
    let first = recording["first"].as_array().unwrap();
    // The recording's own time, so that "new" badges agree.
    let recorded = settled[0]["checkedAt"].as_str().unwrap();
    let clock = Arc::new(ManualClock::at(
        DateTimeUtc::parse(recorded).unwrap().epoch_millis(),
    ));
    let machine = Machine::new();
    let patient = machine.providers(&clock, Timeouts::default());
    let impatient = machine.providers(&clock, machine::impatient());

    let pending = patient.current();
    for id in HANGING {
        assert_eq!(
            machine::comparable(by_id(&pending, id), &machine.root),
            machine::comparable(by_id(first, id), &machine.root),
            "{id} before its check"
        );
    }

    // All but the two that hang are checked here.
    let others = ids(&pending)
        .into_iter()
        .filter(|id| !HANGING.contains(id))
        .map(str::to_owned)
        .collect::<Vec<_>>();
    futures_util::future::join_all(others.iter().map(|id| patient.refresh(Some(id)))).await;
    let ((), ()) = tokio::join!(
        async {
            impatient.refresh(Some(HANGING[0])).await;
        },
        async {
            impatient.refresh(Some(HANGING[1])).await;
        },
    );
    let mut list = patient.current();
    let short = impatient.current();
    for provider in &mut list {
        let id = provider["instanceId"].as_str().unwrap();
        if HANGING.contains(&id) {
            *provider = by_id(&short, id).clone();
        }
    }

    assert_eq!(ids(&list), ids(settled), "the order of the list");
    let mut wrong = Vec::new();
    for (ours, theirs) in list.iter().zip(settled) {
        let ours = machine::comparable(ours, &machine.root);
        let mut theirs = machine::comparable(theirs, &machine.root);
        if theirs["instanceId"] == "init_hangs" {
            // The message names the limit that passed.
            let message = theirs["message"].as_str().unwrap().replace("25s", "3s");
            theirs["message"] = json!(message);
        }
        if ours != theirs {
            wrong.push(format!(
                "{}\n  talia:    {ours}\n  upstream: {theirs}",
                ours["instanceId"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));

    let unchanged = patient.current();
    assert_eq!(patient.refresh(Some("no_such")).await, unchanged);
}

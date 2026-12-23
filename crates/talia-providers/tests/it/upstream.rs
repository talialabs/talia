//! The provider list against the one upstream's server gave for the same
//! machine (`fixtures/upstream-config.json`, made by `oracle/regenerate.sh`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_contracts::DateTimeUtc;
use talia_prims::ManualClock;
use talia_providers::Timeouts;

use crate::machine::{self, Machine};

/// What talia does not offer yet: it installs only what the agents' own
/// scripts install, and signs in to Claude alone.
fn without_setup(mut theirs: Value) -> Value {
    if theirs["driver"] == "cursor" {
        theirs.as_object_mut().unwrap().shift_remove("setup");
    } else if theirs.get("setup").is_some() {
        let claude = theirs["driver"] == "claudeAgent";
        let installs =
            (claude || theirs["driver"] == "codex") && theirs["setup"]["canInstall"] == true;
        theirs["setup"] = json!({"canAuthenticate": claude, "canInstall": installs});
    }
    theirs
}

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
            without_setup(machine::comparable(by_id(first, id), &machine.root)),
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
        let mut theirs = without_setup(machine::comparable(theirs, &machine.root));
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

/// The answers for a folder, `checkedAt` aside.
#[tokio::test]
async fn a_folder_has_upstreams_skills_and_commands() {
    let recording = machine::read("upstream-config.json");
    let machine = Machine::new();
    for (name, text) in recording["folderFiles"].as_object().unwrap() {
        let path = machine.root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text.as_str().unwrap()).unwrap();
    }
    let recorded = recording["settled"][0]["checkedAt"].as_str().unwrap();
    let at = DateTimeUtc::parse(recorded).unwrap().epoch_millis();
    let clock = Arc::new(ManualClock::at(at));
    let providers = machine.providers(&clock, Timeouts::default());
    providers.refresh(Some("claudeAgent")).await;
    let without_time = |provider: &Value| {
        let mut provider = machine::comparable(provider, &machine.root);
        for folder in provider["workspaceSnapshots"].as_array_mut().unwrap() {
            folder.as_object_mut().unwrap().shift_remove("checkedAt");
        }
        provider
    };
    for (folder, answers) in recording["folders"].as_object().unwrap() {
        for (catalog, theirs) in answers.as_array().unwrap().iter().enumerate() {
            let ours = crate::refresh::refresh(
                &providers,
                json!({
                    "instanceId": "claudeAgent",
                    "cwd": machine.root.join(folder),
                    "workspaceSnapshotsOnDemand": true,
                    "providerCatalogsOnDemand": catalog == 1,
                    "machineCatalog": catalog == 1,
                }),
            )
            .await
            .unwrap();
            assert_eq!(ours.len(), 1);
            assert_eq!(theirs.as_array().unwrap().len(), 1);
            assert_eq!(
                without_time(&ours[0]),
                without_setup(without_time(&theirs[0])),
                "{folder}, with the catalog's names: {}",
                catalog == 1
            );
        }
    }
}

/// Every change of one instance's settings, against what upstream's server
/// showed for it (`fixtures/settings-change.json`, made by
/// `oracle/settings-change.mjs`): the entry at once, which still lists what was
/// listed before where upstream's does, and the one after its check.
#[tokio::test]
async fn a_settings_change_keeps_what_upstream_keeps() {
    let recording = machine::read("settings-change.json");
    let recorded = recording["at"].as_str().unwrap();
    let clock = Arc::new(ManualClock::at(
        DateTimeUtc::parse(recorded).unwrap().epoch_millis(),
    ));
    let machine = Machine::new();
    for (name, files) in recording["cases"].as_object().unwrap() {
        // Upstream's server needed a slow CLI to be seen before its check.
        let files = files.as_object().unwrap().iter();
        machine.case(name, files.filter(|(file, _)| *file != "version-slow"));
    }
    let set = |entry: &Value| {
        let text = entry
            .to_string()
            .replace("<root>", &machine.root.display().to_string());
        machine.configure(|instances| {
            instances.retain(|_, other| other["driver"] != "claudeAgent");
            instances.insert("claudeAgent".into(), serde_json::from_str(&text).unwrap());
        });
    };
    set(&recording["first"]);
    let providers = machine.providers(&clock, Timeouts::default());
    let shown = || machine::comparable(by_id(&providers.current(), "claudeAgent"), &machine.root);
    let mut wrong = Vec::new();
    let mut compare = |step: &str, mut ours: Value, theirs: &Value| {
        let mut theirs = without_setup(machine::comparable(theirs, &machine.root));
        // Why a config does not read is said in other words.
        if step == "settings that do not read" {
            for entry in [&mut ours, &mut theirs] {
                let entry = entry.as_object_mut().unwrap();
                entry.shift_remove("message");
                entry.shift_remove("unavailableReason");
            }
        }
        if ours != theirs {
            wrong.push(format!("{step}\n  talia:    {ours}\n  upstream: {theirs}"));
        }
    };

    providers.refresh(None).await;
    compare("the start", shown(), &recording["before"]);
    for step in recording["steps"].as_array().unwrap() {
        let name = step["name"].as_str().unwrap();
        let theirs = step["shown"].as_array().unwrap();
        set(&step["entry"]);
        let at_once = shown();
        // Where upstream's check was over before its entry could be sent,
        // only the checked one was seen. A kept instance has no other.
        if theirs.len() > 1 || step["kept"] == true {
            compare(&format!("{name}, at once"), at_once, &theirs[0]);
        }
        providers.settings_changed().await;
        compare(name, shown(), theirs.last().unwrap());
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

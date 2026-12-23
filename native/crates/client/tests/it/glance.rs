//! What a row of the thread list says, against what the web app's own code says of the same threads
//! (`tests/upstream/glance.mjs`), and what a row of an unsent draft says (`drafts.mjs`).

use serde_json::{Value, json};
use talia_native_client::glance::drafts::preview;
use talia_native_client::glance::marks::{Pulls, State};
use talia_native_client::glance::{Link, shown};
use talia_native_client::shell::{Asking, Section, ShellFold, ThreadRow};
use talia_native_client::thread_pulls::Link as PullLink;
use talia_native_client::time::{Millis, millis};
use talia_native_client::wire::ShellItem;

/// The one thread of a case as the list has it.
fn row(thread: &Value, below: Option<&str>, now: Millis) -> ThreadRow {
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p", "title": "A project"}], "threads": [thread],
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value::<ShellItem>(item).expect("a snapshot"));
    let mut view = fold.view();
    view.wake(now);
    let mut row = ThreadRow::clone(view.thread("a").expect("the thread"));
    row.asking = below.map(|below| Asking {
        thread: "b".to_owned(),
        title: "b".to_owned(),
        approval: below == "approval",
    });
    row
}

#[test]
fn a_row_says_what_the_web_apps_says() {
    let expected: Value = serde_json::from_str(include_str!("../upstream/expected/glance.json"))
        .expect("the answers");
    let now = expected["now"].as_str().and_then(millis).expect("a time");
    let mut wrong = Vec::new();
    for case in expected["cases"].as_array().expect("cases") {
        let name = case["name"].as_str().unwrap_or_default();
        let below = case["below"].as_str();
        let link = case["phase"].as_str().map(|phase| match phase {
            "connecting" => Link::Connecting,
            "reconnecting" => Link::Reconnecting,
            _ => Link::Offline,
        });
        let row = row(&case["thread"], below, now);
        let shown = shown(&row, link);
        let ours = (
            shown.mark.map(|mark| mark.words()),
            shown.since,
            shown.recedes,
        );
        let theirs = (
            case["word"].as_str(),
            case["since"].as_str().and_then(millis),
            case["recedes"].as_bool().expect("a flag"),
        );
        if ours != theirs {
            wrong.push(format!(
                "{name}: {ours:?}, the web app {theirs:?}: {}",
                case["thread"]
            ));
        }
        // The shelf of those at work. A subagent's question is the list's to see to, and one
        // that still sleeps is on the shelf of the snoozed.
        if below.is_none() && row.snooze.is_none() {
            let at_work = row.section == Section::Working;
            if at_work != case["atWork"].as_bool().expect("a flag") {
                wrong.push(format!("{name}: at work {at_work}: {}", case["thread"]));
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_row_names_the_pull_request_the_web_apps_does() {
    let expected: Value =
        serde_json::from_str(include_str!("../upstream/expected/pulls.json")).expect("the answers");
    let mut wrong = Vec::new();
    for (index, case) in expected["cases"]
        .as_array()
        .expect("cases")
        .iter()
        .enumerate()
    {
        let links: Vec<PullLink> = serde_json::from_value(case["links"].clone()).expect("links");
        let badge = Pulls::of(&links, None).badge(None);
        let theirs = &case["badge"];
        let current = case["current"].as_u64();
        let expected = current.map(|current| {
            let others = theirs["others"].as_u64().unwrap_or(0);
            let layers = theirs["layers"].as_u64();
            let own = { links.iter() }
                .find(|link| link.number == current)
                .and_then(|link| link.snapshot.as_ref())
                .map(|one| State::of(&one.state, one.is_draft));
            let all = theirs["state"]
                .as_str()
                .map(|state| State::of(state, state == "draft"));
            let text = layers.map_or_else(
                || match others {
                    0 => current.to_string(),
                    others => format!("+{}", others + 1),
                },
                |layers| layers.to_string(),
            );
            let several = layers.is_some() || others > 0;
            (
                current,
                text,
                if several { all } else { own },
                layers.is_some(),
            )
        });
        let ours = badge.map(|badge| (badge.target.number, badge.text, badge.state, badge.stack));
        if ours != expected {
            wrong.push(format!(
                "{index}: {ours:?}, the web app {expected:?}: {case}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} differ:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

#[test]
fn a_draft_says_what_the_web_apps_says() {
    let expected: Value = serde_json::from_str(include_str!("../upstream/expected/drafts.json"))
        .expect("the answers");
    let cases = expected.as_array().expect("cases");
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|case| {
            let words = case["words"].as_str().expect("words");
            let count = case["attachments"].as_u64().expect("a count");
            let count = usize::try_from(count).expect("a small one");
            let ours = preview(words, count, case["terminal"].as_str());
            let theirs = case["preview"].as_str().expect("a preview");
            (ours != theirs).then(|| format!("{words:?}: {ours:?}, the web app {theirs:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(cases.len() > 50);
}

#[test]
fn a_row_names_the_accounts_it_was_handed_off_from() {
    let chosen = json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"});
    let thread = |more: Value| {
        let mut thread = json!({
            "id": "a", "projectId": "p", "title": "A thread", "status": "idle",
            "modelSelection": chosen, "providerInstanceId": "codex",
            "providerInstanceHistory": ["codex", "claudeAgent", "other"],
            "createdAt": "2026-12-21T09:00:00Z", "updatedAt": "2026-12-21T09:00:00Z",
        });
        if let (Some(thread), Value::Object(more)) = (thread.as_object_mut(), more) {
            thread.extend(more);
        }
        row(&thread, None, 0).handed_off_from.to_vec()
    };
    // Nothing has run: the account that is chosen is the one it is on.
    assert_eq!(thread(json!({})), ["codex", "other"]);
    // After a run it is the run's account.
    assert_eq!(
        thread(json!({"latestRunId": "r"})),
        ["claudeAgent", "other"]
    );
    assert_eq!(
        thread(json!({"providerInstanceHistory": []})),
        [] as [String; 0]
    );
}

//! Against what the web app's own code says (`tests/upstream/lineage.mjs`).

use serde_json::Value;

use super::*;

fn expected() -> Value {
    serde_json::from_str(include_str!(
        "../../../tests/upstream/expected/lineage.json"
    ))
    .expect("the file the script writes")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// A thread of the script's list, as the server writes one.
fn kin(thread: &Value) -> Kin {
    let parent = thread["parent"].as_str();
    let wire: Thread = serde_json::from_value(json!({
        "id": thread["id"],
        "projectId": "p",
        "title": "",
        "status": thread["status"],
        "activityRunStatus": thread["activity"],
        "modelSelection": {"instanceId": "claudeAgent", "model": "claude-opus-5-5"},
        "runtimeMode": "full-access",
        "interactionMode": "default",
        "createdAt": format!("1970-01-01T00:{:02}:00.000Z", thread["minute"].as_u64().unwrap()),
        "updatedAt": "1970-01-01T00:00:00.000Z",
        "forkedFrom": thread["forkedFrom"]
            .as_str()
            .map(|from| json!({"type": "run", "threadId": from})),
        "lineage": {
            "parentThreadId": parent,
            "relationshipToParent": thread["relation"],
            "sideChat": thread["sideChat"],
        },
    }))
    .expect("a thread of the list");
    Kin::of(&wire)
}

#[test]
fn the_relatives_are_the_web_apps() {
    let expected = expected();
    let threads: Vec<(&str, Kin)> = list(&expected["threads"])
        .iter()
        .map(|thread| (text(&thread["id"]), kin(thread)))
        .collect();
    let threads: Vec<(&str, &Kin)> = threads.iter().map(|(id, kin)| (*id, kin)).collect();
    for view in list(&expected["views"]) {
        let current = text(&view["current"]);
        let transfers: Vec<Transfer> = list(&view["transfers"])
            .iter()
            .map(|transfer| Transfer {
                id: String::new(),
                kind: text(&transfer["type"]).to_owned(),
                source_thread_id: text(&transfer["source"]).to_owned(),
                target_thread_id: text(&transfer["target"]).to_owned(),
                status: text(&transfer["status"]).to_owned(),
                ..Transfer::default()
            })
            .collect();
        let rows: Vec<[String; 4]> = relatives(current, &threads, &transfers)
            .into_iter()
            .map(|row| {
                [
                    row.thread,
                    row.relation.label().to_owned(),
                    row.relation.hint().to_owned(),
                    row.status,
                ]
            })
            .collect();
        let theirs: Vec<[String; 4]> = list(&view["rows"])
            .iter()
            .map(|row| ["thread", "label", "hint", "status"].map(|key| text(&row[key]).to_owned()))
            // A transfer to a subagent is a row of the subagent, which the web app has from the
            // thread itself; the script gives it no subagent.
            .filter(|row| row[0] != "gone-agent")
            .collect();
        assert_eq!(rows, theirs, "{current} with {transfers:?}");
        let own = threads.iter().find(|(id, _)| *id == current).unwrap().1;
        assert_eq!(merge_target(own), view["target"].as_str(), "{current}");
    }
}

#[test]
fn the_words_of_a_status_are_the_web_apps() {
    for pair in list(&expected()["statuses"]) {
        assert_eq!(status_label(text(&pair[0])), text(&pair[1]), "{pair}");
    }
}

#[test]
fn the_run_merged_back_is_the_web_apps() {
    for case in list(&expected()["merges"]) {
        let runs: Vec<Run> = list(&case["runs"])
            .iter()
            .map(|run| Run {
                id: format!("r{}", run[1]),
                status: text(&run[0]).to_owned(),
                ordinal: run[1].as_i64().unwrap(),
                ..Run::default()
            })
            .collect();
        assert_eq!(merge_run(&runs), case["run"].as_str(), "{case}");
    }
}

#[test]
fn a_session_is_disconnected_where_the_web_app_offers_it() {
    for case in list(&expected()["detaches"]) {
        let optional = |value: &Value| value.as_str().map(str::to_owned);
        let sessions = Sessions {
            at_work: None,
            agents: list(&case["agents"])
                .iter()
                .map(|agent| {
                    (
                        text(&agent[0]).to_owned(),
                        optional(&agent[1]),
                        optional(&agent[2]),
                    )
                })
                .collect(),
            sessions: list(&case["sessions"])
                .iter()
                .map(|one| (text(&one[0]).to_owned(), text(&one[1]).to_owned()))
                .collect(),
        };
        let offered = sessions.can_detach("t", case["active"].as_str());
        assert_eq!(Some(offered), case["offered"].as_bool(), "{case}");
    }
}

#[test]
fn a_parent_agents_title_is_the_web_apps() {
    for pair in list(&expected()["titles"]) {
        assert_eq!(agent_title(text(&pair[0])), text(&pair[1]), "{pair}");
    }
}

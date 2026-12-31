//! What the checker passes and what it says about what it does not.

use serde_json::{Value, json};
use talia_native_contract::{
    Missing, added_to_requests, check, check_answer, check_call, check_error, check_follow,
    check_item, check_refusal, is_stream,
};

/// The message of a value that has to fail.
fn refused(result: Result<(), String>) -> String {
    result.expect_err("a fault")
}

fn says(result: Result<(), String>, words: &str) {
    let said = refused(result);
    assert!(said.contains(words), "{said}");
}

const REFS: &str = "vcs.listRefs";

/// Whether an object in `value`, however deep, has the field.
fn has(value: &Value, field: &str) -> bool {
    match value {
        Value::Object(fields) => {
            fields.contains_key(field) || fields.values().any(|one| has(one, field))
        }
        Value::Array(items) => items.iter().any(|one| has(one, field)),
        _ => false,
    }
}

/// The server decodes these examples as it does a request, and a test there fails when it drops a
/// field. So each field that the pin does not know has to be in one.
#[test]
fn every_field_beyond_the_pin_is_tried_with_the_server() {
    let examples = include_str!("../../../../../crates/talia-server/tests/added_fields.json");
    let examples: Vec<Value> = serde_json::from_str(examples).unwrap();
    for example in &examples {
        check(example["method"].as_str().unwrap(), &example["payload"]).unwrap();
    }
    let is_tried = |(method, field): &(String, String)| {
        let mut examples = examples.iter();
        examples.any(|one| one["method"] == method.as_str() && has(&one["payload"], field))
    };
    let mut added = added_to_requests();
    assert!(added.contains(&(
        "orchestration.dispatchCommand".to_owned(),
        "doneTaskIds".to_owned()
    )));
    added.retain(|one| !is_tried(one));
    assert!(
        added.is_empty(),
        "without an example in crates/talia-server/tests/added_fields.json: {added:?}"
    );
}

#[test]
fn a_right_payload_passes() {
    check(REFS, &json!({"cwd": "/repo"})).unwrap();
    check(REFS, &json!({"cwd": "/repo", "limit": 200, "query": "ma"})).unwrap();
    check("vcs.switchRef", &json!({"cwd": "/repo", "refName": "main"})).unwrap();
}

#[test]
fn a_name_the_contracts_do_not_have() {
    says(
        check("vcs.cancelWorktreeSetup", &json!({})),
        "vcs.cancelWorktreeSetup: no method",
    );
    assert_eq!(is_stream("vcs.cancelWorktreeSetup"), None);
}

#[test]
fn a_call_is_not_a_stream() {
    let follow = json!({"cwd": "/repo"});
    check_follow("subscribeVcsStatus", &follow).unwrap();
    says(check_call("subscribeVcsStatus", &follow), "it is a stream");
    says(check_follow(REFS, &follow), "it has one answer");
}

#[test]
fn a_wrong_and_a_missing_field() {
    let said = refused(check(REFS, &json!({"cdw": "/repo"})));
    assert!(said.contains("`$.cwd` is missing"), "{said}");
    assert!(
        said.contains("`$.cdw` is a field the contract does not have"),
        "{said}"
    );
}

#[test]
fn a_wrong_type_and_a_number_out_of_range() {
    says(check(REFS, &json!({"cwd": 1})), "`$.cwd` is number 1");
    says(
        check(REFS, &json!({"cwd": "/r", "limit": 201})),
        "at most 200",
    );
    says(check(REFS, &json!({"cwd": "/r", "limit": 0})), "at least 1");
    says(
        check(REFS, &json!({"cwd": "/r", "limit": 1.5})),
        "not a whole number",
    );
    says(check(REFS, &json!({"cwd": "  "})), "`$.cwd` is blank");
}

#[test]
fn a_wrong_enum_value() {
    check(REFS, &json!({"cwd": "/r", "refKind": "all"})).unwrap();
    says(
        check(REFS, &json!({"cwd": "/r", "refKind": "tags"})),
        "`$.refKind` is \"tags\", not one of",
    );
}

#[test]
fn null_where_only_left_out_is_allowed() {
    // Upstream writes a key whose value is `undefined` as `null`, and reads it so.
    check(REFS, &json!({"cwd": "/r", "cursor": null})).unwrap();
    says(check(REFS, &json!({"cwd": null})), "`$.cwd` is null");
    says(
        check(REFS, &json!({"cwd": "/r", "cursor": "1"})),
        "`$.cursor`",
    );
}

#[test]
fn a_union_names_the_member_that_was_meant() {
    let command = |fields: Value| {
        let mut command = json!({"commandId": null});
        for (name, value) in fields.as_object().unwrap() {
            command[name] = value.clone();
        }
        check("orchestration.dispatchCommand", &command)
    };
    command(json!({"type": "thread.delete", "threadId": "thread"})).unwrap();
    says(
        command(json!({"type": "thread.delete", "thread": "thread"})),
        "`$.thread` is a field",
    );
    says(
        command(json!({"type": "thread.remove", "threadId": "thread"})),
        "`$.type` is \"thread.remove\", not one of",
    );
}

#[test]
fn a_record_takes_any_name_and_holds_its_values() {
    let open = |env: Value| {
        let payload = json!({"threadId": "t", "terminalId": "1", "cwd": "/r", "env": env});
        check("terminal.open", &payload)
    };
    open(json!({"MY_NAME": "x", "OTHER": ""})).unwrap();
    says(open(json!({"MY_NAME": 1})), "`$.env.MY_NAME` is number 1");
    says(open(json!({"not a name": "x"})), "(its name)");
}

#[test]
fn answers_items_and_errors() {
    let switched = json!({"refName": "main"});
    check_answer("vcs.switchRef", &switched, Missing::Fault).unwrap();
    check_answer("vcs.switchRef", &json!({"refName": null}), Missing::Fault).unwrap();
    says(
        check_answer("vcs.switchRef", &json!({}), Missing::Fault),
        "`$.refName` is missing",
    );
    check_answer("vcs.switchRef", &json!({}), Missing::Allowed).unwrap();
    // A shortened value leaves out; it does not rename.
    says(
        check_answer("vcs.switchRef", &json!({"ref": "main"}), Missing::Allowed),
        "`$.ref` is a field",
    );
    says(
        check_item("vcs.switchRef", &switched, Missing::Fault),
        "it has one answer",
    );
    says(
        check_item(
            "subscribeVcsStatus",
            &json!({"_tag": "nothing"}),
            Missing::Fault,
        ),
        "`$._tag`",
    );
    let error = json!({"_tag": "Nothing"});
    says(check_error("vcs.switchRef", &error, Missing::Allowed), "`$");
    check_refusal("vcs.switchRef", "GitCommandError").unwrap();
    check_refusal("vcs.switchRef", "NotReached").unwrap();
    says(
        check_refusal("vcs.switchRef", "GitError"),
        "no error of this method is called `GitError`",
    );
}

#[test]
fn what_the_redesign_adds_is_no_fault() {
    let dispatch = json!({
        "type": "thread.delete", "commandId": null, "threadId": "t", "retryOfRunId": "run",
    });
    // On the command the delta names it on, and on no other.
    says(
        check("orchestration.dispatchCommand", &dispatch),
        "`$.retryOfRunId` is a field",
    );
    assert_eq!(is_stream("agentSessions.importWithProgress"), Some(true));
    let item = json!({"type": "progress", "processedCount": 1});
    check_item("agentSessions.importWithProgress", &item, Missing::Fault).unwrap();
}

#[test]
fn a_union_inside_a_union_is_taken_apart() {
    // `item` is a turn item or `null`, and a turn item is one of many.
    let item = json!({"item": {"type": "file_change", "fileName": "a", "added": 1}});
    let said = refused(check_answer(
        "orchestration.getTurnItem",
        &item,
        Missing::Allowed,
    ));
    assert!(said.contains("`$.item.added` is a field"), "{said}");
}

#[test]
fn what_talia_adds_is_no_fault() {
    let write = json!({"cwd": "/r", "relativePath": "a", "contents": "", "expected": "hash"});
    check("projects.writeFile", &write).unwrap();
    check_refusal("projects.writeFile", "ProjectFileChangedError").unwrap();
    check_refusal("projects.writeFile", "ProjectWriteFileError").unwrap();
    let picture = json!({"type": "project.update", "commandId": "c", "projectId": "p",
        "projectIcon": null, "faviconUpload": "pending-1"});
    check("projects.mutate", &picture).unwrap();
    let icon = json!({"sourcePath": "favicon.svg", "sourceChangedAt": 1_600_000_000_000_i64});
    check_answer("assets.createUrl", &icon, Missing::Allowed).unwrap();
    let step = json!({"type": "progress", "updateId": "u", "targetVersion": "1"});
    check_item("server.updateServerWithProgress", &step, Missing::Allowed).unwrap();
    let chosen = json!({"projectId": "p", "expectedWorkspaceRoot": "/r", "sessions": ["/s"]});
    check("agentSessions.importChosen", &chosen).unwrap();
    check("agentSessions.list", &json!({})).unwrap();
    check(
        "appImport.allowKeys",
        &json!({"threadId": "t", "allow": true}),
    )
    .unwrap();
    assert!(check("appImport.allowKeys", &json!({"threadId": "t"})).is_err());
    let step = json!({"type": "progress", "processedCount": 1});
    check_item("agentSessions.importChosen", &step, Missing::Fault).unwrap();
}

//! Compared with upstream's own functions (`tests/oracle/apps.mjs`).

use serde_json::{Value, json};
use talia_claude_events::call_tool_result;
use talia_model::ThreadId;

use super::*;

fn recorded() -> Value {
    let text = include_str!("../../tests/fixtures/apps.json");
    serde_json::from_str(text).expect("the fixture")
}

fn each<'a>(recorded: &'a Value, key: &str) -> &'a Vec<Value> {
    recorded[key].as_array().expect("a list of cases")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

#[test]
fn a_tools_app_is_named_as_upstream_reads_it() {
    let recorded = recorded();
    for case in each(&recorded, "resourceUri") {
        let meta = Some(&case["meta"]).filter(|meta| !meta.is_null());
        assert_eq!(resource_uri(meta), case["uri"].as_str(), "{}", case["meta"]);
    }
}

#[test]
fn a_call_has_an_app_only_when_one_server_can_be_meant() {
    let recorded = recorded();
    let statuses = each(&recorded, "statuses");
    let overlaps = statuses.iter().map(|status| {
        let name = status["name"].as_str().unwrap();
        Value::Bool(prefix_overlaps(statuses, name))
    });
    assert_eq!(overlaps.collect::<Vec<_>>(), *each(&recorded, "overlaps"));
    for case in each(&recorded, "findTool") {
        let found = find_tool(statuses, case["name"].as_str().unwrap());
        let found = found.map(|(server, tool)| json!([server, tool["name"]]));
        assert_eq!(found.unwrap_or_default(), case["found"], "{}", case["name"]);
    }
}

#[test]
fn rules_and_tools_are_upstreams() {
    let recorded = recorded();
    let annotated = each(&recorded, "annotated");
    for case in each(&recorded, "rules") {
        let rules = list(&case["rules"]);
        assert_eq!(rules_may_cover(rules, &["deny"]), case["deny"] == true);
        let either = rules_may_cover(rules, &["ask", "deny"]);
        assert_eq!(either, case["askOrDeny"] == true, "{}", case["rules"]);
        let listed = annotated.iter().map(|tool| for_apps(tool, Some(rules)));
        assert_eq!(listed.collect::<Vec<_>>(), list(&case["tools"]));
        let answer = json!({ "state": { "rules": case["rules"] } });
        assert_eq!(rules_of(&answer), Some(rules));
    }
    let unread = annotated.iter().map(|tool| for_apps(tool, None));
    assert_eq!(unread.collect::<Vec<_>>(), *each(&recorded, "unread"));
    let strange = json!({ "state": { "rules": [{ "behavior": "maybe", "rule": "x" }] } });
    assert_eq!(rules_of(&strange), None);
    // A settings file Claude skipped may have held a rule that denies.
    let state = |errors: Value| json!({ "state": { "rules": [], "errors": errors } });
    assert_eq!(rules_of(&state(json!([]))), Some(&[][..]));
    for errors in [
        json!([{ "file": "settings.json" }]),
        json!("bad"),
        json!(null),
    ] {
        assert_eq!(rules_of(&state(errors.clone())), None, "{errors}");
    }
}

#[test]
fn a_result_is_upstreams_call_tool_result() {
    for case in each(&recorded(), "results") {
        let made = call_tool_result(&case["given"]);
        assert_eq!(
            talia_json::stringify(&made),
            talia_json::stringify(&case["result"]),
            "{}",
            case["given"]
        );
    }
}

#[test]
fn a_document_gets_upstreams_policy() {
    let recorded = recorded();
    for case in each(&recorded, "pages") {
        let csp = read_csp(Some(&case["csp"]).filter(|csp| !csp.is_null()));
        let html = case["html"].as_str().unwrap();
        assert_eq!(inject(html, csp.as_ref()), case["made"].as_str().unwrap());
    }
    for case in each(&recorded, "permissions") {
        let given = Some(&case["given"]).filter(|given| !given.is_null());
        let read = read_permissions(given).map(Value::Object);
        assert_eq!(read.unwrap_or_default(), case["permissions"]);
    }
}

#[test]
fn a_snapshot_is_upstreams_file_and_reference() {
    let recorded = recorded();
    let thread: ThreadId = serde_json::from_value(json!("Thread:One")).unwrap();
    let source = Source {
        thread: &thread,
        server: "weather",
        tool: "show",
        uri: "ui://x",
    };
    let folder = tempfile::tempdir().unwrap();
    let uuid = "00000000-0000-4000-8000-000000000000";
    for case in each(&recorded, "snapshots") {
        let contents = match case["contents"].as_str() {
            Some("oversized") => vec![json!({
                "uri": "ui://x", "mimeType": MIME_TYPE, "text": "a".repeat(MAX_HTML_BYTES + 1),
            })],
            _ => list(&case["contents"]).to_vec(),
        };
        let mut made = snapshot(folder.path(), uuid, &source, &contents);
        let html = made.as_mut().map(|reference| {
            let id = reference["attachmentId"].as_str().unwrap().to_owned();
            let file = folder.path().join(format!("{id}.html"));
            reference["attachmentId"] = id.replace(uuid, "<uuid>").into();
            std::fs::read_to_string(file).unwrap()
        });
        let text = |value: &Value| talia_json::stringify(value);
        assert_eq!(
            text(&made.unwrap_or_default()),
            text(&case["reference"]),
            "{}",
            case["contents"]
        );
        assert_eq!(html.as_deref(), case["html"].as_str());
    }
}

#[test]
fn a_document_nobody_takes_is_removed() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("made.html");
    let reference = json!({ "attachmentId": "made" });
    std::fs::write(&file, "<p>x</p>").unwrap();
    let kept = Stored::new(folder.path(), reference.clone()).take();
    assert_eq!(kept, Some(reference.clone()));
    assert!(file.exists());
    drop(Stored::new(folder.path(), reference));
    assert!(!file.exists());
}

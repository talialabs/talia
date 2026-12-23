//! Arguments that do not fit, refused in upstream's words. The recorder made
//! them up from the advertised schemas and asked upstream.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use talia_mcp::DEFINITIONS;

use crate::support::fixture;

/// How many cases of a tool are answered in other words, or not refused here.
/// Agents are shown one merged object where upstream decodes a tagged union,
/// and no format of an id or a colour; the tool has to check those, and what
/// several arguments mean together.
const KNOWN: [(&str, usize); 26] = [
    ("create_threads", 5),
    ("delegate_task", 6),
    ("device_screenshot", 2),
    ("html_preview", 7),
    ("preview_navigate", 27),
    ("preview_open", 4),
    ("preview_snapshot", 3),
    ("preview_wait_for", 8),
    ("schedule_task", 119),
    ("t3_attachment_prepare_upload", 5),
    ("t3_environment_preferences_update", 6),
    ("t3_feedback", 3),
    ("t3_mcp_server_update", 20),
    ("t3_project_clone", 1),
    ("t3_project_create", 4),
    ("t3_project_update", 27),
    ("t3_theme_read", 2),
    ("t3_theme_set", 13),
    ("t3_thread_configure", 4),
    ("t3_thread_launch", 30),
    ("t3_thread_list", 1),
    ("t3_thread_search", 16),
    ("t3_thread_send_attachments", 12),
    ("t3_thread_transfer", 7),
    ("t3_thread_update", 7),
    ("t3_worktree_list", 3),
];

#[test]
fn arguments_are_refused_as_upstream_does() {
    let cases: Vec<(String, Map<String, Value>, Option<String>)> =
        serde_json::from_value(fixture("arguments.json")).unwrap();
    let mut misses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (tool, arguments, expected) in cases {
        let definition = DEFINITIONS.iter().find(|it| it.name == tool).unwrap();
        let shown = talia_json::stringify(&Value::Object(arguments.clone()));
        let answer = definition.check(arguments).err();
        if answer != expected {
            let miss = format!("{shown}\n   upstream {expected:?}\n   talia    {answer:?}");
            misses.entry(tool).or_default().push(miss);
        }
    }
    for (tool, misses) in &misses {
        println!("{tool}: {}", misses.len());
        for miss in misses {
            println!("  {}", miss.chars().take(700).collect::<String>());
        }
    }
    let counts: Vec<(&str, usize)> = (misses.iter())
        .map(|(tool, misses)| (tool.as_str(), misses.len()))
        .collect();
    assert_eq!(counts, KNOWN);
}

/// The git bundle of a move is uploaded as a file of its own type.
#[test]
fn a_file_upload_names_any_type() {
    let prepare = DEFINITIONS
        .iter()
        .find(|it| it.name == "t3_attachment_prepare_upload")
        .unwrap();
    let upload = |kind: &str| {
        let upload = serde_json::json!({ "upload": {
            "type": kind, "name": "a.bundle", "mimeType": "application/x-git-bundle", "sizeBytes": 4,
        } });
        prepare.check(upload.as_object().cloned().unwrap())
    };
    assert_eq!(
        upload("file").unwrap()["upload"]["mimeType"],
        "application/x-git-bundle"
    );
    assert!(upload("image").is_err());
}

/// A thread with a chosen effort sends its options as the app keeps them.
#[test]
fn a_models_options_are_a_list_of_choices() {
    let import = DEFINITIONS
        .iter()
        .find(|it| it.name == "t3_thread_import")
        .unwrap();
    let send = |options: serde_json::Value| {
        let arguments = serde_json::json!({
            "source": { "environmentId": "here", "threadId": "thread-1", "handoffId": "h" },
            "title": "Moved", "messages": [],
            "modelSelection": { "instanceId": "claudeAgent", "model": "m", "options": options },
        });
        import.check(arguments.as_object().cloned().unwrap())
    };
    let choices =
        serde_json::json!([{ "id": "effort", "value": "medium" }, { "id": "fast", "value": true }]);
    let accepted = send(choices.clone()).unwrap();
    assert_eq!(accepted["modelSelection"]["options"], choices);
    assert!(send(serde_json::json!([{ "id": "effort" }])).is_err());
}

/// Where any JSON may stand, a null is a value: an imported thread's instance
/// given as null is not one left out, and reading the selection refuses it.
#[test]
fn a_null_stays_where_any_json_may_stand() {
    let import = DEFINITIONS
        .iter()
        .find(|it| it.name == "t3_thread_import")
        .unwrap();
    let arguments = serde_json::json!({
        "source": { "environmentId": "here", "threadId": "thread-1", "handoffId": "h" },
        "title": "Moved", "messages": [],
        "modelSelection": { "instanceId": null, "model": "m" },
    });
    let kept = import
        .check(arguments.as_object().cloned().unwrap())
        .unwrap();
    assert_eq!(
        kept["modelSelection"].get("instanceId"),
        Some(&serde_json::Value::Null)
    );

    let workflow = DEFINITIONS
        .iter()
        .find(|it| it.name == "t3_workflow")
        .unwrap();
    for (action, field) in [("start", "input"), ("store_set", "value")] {
        let arguments = serde_json::json!({ "action": action, field: null });
        let kept = workflow.check(arguments.as_object().cloned().unwrap());
        assert_eq!(kept.unwrap().get(field), Some(&serde_json::Value::Null));
    }
}

/// The app shows no thread that holds an attachment beyond these limits.
#[test]
fn an_attachment_keeps_to_the_limits_of_its_kind() {
    let send = DEFINITIONS
        .iter()
        .find(|it| it.name == "t3_thread_send_attachments")
        .unwrap();
    let check = |kind: &str, name: &str, mime: &str, size: u64| {
        let arguments = serde_json::json!({ "attachments": [{
            "type": kind, "id": "pending-1", "name": name, "mimeType": mime, "sizeBytes": size,
        }] });
        send.check(arguments.as_object().cloned().unwrap())
    };
    assert!(check("image", "x.png", "IMAGE/png", 10 << 20).is_ok());
    assert!(check("image", "x.png", "png", 1).is_err());
    assert!(check("image", "x.png", "image/png", (10 << 20) + 1).is_err());
    assert!(check("file", &"n".repeat(255), "text/plain", 20 << 20).is_ok());
    assert!(check("file", &"n".repeat(256), "text/plain", 1).is_err());
    assert!(check("file", "x", &"m".repeat(101), 1).is_err());
    assert!(check("file", "x", "text/plain", 0).is_err());
    assert!(check("file", "x", "text/plain", (50 << 20) + 1).is_err());
}

/// Without `type` an upload is an image, and refused as one
/// (`assets.ts:114-122`; the words are upstream's decoder's).
#[test]
fn an_image_upload_may_leave_out_its_type() {
    let prepare = DEFINITIONS
        .iter()
        .find(|it| it.name == "t3_attachment_prepare_upload")
        .unwrap();
    let check = |mime: &str, size: u64| {
        let upload = serde_json::json!({ "name": "a.png", "mimeType": mime, "sizeBytes": size });
        let arguments = serde_json::json!({ "upload": upload });
        let kept = prepare.check(arguments.as_object().cloned().unwrap());
        kept.map(|kept| {
            assert_eq!(Value::Object(kept), arguments);
        })
    };
    assert_eq!(check("image/png", 10 << 20), Ok(()));
    let images = r#"Expected "image/gif" | "image/jpeg" | "image/png" | "image/webp"
  at ["upload"]["mimeType"]"#;
    assert_eq!(check("text/plain", 4), Err(images.to_owned()));
    let large = r#"Expected a value less than or equal to 10485760
  at ["upload"]["sizeBytes"]"#;
    assert_eq!(check("image/png", (10 << 20) + 1), Err(large.to_owned()));
}

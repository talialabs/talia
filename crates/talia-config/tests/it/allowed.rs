//! Where talia's config may differ from upstream's, and only there.

use serde_json::{Value, json};

/// Fields another feature adds through its config part once it is built.
const NOT_BUILT: [&str; 17] = [
    "shellResumeCompletionMarker",
    "shellThreadFamilies",
    "threadLinkMetadata",
    "shellOlderSettled",
    "threadResumeCompletionMarker",
    "threadSnapshotPagination",
    "threadFind",
    "threadFindProgressive",
    "threadFindServerSkills",
    "featureFlags",
    "secretProviderSettings",
    "secretReferences",
    "secretRequestReferences",
    "pastedSecretFiles",
    "pastedSecretReferences",
    "scratchWorkspaceRoot",
    "newProjectsRoot",
];

pub fn number_environment_id(value: &mut Value) {
    match value {
        Value::Object(object) => {
            if let Some(id) = object.get_mut("environmentId") {
                *id = json!("<uuid-1>");
            }
            object.values_mut().for_each(number_environment_id);
        }
        Value::Array(array) => array.iter_mut().for_each(number_environment_id),
        _ => {}
    }
}

/// The descriptor: the same but for `databaseMigration` and for capabilities
/// talia does not have yet.
fn environment(ours: &Value, theirs: &Value) {
    let mut theirs = theirs.clone();
    theirs
        .as_object_mut()
        .expect("a descriptor")
        .shift_remove("databaseMigration");
    let capabilities = theirs["capabilities"].take();
    theirs["capabilities"] = ours["capabilities"].clone();
    assert_eq!(ours, &theirs);
    for (name, value) in ours["capabilities"].as_object().expect("capabilities") {
        if name == "repositoryIdentity" {
            assert_eq!(value, &json!(false));
        } else if name == "fileAttachments" {
            // Upstream raises it to 2 GiB for a client that reaches it
            // directly; talia keeps to the usual cap.
            assert_eq!(value, &json!({ "maxUploadBytes": 52_428_800 }));
        } else {
            assert_eq!(value, &capabilities[name], "capability {name}");
        }
    }
}

pub fn compare(ours: &Value, theirs: &Value) {
    let ours = ours.as_object().expect("a config");
    let theirs = theirs.as_object().expect("a config");
    let expected: Vec<&String> = theirs
        .keys()
        .filter(|key| !NOT_BUILT.contains(&key.as_str()))
        .collect();
    assert_eq!(ours.keys().collect::<Vec<_>>(), expected);
    for key in expected {
        let (a, b) = (&ours[key], &theirs[key]);
        match key.as_str() {
            "environment" => environment(a, b),
            // Sign-in names the cookie.
            "auth" => {
                let mut b = b.clone();
                b["sessionCookieName"] = json!("t3_session");
                assert_eq!(a, &b);
            }
            // Keybindings and providers come from their own features.
            "keybindings" | "providers" => assert_eq!(a, &json!([])),
            // The recording turns update checks off, to stay offline.
            "settings" => {
                let mut b = b.clone();
                b["enableProviderUpdateChecks"] = json!(true);
                assert_eq!(talia_json::stringify(a), talia_json::stringify(&b));
            }
            // talia writes no trace file and takes no browser traces.
            "observability" => {
                let mut b = b.clone();
                b["localTracingEnabled"] = json!(false);
                b.as_object_mut()
                    .expect("an object")
                    .shift_remove("browserTraceUpload");
                assert_eq!(a, &b);
            }
            _ => assert_eq!(talia_json::stringify(a), talia_json::stringify(b), "{key}"),
        }
    }
}

pub fn compare_event(ours: &Value, theirs: &Value) {
    for key in ["version", "sequence", "type"] {
        assert_eq!(ours[key], theirs[key], "{key}");
    }
    environment(
        &ours["payload"]["environment"],
        &theirs["payload"]["environment"],
    );
    let mut theirs = theirs["payload"].clone();
    theirs["environment"] = ours["payload"]["environment"].clone();
    assert_eq!(ours["payload"], theirs);
}

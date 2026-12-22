//! Against `tests/fixtures/at-work.json`: who upstream's own functions find
//! still at work in each set of `agy`'s files.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use talia_acp::flavor::ChildrenQuery;
use talia_antigravity::at_work::{children_at_work, detached_children, pending_reply};

fn bytes(content: &Value) -> Vec<u8> {
    if let Some(text) = content.as_str() {
        return text.as_bytes().to_vec();
    }
    if let Some(coded) = content["base64"].as_str() {
        return STANDARD.decode(coded).unwrap();
    }
    let mut bytes = content["head"].as_str().unwrap().as_bytes().to_vec();
    let pad = usize::try_from(content["pad"].as_u64().unwrap()).unwrap();
    bytes.resize(bytes.len() + pad, b' ');
    bytes
}

/// What a case has below `antigravity-acp/brain`.
pub fn lay(profile: &Path, case: &Value) {
    let brain = profile.join("antigravity-acp/brain");
    fs::create_dir_all(&brain).unwrap();
    let at = |name: &str| {
        let file = brain.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        file
    };
    for (name, content) in case["files"].as_object().unwrap() {
        fs::write(at(name), bytes(content)).unwrap();
    }
    for folder in case["folders"].as_array().into_iter().flatten() {
        fs::create_dir_all(brain.join(folder.as_str().unwrap())).unwrap();
    }
    for (name, target) in case["links"].as_object().into_iter().flatten() {
        symlink(brain.join(target.as_str().unwrap()), at(name)).unwrap();
    }
}

fn cases() -> (Vec<Value>, Vec<Value>) {
    let fixture: Value = serde_json::from_str(include_str!("../fixtures/at-work.json")).unwrap();
    let list = |key: &str| fixture[key].as_array().unwrap().clone();
    (list("queries"), list("cases"))
}

fn words(value: &Value) -> Vec<String> {
    let all = value.as_array().into_iter().flatten();
    all.map(|it| it.as_str().unwrap().to_owned()).collect()
}

fn query(asked: &Value, session: &str) -> ChildrenQuery {
    let sessions = asked["sessions"].as_object().into_iter().flatten();
    ChildrenQuery {
        session: session.to_owned(),
        tasks: words(&asked["tasks"]),
        sessions: sessions
            .map(|(task, ids)| (task.clone(), words(ids)))
            .collect(),
        parked_only: asked["parkedOnly"] == true,
        parked: words(&asked["parked"]),
    }
}

/// Runs `answer` on every case's profile and names those that differ.
fn each_case(answer: impl Fn(&Path, &str, &Value, &[Value]) -> Option<String>) {
    let (queries, cases) = cases();
    let mut wrong = Vec::new();
    for case in &cases {
        let folder = tempfile::tempdir().unwrap();
        let profile = folder.path().canonicalize().unwrap();
        lay(&profile, case);
        let root = case["root"].as_str().unwrap();
        if let Some(difference) = answer(&profile, root, case, &queries) {
            wrong.push(format!("{}: {difference}", case["name"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_same_children_are_at_work_as_upstream_finds() {
    each_case(|profile, root, case, _| {
        let children = detached_children(profile, root);
        let children: Vec<Value> = children
            .into_iter()
            .map(|child| {
                json!({
                    "nativeTaskId": child.task,
                    "childSessionId": child.session,
                    "title": child.title,
                    "prompt": child.prompt,
                    "parked": child.parked,
                })
            })
            .collect();
        let children = Value::Array(children);
        (children != case["children"])
            .then(|| format!("{children} instead of {}", case["children"]))
    });
}

#[test]
fn the_same_is_said_of_the_launching_calls() {
    each_case(|profile, root, case, queries| {
        let differing = queries.iter().enumerate().filter_map(|(index, asked)| {
            let said = children_at_work(profile, &query(asked, root));
            let said = json!([said.at_work, said.parked, said.ended, said.workers]);
            let expected = &case["asked"][index];
            (said != *expected).then(|| format!("asked {asked}: {said} instead of {expected}"))
        });
        let differing: Vec<String> = differing.collect();
        (!differing.is_empty()).then(|| differing.join("; "))
    });
}

#[test]
fn a_reply_is_due_when_upstream_finds_one() {
    each_case(|profile, root, case, _| {
        let due = pending_reply(profile, root);
        (due != case["reply"]).then(|| format!("{due} instead of {}", case["reply"]))
    });
}

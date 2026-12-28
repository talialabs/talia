use serde::Deserialize;
use serde_json::{Value, json};

use super::*;
use crate::threads::{Launch, Refs};

fn recorded() -> Value {
    serde_json::from_str(include_str!("../../tests/upstream/expected/starts.json")).unwrap()
}

fn cases<T: for<'a> Deserialize<'a>>(name: &str) -> Vec<T> {
    serde_json::from_value(recorded()[name].clone()).unwrap()
}

fn read_ref(value: &Value) -> Ref {
    let mut refs = Refs::read(&json!({"refs": [value]})).refs;
    refs.remove(0)
}

#[test]
fn picking_a_ref_leads_where_the_web_app_leads() {
    for case in cases::<Value>("targets") {
        let picked = read_ref(&case["picked"]);
        let found = selection_target(
            case["project"].as_str().unwrap(),
            case["root"].as_str(),
            case["worktree"].as_str(),
            &picked,
        );
        let expected = Target {
            cwd: case["checkoutCwd"].as_str().unwrap().to_owned(),
            worktree: case["nextWorktreePath"].as_str().map(str::to_owned),
            reuse: case["reuseExistingWorktree"].as_bool().unwrap(),
            stays: case["staysInActiveCheckout"].as_bool().unwrap(),
        };
        assert_eq!(found, expected, "{case}");
    }
}

#[test]
fn the_mode_after_a_branch_is_the_web_apps() {
    let words = |mode: Mode| match mode {
        Mode::Checkout => "local",
        Mode::Worktree => "worktree",
    };
    for case in cases::<Value>("modes") {
        let effective = match case["effective"].as_str() {
            Some("worktree") => Mode::Worktree,
            _ => Mode::Checkout,
        };
        let found = mode_after(case["next"].as_str(), case["current"].as_str(), effective);
        assert_eq!(words(found), case["mode"].as_str().unwrap(), "{case}");
    }
}

#[test]
fn the_previous_worktree_is_the_web_apps() {
    for case in cases::<Value>("previous") {
        let threads: Vec<ThreadRow> = { case["threads"].as_array().unwrap().iter() }
            .enumerate()
            .filter(|(_, thread)| thread["archivedAt"].is_null())
            .map(|(number, thread)| {
                let id = format!("t{number}");
                let state = crate::shell::ThreadState::Idle;
                let mut row = ThreadRow::sample(&id, "A thread", "beacon", state, 0);
                row.project_id = "p".into();
                row.worktree = thread["worktreePath"].is_string();
                row.cwd = thread["worktreePath"].as_str().unwrap_or("/code").into();
                row.branch = thread["branch"].as_str().map(str::to_owned);
                row.marks.updated = thread["updatedAt"].as_str().unwrap().into();
                row
            })
            .collect();
        let found = previous_worktree(threads.iter(), "p", case["current"].as_str());
        let expected = &case["found"];
        let expected = expected.is_object().then(|| Previous {
            path: expected["worktreePath"].as_str().unwrap().into(),
            branch: expected["branch"].as_str().map(str::to_owned),
            updated: millis(expected["updatedAt"].as_str().unwrap()).unwrap(),
        });
        assert_eq!(found, expected, "{case}");
    }
}

#[test]
fn names_are_made_as_the_web_app_makes_them() {
    for case in cases::<Value>("names") {
        let typed = case["typed"].as_str().unwrap();
        assert_eq!(
            new_ref_name(typed),
            case["name"].as_str().unwrap(),
            "{case}"
        );
    }
    for case in cases::<Value>("locals") {
        let found = local_name(case["name"].as_str().unwrap(), case["remote"].as_str());
        assert_eq!(found, case["local"].as_str().unwrap(), "{case}");
    }
    for case in cases::<Value>("defaults") {
        let refs = Refs::read(&json!({"refs": case["refs"]}));
        let base = refs.default_base().map(|one| one.name.as_str());
        assert_eq!(base, case["base"].as_str(), "{case}");
    }
    let order = Refs::read(&json!({"refs": recorded()["order"]}));
    let names: Vec<&str> = { grouped(&order.refs).into_iter() }
        .flat_map(|(_, refs)| refs)
        .map(|one| one.name.as_str())
        .collect();
    assert_eq!(json!(names), recorded()["ordered"]);
}

/// The strategy of the launch, from the choices of a new thread.
#[test]
fn a_launch_works_in_the_folder_the_web_apps_would() {
    for case in cases::<Value>("launches") {
        let branch = case["branch"].as_str().map(str::to_owned);
        let workspace = strategy(
            case["envMode"] == "worktree",
            case["worktreePath"].as_str(),
            branch.as_deref(),
            case["isGitRepo"] == true,
            case["startFromOrigin"] == true,
        );
        let found = workspace.map(|workspace| {
            let launch = Launch {
                thread: "t".into(),
                message: "m".into(),
                project: "p".into(),
                text: "Light the lamp".into(),
                model: Default::default(),
                access: "full-access".into(),
                workspace,
                pictures: Vec::new(),
                files: Vec::new(),
                context: None,
                group: None,
                reuse: false,
            };
            launch.payload("c", "Light the lamp", json!([]))["workspaceStrategy"].clone()
        });
        let expected = case["strategy"]
            .is_object()
            .then(|| case["strategy"].clone());
        assert_eq!(found, expected, "{case}");
    }
}

#[test]
fn a_list_is_asked_for_a_page_of_one_name() {
    assert_eq!(
        list_refs("/code", "", None),
        json!({"cwd": "/code", "limit": 100})
    );
    assert_eq!(
        list_refs("/code", " new lamp ", Some(100)),
        json!({"cwd": "/code", "query": "new-lamp", "cursor": 100, "limit": 100})
    );
}

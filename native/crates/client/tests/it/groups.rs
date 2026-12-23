//! The projects of two servers grouped by repository, against what the web app's code answers
//! (`tests/upstream/groups.mjs`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::shell::groups::{Member, Rules, groups};
use talia_native_client::wire::Project;

fn named(member: Member<'_>) -> String {
    format!("{} {}", member.server, member.project.id)
}

#[test]
fn the_projects_of_two_servers_are_grouped_as_the_web_app_groups_them() {
    let answers: Value = serde_json::from_str(include_str!("../upstream/expected/groups.json"))
        .expect("the answers");
    for case in answers.as_array().expect("cases") {
        let name = case["name"].as_str().expect("a name");
        let preferred = case["preferred"].as_str().expect("a server");
        let servers: Vec<(&str, Vec<Arc<Project>>)> = case["servers"]
            .as_object()
            .expect("servers")
            .iter()
            .map(|(server, projects)| {
                let projects: Vec<Project> =
                    serde_json::from_value(projects.clone()).expect("projects");
                (
                    server.as_str(),
                    projects.into_iter().map(Arc::new).collect(),
                )
            })
            .collect();
        let lists = servers.iter().map(|(server, list)| (*server, &list[..]));
        let settings = &case["settings"];
        let rules = Rules::read(
            &settings["sidebarProjectGroupingMode"],
            &settings["sidebarProjectGroupingOverrides"],
        );
        let found: Vec<Value> = groups(lists, preferred, &rules)
            .iter()
            .map(|group| {
                let mut members: Vec<Value> = group
                    .members
                    .iter()
                    .map(|one| json!({"project": named(*one), "title": group.title_of(*one)}))
                    .collect();
                members.sort_by_key(|one| one["project"].to_string());
                json!({
                    "label": group.label,
                    "representative": named(group.representative),
                    "members": members,
                })
            })
            .collect();
        let mut expected = case["expected"].as_array().expect("groups").clone();
        for group in &mut expected {
            let members = group["members"].as_array_mut().expect("members");
            members.sort_by_key(|one| one["project"].to_string());
        }
        assert_eq!(
            found, expected,
            "{name}, seen from {preferred}, by {settings}"
        );
    }
}

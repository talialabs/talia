//! The list by project folders, against what the web app's own code makes of the same projects and
//! threads (`tests/upstream/folders.mjs`).

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::folders::{
    Dot, Entry, Kept, Look, Order, newest_first, pinned_first, ranked, sections,
};
use talia_native_client::shell::groups::{Group, Member, Rules, grouped};
use talia_native_client::shell::{Section, ThreadRow, unshelved};
use talia_native_client::wire::Project;

use crate::merged::view;

fn list<T>(value: &Value, read: impl Fn(&Value) -> T) -> Vec<T> {
    value.as_array().expect("a list").iter().map(read).collect()
}

fn number(value: &Value) -> usize {
    usize::try_from(value.as_u64().expect("a number")).expect("a small number")
}

type Projects = Vec<(String, Arc<Project>)>;
type Threads = Vec<(String, Arc<ThreadRow>)>;

/// The groups in the order the setting says.
fn groups<'a>(
    case: &Value,
    projects: &'a Projects,
    threads: &'a Threads,
    kept: &Kept,
) -> Vec<Group<'a>> {
    let order = Order::of(case["order"].as_str().expect("an order"));
    let mut members: Vec<Member> = projects
        .iter()
        .map(|(server, project)| Member { server, project })
        .collect();
    if order == Order::Manual {
        members = kept.ordered(members);
    }
    let preferred = case["preferred"].as_str().expect("a server");
    let scratch = |one: Member| one.project.workspace_root.ends_with("/shed");
    let groups = grouped(members, preferred, &Rules::default(), scratch);
    let threads = threads.iter().map(|(server, row)| (&**server, &**row));
    ranked(groups, threads, order)
}

#[test]
fn the_folders_are_the_web_apps() {
    let answers: Value = serde_json::from_str(include_str!("../upstream/expected/folders.json"))
        .expect("the answers");
    let now = answers["now"].as_str().expect("a time");
    for case in answers["cases"].as_array().expect("cases") {
        let seed = &case["seed"];
        let mut projects: Projects = Vec::new();
        for (server, list) in case["projects"].as_object().expect("projects") {
            let list: Vec<Project> = serde_json::from_value(list.clone()).expect("projects");
            projects.extend(list.into_iter().map(|one| (server.clone(), Arc::new(one))));
        }
        let mut threads: Threads = Vec::new();
        for (server, list) in case["threads"].as_object().expect("threads") {
            let whole = self::list(list, |one| {
                let mut whole = answers["thread"].as_object().expect("a thread").clone();
                whole.extend(one.as_object().expect("a thread").clone());
                Value::Object(whole)
            });
            let rows = view(&json!(whole), now).threads;
            threads.extend(rows.iter().map(|row| (server.clone(), unshelved(row))));
        }
        let mut kept: Kept =
            serde_json::from_value(json!({"order": case["left"]})).expect("what was kept");

        for step in list(&case["moves"], |step| (number(&step[0]), number(&step[1]))) {
            let all = groups(case, &projects, &threads, &kept);
            let folders = pinned_first(groups(case, &projects, &threads, &kept));
            if let (Some(from), Some(to)) = (folders.get(step.0), folders.get(step.1)) {
                kept.reorder(&all, from.key(), to.key());
            }
        }
        let folders = pinned_first(groups(case, &projects, &threads, &kept));
        for at in list(&case["turned"], number) {
            if let Some(folder) = folders.get(at) {
                kept.toggle(folder);
            }
        }
        let expected = &case["expected"];
        let written = serde_json::to_value(&kept).expect("what is kept");
        assert_eq!(written["order"], expected["order"], "{seed}");
        let found: Vec<Value> = folders
            .iter()
            .map(|one| {
                let stands = one.representative;
                json!({
                    "label": one.label,
                    "stands": format!("{} {}", stands.server, stands.project.id),
                    "pinned": one.pinned(),
                    "archived": one.archived(),
                })
            })
            .collect();
        assert_eq!(json!(found), expected["groups"], "{seed}");

        let mut entries: Vec<Entry> = threads
            .iter()
            .filter(|(_, row)| row.section == Section::Active && !row.pinned)
            .map(|(server, row)| Entry {
                server,
                row,
                link: None,
            })
            .collect();
        newest_first(&mut entries);
        let name = |at: usize| format!("{}:{}", entries[at].server, entries[at].row.id);
        let selected = (0..entries.len()).find(|&at| case["selected"] == name(at));
        let all = list(&case["all"], number);
        let look = |group: &Group| Look {
            open: kept.is_open(group),
            all: all
                .iter()
                .any(|&at| folders.get(at).is_some_and(|one| one.key() == group.key())),
            keep_empty: group.pinned() && !group.archived(),
        };
        let found: Vec<Value> = sections(&folders, &entries, look, selected)
            .into_iter()
            .map(|one| {
                json!({
                    "group": one.group,
                    "open": one.open,
                    "rows": one.rows.iter().map(|&at| name(at)).collect::<Vec<_>>(),
                    "hidden": one.hidden,
                    "dot": one.dot.map(|dot| match dot {
                        Dot::Attention => "attention",
                        Dot::Failed => "failed",
                        Dot::Working => "working",
                        Dot::Unread => "unread",
                    }),
                    "less": one.can_show_less,
                })
            })
            .collect();
        assert_eq!(json!(found), expected["folders"], "{seed}");
    }
}

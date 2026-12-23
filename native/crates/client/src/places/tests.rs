//! Against what the web app's code answered for the same input (`tests/upstream/places.mjs`).

use serde_json::{Value, json};

use super::*;

fn expected() -> Value {
    let text = include_str!("../../tests/upstream/expected/places.json");
    serde_json::from_str(text).expect("the recorded answers")
}

fn words(value: &Value) -> Vec<String> {
    let list = value.as_array().expect("a list");
    list.iter()
        .filter_map(|one| one.as_str().map(str::to_owned))
        .collect()
}

#[test]
fn the_caret_finds_the_same_triggers() {
    let mut wrong = Vec::new();
    for case in expected()["triggers"].as_array().expect("cases") {
        let text = case["text"].as_str().expect("a text");
        let cursor = case["cursor"].as_u64().expect("a caret");
        let found = detect(text, usize::try_from(cursor).expect("small")).map(|found| {
            let kind = match found.kind {
                Kind::Path => "path",
                Kind::Slash => "slash-command",
                Kind::Skill => "skill",
            };
            json!({"kind": kind, "query": found.query, "start": found.start, "end": found.end})
        });
        let found = found.unwrap_or(Value::Null);
        if found != case["found"] {
            wrong.push(format!(
                "{text:?} at {cursor}: {found} != {}",
                case["found"]
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_path_is_written_as_the_same_link() {
    let mut wrong = Vec::new();
    for case in expected()["links"].as_array().expect("cases") {
        let path = case["path"].as_str().expect("a path");
        let link = link::file_link(path);
        if case["link"] != link.as_str() {
            wrong.push(format!("{path:?}: {link} != {}", case["link"]));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn skills_rank_in_the_same_order() {
    let expected = expected();
    let skills = abilities(&expected).skills;
    for case in expected["skillSearch"].as_array().expect("cases") {
        let query = case["query"].as_str().expect("a query");
        let names: Vec<String> = ranked_skills(&skills, query)
            .iter()
            .map(|skill| skill.name.clone())
            .collect();
        assert_eq!(names, words(&case["names"]), "{query:?}");
    }
}

#[test]
fn commands_rank_in_the_same_order() {
    let expected = expected();
    let skills = abilities(&expected).skills;
    let commands: Vec<(Command, String)> = expected["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .filter(|one| one["type"] == "provider-slash-command")
        .map(|one| {
            let command = Command {
                name: one["command"]["name"].as_str().expect("a name").to_owned(),
                ..Command::default()
            };
            let said = one["description"].as_str().expect("words").to_owned();
            (command, said)
        })
        .collect();
    for case in expected["slashSearch"].as_array().expect("cases") {
        let query = case["query"].as_str().expect("a query");
        let mut all = vec![search::Entry::Own {
            name: "model",
            description: "Switch response model for this thread",
        }];
        let commands = commands.iter();
        all.extend(commands.map(|(one, said)| search::Entry::Command(one, said.clone())));
        let offered = skills.iter().take(3);
        all.extend(offered.map(|skill| {
            search::Entry::Skill(skill, skill.description.clone().unwrap_or_default())
        }));
        let names: Vec<String> = search::entries(all, query)
            .iter()
            .map(|entry| match entry {
                search::Entry::Own { name, .. } => (*name).to_owned(),
                search::Entry::Command(command, _) => command.name.clone(),
                search::Entry::Skill(skill, _) => format!("${}", skill.name),
            })
            .collect();
        assert_eq!(names, words(&case["names"]), "{query:?}");
    }
}

fn offer<'a>(abilities: &'a Abilities, found: &'a [Found], at_start: bool) -> Offer<'a> {
    Offer {
        abilities,
        driver: "claudeAgent",
        provider: "Claude",
        at_start,
        compact: false,
        skills_in_slash: true,
        hide_clear: true,
        fork: false,
        projects: &[],
        found,
        threads: &[],
        machines: &[],
    }
}

fn labels(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|row| format!("{}:{}{}", row.group, row.prefix, row.label))
        .collect()
}

#[test]
fn the_slash_list_keeps_what_works_where_the_caret_is() {
    let abilities = abilities(&json!({
        "slashCommands": [
            {"name": "clear"}, {"name": "compact"}, {"name": "fork"}, {"name": "review"},
            {"name": "init", "description": "Write CLAUDE.md"},
        ],
        "skills": [
            {"name": "review", "enabled": true, "path": "/x"},
            {"name": "ship", "enabled": true, "path": "/y", "description": "Ship it"},
        ],
    }));
    let trigger = detect("/", 1).expect("a command");
    let first = rows(&trigger, &offer(&abilities, &[], true));
    // A command that is also a skill is the skill; `/clear` and `/fork` are the web app's own.
    assert_eq!(
        labels(&first),
        [
            "talia:/model",
            "Claude:/init",
            "Skills:/skill:review",
            "Skills:/skill:ship"
        ]
    );
    let inside = rows(&trigger, &offer(&abilities, &[], false));
    assert_eq!(
        labels(&inside),
        ["talia:/model", "Skills:/skill:review", "Skills:/skill:ship"]
    );
}

#[test]
fn choosing_a_row_writes_what_is_sent() {
    let found = [
        Found {
            path: "src".to_owned(),
            folder: true,
        },
        Found {
            path: "src/main.rs".to_owned(),
            folder: false,
        },
    ];
    let none = Abilities::default();
    let text = "read @ma please";
    let trigger = detect(text, 8).expect("a mention");
    let rows = rows(&trigger, &offer(&none, &found, false));
    assert_eq!(rows[0].description, "");
    assert_eq!(rows[1].label, "main.rs");
    assert_eq!(rows[1].description, "src");
    assert_eq!(
        apply(text, &trigger, &rows[1].pick),
        ("read [main.rs](src/main.rs) please".to_owned(), 28)
    );
    assert_eq!(
        apply(text, &trigger, &rows[0].pick).0,
        "read [src](./src) please"
    );
    let typed = "/co";
    let trigger = detect(typed, 3).expect("a command");
    assert_eq!(
        apply(typed, &trigger, &Pick::Command("cost".to_owned())).0,
        "/cost "
    );
    assert_eq!(apply(typed, &trigger, &Pick::Model).0, "");
}

#[test]
fn a_provider_is_read_with_its_folders() {
    let answer = json!({"providers": [{
        "instanceId": "claudeAgent", "driver": "claudeAgent",
        "slashCommands": [{"name": "init"}], "skills": [],
        "workspaceSnapshots": [{"cwd": "/repo", "slashCommands": [], "skills": [
            {"name": "local", "path": "/repo/s", "enabled": true, "scope": "project"}]}],
    }]});
    let provided = scanned(&answer, "claudeAgent").expect("the provider");
    let (there, scanned_folder) = provided.in_folder("/repo");
    assert!(scanned_folder);
    assert_eq!(there.skills[0].source("Claude"), "Project");
    let (elsewhere, scanned_folder) = provided.in_folder("/other");
    assert!(!scanned_folder);
    assert_eq!(elsewhere.commands[0].name, "init");
}

#[test]
fn fork_is_offered_only_where_the_last_answer_can_be_forked_from() {
    let abilities = abilities(&json!({"slashCommands": [{"name": "fork"}]}));
    let slash = |text: &str| trigger::detect(text, text.len()).expect("a trigger");
    let mut offered = offer(&abilities, &[], true);
    assert_eq!(
        labels(&rows(&slash("/fork"), &offered)),
        Vec::<String>::new()
    );
    offered.fork = true;
    let found = rows(&slash("/fork"), &offered);
    assert_eq!(labels(&found), ["talia:/fork"]);
    assert_eq!(found[0].pick, Pick::Fork);
    assert_eq!(
        apply("/fork", &slash("/fork"), &Pick::Fork),
        (String::new(), 0)
    );
    // A command works only at the start of the message.
    offered.at_start = false;
    assert_eq!(
        labels(&rows(&slash("/fork"), &offered)),
        Vec::<String>::new()
    );
}

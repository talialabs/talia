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
                Kind::Pull => "pull-request",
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
        at_start,
        compact: false,
        skills_in_slash: true,
        hide_clear: true,
        secret: false,
        fork: false,
        limits: false,
        clear: false,
        models: &[],
        side: None,
        projects: &[],
        found,
        threads: &[],
        machines: &[],
        pulls: &[],
        repository: "",
    }
}

fn labels(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|row| format!("{}{}", row.prefix, row.label))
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
        ["/model", "/init", "/skill:review", "/skill:ship"]
    );
    let inside = rows(&trigger, &offer(&abilities, &[], false));
    assert_eq!(labels(&inside), ["/model", "/skill:review", "/skill:ship"]);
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
    let there = scanned(&answer, "claudeAgent", "/repo").expect("the folder");
    assert_eq!(there.skills[0].name, "local");
    // One that was not looked into has what the configuration says of the provider.
    assert_eq!(scanned(&answer, "claudeAgent", "/other"), None);
    assert_eq!(scanned(&answer, "codex", "/repo"), None);
    let provided = provided(&answer["providers"][0]);
    let (there, scanned_folder) = provided.in_folder("/repo");
    assert!(scanned_folder);
    assert_eq!(there.skills[0].source(), "Project");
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
    assert_eq!(labels(&found), ["/fork"]);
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

#[test]
fn the_limits_stand_among_the_providers_commands_where_it_says_any() {
    let abilities =
        abilities(&json!({"slashCommands": [{"name": "usage-limits"}, {"name": "init"}]}));
    let slash = |text: &str| trigger::detect(text, text.len()).expect("a trigger");
    let mut offered = offer(&abilities, &[], true);
    offered.limits = true;
    let found = rows(&slash("/"), &offered);
    assert_eq!(labels(&found), ["/model", "/init", "/usage-limits"]);
    assert_eq!(found[2].pick, Pick::Limits);
    assert_eq!(found[2].description, "Show this provider's usage limits");
    assert_eq!(
        apply("/usage", &slash("/usage"), &Pick::Limits),
        (String::new(), 0)
    );
}

fn pull_expected() -> Value {
    let text = include_str!("../../tests/upstream/expected/pull-mentions.json");
    serde_json::from_str(text).expect("the answers of the web app")
}

fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("as the server sends it")
}

#[test]
fn a_reference_lists_the_pull_requests_the_web_app_does() {
    use crate::pull_list::{Entry, Listing, Provider};

    let expected = pull_expected();
    let entries: Vec<Entry> = read(&expected["entries"]);
    let links: Vec<crate::thread_pulls::Link> = read(&expected["links"]);
    let exact: Entry = read(&expected["exact"]);
    let linked = pulls::linked(&links, "p1");
    let mut wrong = Vec::new();
    for case in expected["cases"].as_array().expect("cases") {
        let query = case["query"].as_str().expect("words");
        let listing = Listing {
            entries: entries.clone(),
            providers: vec![Provider {
                host: "github.com".to_owned(),
                searches_on_host: case["searchesOnHost"] == json!(true),
                ..Provider::default()
            }],
            ..Listing::default()
        };
        let of = pulls::Of {
            project: "p1",
            repository: "harbour/lighthouse",
            query,
        };
        let exact = (query == "9000").then_some(&exact);
        let found = pulls::matching(Some(&listing), exact, &linked, of);
        let keys: Vec<String> = found
            .iter()
            .map(|one| {
                let repository = one.repository.trim().to_lowercase();
                format!("{}/{repository}#{}", one.host, one.number)
            })
            .collect();
        if keys != words(&case["keys"]) {
            wrong.push(format!("{case}\n  {keys:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_referenced_pull_request_is_the_web_apps_chip() {
    for case in pull_expected()["chips"].as_array().expect("cases") {
        let (link, record) = pulls::chip(&read(&case["entry"]));
        assert_eq!(link, case["link"].as_str().expect("a link"));
        for (key, value) in case["record"].as_object().expect("a record") {
            assert_eq!(&record[key], value, "{key} of {link}");
        }
        assert_eq!(record["kind"], "review-comment");
    }
}

/// The server counts a query in UTF-16 units and refuses one over 256, pictures' names too.
#[test]
fn a_query_is_cut_as_the_server_counts_it() {
    let long = "\u{1F600}".repeat(200);
    let units = |payload: &Value| payload["query"].as_str().map(|q| q.encode_utf16().count());
    assert_eq!(units(&search("/srv", &long).1), Some(256));
    let call = crate::project_setup::image_search("/srv", &long);
    assert_eq!(units(&call.payload), Some(256));
}

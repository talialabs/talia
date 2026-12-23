//! Skills, compared with `tests/fixtures/skills.json`.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};
use talia_claude::settings::{Instance, Places, parse_instance, set};
use talia_claude::skills::{Scope, Skill, Skills, has_mention, plan};
use talia_claude_cli::Env;

fn fixture() -> Value {
    serde_json::from_str(include_str!("../fixtures/skills.json")).unwrap()
}

fn scan(case: &Value, dir: &Path) -> Value {
    let root = dir.to_str().unwrap();
    let here = |value: &Value| value.as_str().unwrap_or("").replace("<dir>", root);
    for name in ["home", "work", "managed"] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
    }
    for (name, content) in case["files"].as_object().into_iter().flatten() {
        let file = dir.join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        if content.is_string() {
            std::fs::write(file, here(content)).unwrap();
        } else {
            std::os::unix::fs::symlink(here(&content["link"]), file).unwrap();
        }
    }
    let config = json!({"config": {
        "homePath": here(&case["homePath"]), "launchArgs": here(&case["launchArgs"]),
    }});
    let (settings, _) = parse_instance(&config).unwrap();
    let mut env = Env::new();
    for (name, value) in case["env"].as_object().into_iter().flatten() {
        set(&mut env, name, here(value));
    }
    let places = Places {
        home: dir.join("home"),
        managed: dir.join("managed"),
    };
    let instance = Instance::new(settings, &[], &env, places);
    let cwd = dir.join(case["cwd"].as_str().unwrap_or("work"));
    let cwd = cwd
        .to_str()
        .filter(|_| case.get("cwd") != Some(&Value::Null));
    let found = json!(instance.skills(cwd)).to_string();
    serde_json::from_str(&found.replace(root, "<dir>")).unwrap()
}

#[test]
fn the_skills_of_a_folder_are_those_upstream_finds() {
    let mut wrong = String::new();
    for case in fixture()["scan"].as_array().unwrap() {
        // It has both a `b` and a `B`, which are one folder on a Mac's disk.
        if cfg!(target_os = "macos") && case["name"] == "what is not a skill" {
            continue;
        }
        let temp = tempfile::tempdir().unwrap();
        let ours = scan(case, &temp.path().canonicalize().unwrap());
        let (ours, theirs) = (ours.as_array().unwrap(), case["skills"].as_array().unwrap());
        for skill in ours.iter().filter(|it| !theirs.contains(it)) {
            wrong += &format!("{}: ours {skill}\n", case["name"]);
        }
        for skill in theirs.iter().filter(|it| !ours.contains(it)) {
            wrong += &format!("{}: upstream {skill}\n", case["name"]);
        }
        if wrong.is_empty() {
            assert_eq!(ours, theirs, "the order of {}", case["name"]);
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

#[test]
fn a_message_that_names_skills_becomes_what_upstream_makes_of_it() {
    let fixture = fixture();
    let skills: Skills = { fixture["skills"].as_object().unwrap().iter() }
        .map(|(name, skill)| {
            let skill = Skill {
                name: name.clone(),
                path: skill["path"].as_str().unwrap().to_owned(),
                enabled: true,
                scope: Scope::User,
                description: None,
                user_invocation_only: skill["userInvocationOnly"] == true,
                user_invocable: true,
            };
            (name.clone(), skill)
        })
        .collect::<HashMap<_, _>>();
    let mut wrong = String::new();
    for case in fixture["messages"].as_array().unwrap() {
        let text = case["text"].as_str().unwrap();
        let byte = |unit: usize| {
            let mut units = 0;
            let mut starts = text.char_indices().map(|(at, character)| {
                let start = units;
                units += character.len_utf16();
                (start, at)
            });
            let found = starts.find(|(start, _)| *start >= unit);
            found.map_or(text.len(), |(_, at)| at)
        };
        let plans = [0, 8].map(|from| match plan(text, &skills, byte(from)) {
            None => Value::Null,
            Some(plan) => match plan.leading {
                Some(leading) => json!({"leadingText": leading, "commandText": plan.command}),
                None => json!({"commandText": plan.command}),
            },
        });
        if json!(has_mention(text)) != case["mention"] || json!(plans) != case["plans"] {
            let ours = json!([has_mention(text), plans]);
            wrong += &format!("{text:?}\n  ours     {ours}\n");
            wrong += &format!("  upstream [{},{}]\n", case["mention"], case["plans"]);
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

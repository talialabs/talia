//! The skills of a folder, through the driver: those upstream finds in the same
//! made-up folders and offers (`tests/oracle/skills.mjs`).

use serde_json::{Value, json};

use crate::usage::World;

/// A long file is written down as how often a letter repeats.
fn text(file: &Value, root: &str) -> String {
    let Some(long) = file.as_object() else {
        return file.as_str().unwrap().replace("{root}", root);
    };
    let part = |name: &str| long[name].as_str().unwrap().replace("{root}", root);
    let times = usize::try_from(long["times"].as_u64().unwrap()).unwrap();
    part("before") + &part("letter").repeat(times) + &part("after")
}

#[tokio::test]
async fn a_folder_offers_the_skills_upstream_finds_there() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/skills.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let world = World::new(
            &json!({
                "method": "oauth-personal",
                "env": {"HOME": "{root}/home"},
                "files": {},
                "agy": {"version": case["version"]},
            }),
            false,
        );
        let root = world.path("").display().to_string();
        let root = root.trim_end_matches('/');
        let profile = world.profile().display().to_string();
        // The case's `profile` is the instance's own.
        let place = |relative: &str| match relative.strip_prefix("profile/") {
            Some(rest) => world.profile().join(rest),
            None => world.path(relative),
        };
        for (relative, file) in case["files"].as_object().unwrap() {
            let path = place(relative);
            if file.is_null() {
                std::fs::create_dir_all(path).unwrap();
                continue;
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text(file, root)).unwrap();
        }
        for (relative, target) in case["links"].as_object().unwrap() {
            let path = place(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let target = target.as_str().unwrap().replace("{root}", root);
            std::os::unix::fs::symlink(target, path).unwrap();
        }
        std::fs::create_dir_all(world.path("checkout")).unwrap();
        // The check learns the version.
        world.check().await;
        let commands: Vec<Value> = case["commands"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| json!({"name": name}))
            .collect();
        let cwd = world.path("checkout").display().to_string();
        let machine = json!({"slashCommands": commands});
        let found = world.status().folder(&cwd, &machine).await;
        let found = found.map(|found| {
            assert_eq!(found.slash_commands, json!(commands), "{name}");
            let written = talia_json::stringify(&found.skills);
            let written = written
                .replace(&profile, "{root}/profile")
                .replace(root, "{root}");
            serde_json::from_str::<Value>(&written).unwrap()
        });
        assert_eq!(found.unwrap_or(Value::Null), case["expected"], "{name}");
    }
}

use std::collections::BTreeMap;

use super::*;
use crate::settings::{Places, parse_instance};

fn renamed(rule: &str) -> Vec<String> {
    renamed_rules(rule)
}

#[test]
fn a_rule_says_the_same_of_the_new_names() {
    for (old, new) in [
        ("mcp__t3-code", "mcp__talia"),
        ("mcp__t3-code__*", "mcp__talia__*"),
        ("mcp__t3-code__t3_thread_send", "mcp__talia__thread_send"),
        ("mcp__t3-code__t3_queue", "mcp__talia__thread_queue"),
        ("mcp__t3-code__preview_open", "mcp__talia__preview_open"),
        (
            "mcp__t3-code__preview_open(url:*)",
            "mcp__talia__preview_open(url:*)",
        ),
        ("mcp__t3*", "mcp__talia__*"),
        ("mcp__*code__*", "mcp__talia__*"),
        ("mcp__*__t3_thread_send", "mcp__talia__thread_send"),
    ] {
        assert_eq!(renamed(old), [new], "{old}");
    }
    // These cover the new names already, or are about something else.
    for other in [
        "mcp__*",
        "*",
        "Bash(git *)",
        "mcp__t3-codex__a",
        "mcp__notes__t3_a",
    ] {
        assert!(renamed(other).is_empty(), "{other}");
    }
}

#[test]
fn a_pattern_goes_over_to_exactly_the_tools_it_was_for() {
    let new = renamed("mcp__t3-code__t3_thread_*");
    assert!(new.contains(&"mcp__talia__thread_send".to_owned()));
    // Upstream's `t3_queue` was not among them, `thread_queue` is not now.
    assert!(!new.contains(&"mcp__talia__thread_queue".to_owned()));
    let new = renamed("mcp__t3-code__preview_*");
    assert!(new.contains(&"mcp__talia__preview_open".to_owned()));
    assert!(!new.contains(&"mcp__talia__preview_list".to_owned()));
}

#[test]
fn a_list_of_rules_is_split_outside_of_brackets() {
    let rules = split_rules("Bash(git log, git *),mcp__a__b  Edit");
    assert_eq!(rules, ["Bash(git log, git *)", "mcp__a__b", "Edit"]);
}

struct World {
    folder: tempfile::TempDir,
    instance: Instance,
}

impl World {
    fn new(launch_args: &str) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let home = folder.path().join("home");
        let config = json!({ "config": { "launchArgs": launch_args } });
        let (settings, _) = parse_instance(&config).unwrap();
        let places = Places {
            home,
            managed: folder.path().join("managed"),
        };
        let instance = Instance::new(settings, &[], &BTreeMap::new(), places);
        Self { folder, instance }
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.folder.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self) -> (Carried, Told) {
        let cwd = self.folder.path().join("project").display().to_string();
        read(&self.instance, Some(&cwd), None)
    }

    fn settings(&self) -> Value {
        let mut settings = Map::new();
        self.read().0.into_settings(&mut settings);
        Value::Object(settings)
    }
}

#[test]
fn rules_of_every_place_reach_the_cli() {
    let world = World::new("--disallowedTools 'mcp__t3-code__t3_project_delete Bash(rm *)'");
    world.write(
        "home/.claude/settings.json",
        r#"{"permissions":{"allow":["mcp__t3-code__t3_thread_read","Edit"],"ask":["mcp__t3-code__t3_thread_send"]}}"#,
    );
    world.write(
        "project/.claude/settings.json",
        r#"{"permissions":{"deny":["mcp__t3-code__preview_evaluate"]}}"#,
    );
    world.write(
        "project/.claude/settings.local.json",
        r#"{"permissions":{"deny":["mcp__t3-code__t3_queue"]}}"#,
    );
    world.write(
        "managed/managed-settings.d/a.json",
        r#"{"permissions":{"deny":["mcp__t3-code__device_open"]}}"#,
    );
    assert_eq!(
        world.settings(),
        json!({
            "deniedMcpServers": [{ "serverName": "t3-code" }],
            "permissions": {
                "allow": ["mcp__talia__thread_read"],
                "ask": ["mcp__talia__thread_send"],
                "deny": [
                    "mcp__talia__device_open",
                    "mcp__talia__preview_evaluate",
                    "mcp__talia__project_delete",
                    "mcp__talia__thread_queue",
                ],
            },
        })
    );
    assert_eq!(world.read().1, Told::default());
}

#[test]
fn what_the_launch_arguments_set_stays_beside_them() {
    let world = World::new("");
    world.write(
        "home/.claude/settings.json",
        r#"{"permissions":{"deny":["mcp__t3-code"]},"deniedMcpServers":[{"serverName":"t3-code"}]}"#,
    );
    let mut settings = Map::new();
    settings.insert(
        "deniedMcpServers".into(),
        json!([{ "serverName": "notes" }]),
    );
    settings.insert(
        "permissions".into(),
        json!({ "deny": ["Edit"], "defaultMode": "plan" }),
    );
    world.read().0.into_settings(&mut settings);
    assert_eq!(
        Value::Object(settings),
        json!({
            "deniedMcpServers": [
                { "serverName": "notes" },
                { "serverName": "t3-code" },
                { "serverName": "talia" },
            ],
            "permissions": { "deny": ["Edit", "mcp__talia"], "defaultMode": "plan" },
        })
    );
}

#[test]
fn settings_that_cannot_be_read_are_said() {
    let world = World::new("");
    world.write("home/.claude/settings.json", r#"{"permissions":{"deny":["#);
    let (_, told) = world.read();
    assert_eq!(told.warnings.len(), 1);
    assert!(told.warnings[0].contains("settings.json. If it forbids"));

    // Empty is not broken.
    world.write("home/.claude/settings.json", "\n");
    assert_eq!(world.read().1, Told::default());
}

#[test]
fn rules_only_an_administrator_may_change_are_said() {
    let world = World::new("");
    world.write(
        "managed/managed-settings.json",
        r#"{"allowManagedPermissionRulesOnly":true,"permissions":{"deny":["mcp__t3-code"]}}"#,
    );
    // The same rule of the person must not hide it.
    world.write(
        "home/.claude/settings.json",
        r#"{"permissions":{"deny":["mcp__t3-code"]}}"#,
    );
    let (_, told) = world.read();
    assert_eq!(told.warnings.len(), 1);
    assert!(told.warnings[0].starts_with("Your organization's settings"));
}

#[test]
fn hooks_and_agents_with_old_names_are_told_of_once() {
    let world = World::new("");
    world.write(
        "home/.claude/settings.json",
        r#"{"hooks":{"PreToolUse":[
            {"matcher":"Bash|mcp__t3-code__t3_thread_send","hooks":[{"type":"command","command":"a"}]},
            {"matcher":"mcp__.*","hooks":[]},
            {"matcher":"mcp__t3-code__.*|mcp__talia__.*","hooks":[]}
        ]}}"#,
    );
    world.write(
        "home/.claude/agents/deep/reader.md",
        "---\nname: reader\ndescription: uses t3_thread_read\ntools: Read, mcp__t3-code__t3_thread_read\n---\nmcp__t3-code__x",
    );
    world.write(
        "project/.claude/agents/careful.md",
        "---\nname: careful\ndisallowedTools:\n  - mcp__t3-code__preview_evaluate\n---\n",
    );
    let (_, mut told) = world.read();
    let text = told.text().unwrap();
    for line in [
        "settings.json, a PreToolUse hook: `Bash|mcp__t3-code__t3_thread_send` is now `Bash|mcp__talia__thread_send`",
        "reader.md, `tools` of the agent: `mcp__t3-code__t3_thread_read` is now `mcp__talia__thread_read`",
        "careful.md, `disallowedTools` of the agent: `mcp__t3-code__preview_evaluate` is now `mcp__talia__preview_evaluate`",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert_eq!(told.found.len(), 3);

    let memory = world.folder.path().join("told.json");
    told.remember(&memory);
    told.only_new(&memory);
    assert_eq!(told.text(), None);
}

#[test]
fn a_transcript_shows_whether_old_names_were_called() {
    let world = World::new("");
    let file = world.folder.path().join("a.jsonl");
    std::fs::write(&file, "{\"text\":\"mcp__t3-code__a\"}\n").unwrap();
    assert!(!were_called(&file).unwrap());
    std::fs::write(
        &file,
        "{}\n{\"content\":[{\"type\":\"tool_use\",\"name\":\"mcp__t3-code__t3_thread_read\"}]}",
    )
    .unwrap();
    assert!(were_called(&file).unwrap());
}

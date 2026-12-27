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
    assert!(text.contains("does not stop it now, until you write the new name there"));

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

/// The place, the old name and the new one of all that is found.
fn found(world: &World) -> Vec<(String, String, Option<String>)> {
    let found = world.read().1.found.into_iter();
    found.map(|it| (it.place, it.old, it.new)).collect()
}

#[test]
fn a_matcher_is_told_of_when_it_does_not_take_a_new_name() {
    let world = World::new("");
    let told = |matcher: &str| {
        let hooks = json!({ "hooks": { "PreToolUse": [{ "matcher": matcher, "hooks": [] }] } });
        world.write("home/.claude/settings.json", &hooks.to_string());
        found(&world).pop().map(|(_, _, new)| new)
    };
    let new = |name: &str| Some(Some(name.to_owned()));
    assert_eq!(told("mcp__t3-code__.*"), new("mcp__talia__.*"));
    assert_eq!(
        told("Bash|mcp__t3-code__t3_queue"),
        new("Bash|mcp__talia__thread_queue")
    );
    // These take tools by what the names have in common.
    assert_eq!(told("mcp__t3.*"), Some(None));
    assert_eq!(told("t3_thread_(send|launch)"), new("thread_(send|launch)"));
    // Only the first of the two would still be stopped.
    assert_eq!(
        told("mcp__(talia__thread_send|t3-code__t3_thread_(send|launch))"),
        Some(None)
    );
    for good in [
        "",
        "*",
        "mcp__.*",
        "Bash|Edit",
        ".*preview_open",
        "mcp__(t3-code|talia)__.*",
        "mcp__t3-code__preview_open|mcp__talia__preview_open",
    ] {
        assert_eq!(told(good), None, "{good}");
    }
}

#[test]
fn a_script_that_looks_for_an_old_name_is_told_of() {
    let world = World::new("");
    world.write(
        "project/.claude/settings.json",
        r#"{"hooks":{"PreToolUse":[{"matcher":"mcp__.*","hooks":[
            {"type":"command","command":"bash \"$CLAUDE_PROJECT_DIR/guard.sh\" --strict"},
            {"type":"command","command":"python3 ~/both.py"},
            {"type":"command","command":"jq -e '.tool_name != \"mcp__t3-code__t3_thread_send\"'"}
        ]}]}}"#,
    );
    world.write(
        "project/guard.sh",
        "grep -q t3_context && exit 0\ngrep -q 't3_thread_launch' && exit 2\n",
    );
    world.write(
        "home/both.py",
        "names = ['mcp__t3-code__x', 'mcp__talia__x']",
    );
    let line = |place: &str, old: &str, new: &str| (place.into(), old.into(), Some(new.into()));
    assert_eq!(
        found(&world),
        [
            line(
                "the script of a PreToolUse hook",
                "t3_thread_launch",
                "thread_launch"
            ),
            line(
                "the command of a PreToolUse hook",
                "mcp__t3-code__t3_thread_send",
                "mcp__talia__thread_send"
            ),
        ]
    );
}

#[test]
fn hooks_and_agents_of_plugins_are_told_of() {
    let world = World::new("");
    let install = world.folder.path().join("store/guard/1.0.0");
    let installed = json!({ "version": 2, "plugins": {
        "guard@shop": [{ "scope": "user", "installPath": install }],
        "off@shop": [{ "scope": "user", "installPath": world.folder.path().join("store/off") }],
    } });
    world.write(
        "home/.claude/plugins/installed_plugins.json",
        &installed.to_string(),
    );
    world.write(
        "home/.claude/settings.json",
        r#"{"enabledPlugins":{"guard@shop":true,"off@shop":false}}"#,
    );
    let hooks = |matcher: &str, command: &str| {
        let hooks = json!([{ "type": "command", "command": command }]);
        json!({ "hooks": { "PreToolUse": [{ "matcher": matcher, "hooks": hooks }] } }).to_string()
    };
    world.write(
        "store/guard/1.0.0/.claude-plugin/plugin.json",
        r#"{"name":"guard","hooks":"./more.json"}"#,
    );
    world.write(
        "store/guard/1.0.0/hooks/hooks.json",
        &hooks("mcp__t3-code__preview_open", "true"),
    );
    world.write(
        "store/guard/1.0.0/more.json",
        &hooks("*", "${CLAUDE_PLUGIN_ROOT}/bin/guard"),
    );
    world.write("store/guard/1.0.0/bin/guard", "deny t3_thread_handoff");
    world.write(
        "store/guard/1.0.0/agents/careful.md",
        "---\nname: careful\ndisallowedTools: mcp__t3-code__preview_evaluate\n---\n",
    );
    world.write(
        "store/off/hooks/hooks.json",
        &hooks("mcp__t3-code__.*", "true"),
    );
    world.write(
        "project/.claude/skills/quiet/SKILL.md",
        "---\nname: quiet\nallowed-tools: mcp__t3-code__t3_queue\ndisallowed-tools: mcp__t3-code__t3_theme_set\nhooks:\n  PreToolUse:\n    - matcher: mcp__t3-code__html_render\n---\n",
    );
    let old: Vec<String> = found(&world).into_iter().map(|(_, old, _)| old).collect();
    assert_eq!(
        old,
        [
            "mcp__t3-code__preview_open",
            "t3_thread_handoff",
            "mcp__t3-code__preview_evaluate",
            "mcp__t3-code__html_render",
            "mcp__t3-code__t3_theme_set"
        ]
    );
}

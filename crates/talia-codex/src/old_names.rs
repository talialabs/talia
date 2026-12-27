//! What a person wrote for Codex about talia's tools while they had upstream's
//! names, and which cannot go over: hooks, and the files of agents. Codex reads
//! them from its home and from the project. Rules about the server itself in
//! `config.toml` go on: `thread_params` gives them to the server's new name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use talia_agent_names as names;
use talia_claude::old_names::hooks::{Places, in_hooks};
use talia_claude::old_names::{Found, Kind, Told, files_below};

/// The settings of an MCP server that say what of it may be used.
const RESTRICTS: [&str; 5] = [
    "enabled",
    "enabled_tools",
    "disabled_tools",
    "default_tools_approval_mode",
    "tools",
];

/// For a person: rules for single tools count only when talia can rename them.
pub const CONFIG_UNREAD: &str = "Codex could not say what its `config.toml` has. If you switched off single tools of talia there by their old names (`t3_…`, under `mcp_servers.t3-code`), they are not switched off in this conversation. Write their new names there, without `t3_`, and this no longer depends on it.";

/// What a configuration says of talia's servers, by their old names, about what
/// of them may be used. The tools have their new names in it. What talia sets
/// itself counts before it, as with Codex's own way to join the two.
pub fn restrictions(config: &Value) -> BTreeMap<&'static str, Map<String, Value>> {
    let servers = [names::STORED_SERVER, names::STORED_DIRECT_SERVER];
    let restrictions = servers.map(|name| {
        let server = &config["mcp_servers"][name];
        let said = RESTRICTS.map(|key| (key.to_owned(), renamed(&server[key])));
        // On is what a server is anyway.
        let said = said.into_iter().filter(|(key, value)| {
            !(value.is_null() || key == "enabled" && *value == Value::Bool(true))
        });
        (name, said.collect::<Map<_, _>>())
    });
    let restrictions = restrictions.into_iter();
    restrictions.filter(|(_, said)| !said.is_empty()).collect()
}

/// A list of tools, or something about each.
fn renamed(value: &Value) -> Value {
    let shown = |tool: &str| names::shown(tool).to_owned();
    match value {
        Value::Array(tools) => tools
            .iter()
            .map(|tool| {
                tool.as_str()
                    .map_or(tool.clone(), |tool| shown(tool).into())
            })
            .collect(),
        Value::Object(tools) => {
            let tools = tools.iter();
            Value::Object(tools.map(|(tool, it)| (shown(tool), it.clone())).collect())
        }
        value => value.clone(),
    }
}

/// Reads many files, so it belongs on a blocking thread.
pub fn read(codex_home: &Path, home: &Path, cwd: Option<&str>) -> Told {
    let places = Places {
        home,
        project: cwd.map(Path::new),
        plugin: None,
    };
    let mut folders = vec![codex_home.to_owned()];
    for folder in cwd.into_iter().flat_map(|cwd| Path::new(cwd).ancestors()) {
        folders.push(folder.join(".codex"));
        if folder.join(".git").exists() || folder == home {
            break;
        }
    }
    folders.sort();
    folders.dedup();
    let mut found = Vec::new();
    for folder in &folders {
        let file = folder.join("hooks.json");
        found.extend(in_hooks(&file, json_file(&file).get("hooks"), &places));
        let file = folder.join("config.toml");
        found.extend(in_hooks(&file, toml_file(&file).get("hooks"), &places));
        let mut agents = files_below(vec![folder.join("agents")], "toml");
        agents.sort();
        for file in agents {
            let agent = toml_file(&file);
            found.extend(in_hooks(&file, agent.get("hooks"), &places));
            if !restrictions(&agent).is_empty() {
                found.push(Found {
                    kind: Kind::Agent,
                    file,
                    place: "the MCP server".into(),
                    old: format!("mcp_servers.{}", names::STORED_SERVER),
                    new: Some(format!("mcp_servers.{}", names::SERVER)),
                });
            }
        }
    }
    let config = toml_file(&codex_home.join("config.toml"));
    for plugin in plugins(codex_home, &config) {
        let places = Places {
            plugin: Some(&plugin),
            ..places
        };
        for name in ["hooks.json", "hooks/hooks.json"] {
            let file = plugin.join(name);
            found.extend(in_hooks(&file, json_file(&file).get("hooks"), &places));
        }
    }
    Told {
        found,
        ..Told::default()
    }
}

/// The folders of the plugins that are switched on, each version of them.
fn plugins(codex_home: &Path, config: &Value) -> Vec<PathBuf> {
    let plugins = config["plugins"].as_object().into_iter().flatten();
    let on = plugins.filter(|(_, plugin)| plugin["enabled"] != Value::Bool(false));
    let folders = on.filter_map(|(key, _)| {
        let (name, marketplace) = key.rsplit_once('@')?;
        let cache = codex_home.join("plugins/cache");
        std::fs::read_dir(cache.join(marketplace).join(name)).ok()
    });
    let mut folders: Vec<PathBuf> = folders
        .flat_map(|versions| versions.flatten().map(|version| version.path()))
        .collect();
    folders.sort();
    folders
}

/// Codex itself says it when a file is broken.
fn json_file(path: &Path) -> Value {
    let text = std::fs::read(path).unwrap_or_default();
    serde_json::from_slice(&text).unwrap_or(Value::Object(Map::new()))
}

fn toml_file(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    toml::from_str(&text).unwrap_or(Value::Object(Map::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_waits_for_an_old_name_is_found_everywhere() {
        let folder = tempfile::tempdir().unwrap();
        let write = |path: &str, text: &str| {
            let path = folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let hooks = |matcher: &str, command: &str| {
            format!(
                r#"{{"hooks":{{"PreToolUse":[{{"matcher":"{matcher}","hooks":[{{"type":"command","command":"{command}"}}]}}]}}}}"#
            )
        };
        write(
            "home/.codex/hooks.json",
            &hooks("mcp__t3-code__preview_open", "true"),
        );
        write(
            "home/.codex/config.toml",
            "[[hooks.PreToolUse]]\nmatcher = \"^mcp__t3.*\"\n[plugins.\"guard@shop\"]\nenabled = true\n[plugins.\"off@shop\"]\nenabled = false\n",
        );
        write(
            "home/.codex/agents/careful.toml",
            "name = \"careful\"\n[mcp_servers.t3-code]\nenabled_tools = [\"t3_thread_list\"]\n",
        );
        write("home/.codex/agents/plain.toml", "name = \"plain\"\n");
        write(
            "home/.codex/plugins/cache/shop/guard/1.0/hooks/hooks.json",
            &hooks("*", "${PLUGIN_ROOT}/guard"),
        );
        write("home/.codex/plugins/cache/shop/guard/1.0/guard", "t3_queue");
        write(
            "home/.codex/plugins/cache/shop/off/1.0/hooks.json",
            &hooks("t3_queue", "true"),
        );
        write("home/project/.git", "");
        write(
            "home/project/.codex/hooks.json",
            &hooks("mcp__t3-code__t3_queue", "true"),
        );
        write("home/project/below/file", "");

        let home = folder.path().join("home");
        let cwd = home.join("project/below").display().to_string();
        let told = read(&home.join(".codex"), &home, Some(&cwd));
        let mut old: Vec<_> = told.found.iter().map(|it| it.old.as_str()).collect();
        old.sort_unstable();
        assert_eq!(
            old,
            [
                "^mcp__t3.*",
                "mcp__t3-code__preview_open",
                "mcp__t3-code__t3_queue",
                "mcp_servers.t3-code",
                "t3_queue",
            ]
        );
        assert!(told.text().unwrap().contains("does not stop it now"));
    }
}

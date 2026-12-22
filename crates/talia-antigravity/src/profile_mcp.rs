//! The MCP servers `agy` loads from its profile's own files
//! (`readAntigravityProfileMcpNames`). A session that is given one of these
//! names again keeps a second copy of the server, so it is left out. Only names
//! are read.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::Deserialize;

/// Where a plugin says what it is, first found counts.
const MANIFESTS: [&[&str]; 3] = [
    &[".antigravity-plugin", "plugin.json"],
    &[".gemini-plugin", "plugin.json"],
    &["plugin.json"],
];

#[derive(Deserialize)]
struct Server {
    #[serde(default, deserialize_with = "present")]
    disabled: Option<bool>,
}

#[derive(Deserialize)]
struct Config {
    #[serde(rename = "mcpServers")]
    servers: BTreeMap<String, Server>,
}

#[derive(Deserialize)]
struct Preferences {
    #[serde(default, deserialize_with = "present")]
    plugins: Option<BTreeMap<String, Preference>>,
}

#[derive(Deserialize)]
struct Preference {
    #[serde(default, deserialize_with = "present")]
    enabled: Option<bool>,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default, deserialize_with = "present")]
    disabled: Option<bool>,
}

/// A key that is there has to hold a value: `null` does not fit upstream's
/// schema.
fn present<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn read<T: for<'a> Deserialize<'a>>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn enabled(config: &Path) -> Vec<String> {
    let Some(config) = read::<Config>(config) else {
        return Vec::new();
    };
    let on = config.servers.into_iter();
    on.filter(|(_, server)| server.disabled != Some(true))
        .map(|(name, _)| name)
        .collect()
}

/// Whether `agy` loads the plugin: not without a manifest, with one that does
/// not parse, or with `"disabled": true` unless the preferences enable it.
fn loaded(plugin: &Path, preferred: Option<bool>) -> bool {
    if preferred == Some(false) {
        return false;
    }
    for manifest in MANIFESTS {
        let path = manifest
            .iter()
            .fold(plugin.to_owned(), |path, part| path.join(part));
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let manifest = serde_json::from_str::<Manifest>(text);
        return manifest
            .is_ok_and(|manifest| manifest.disabled != Some(true) || preferred == Some(true));
    }
    false
}

pub(crate) fn names(profile: &Path) -> BTreeSet<String> {
    let config = profile.join("config");
    let mut names: BTreeSet<String> = enabled(&config.join("mcp_config.json"))
        .into_iter()
        .collect();
    let folder = config.join("plugins");
    let Ok(entries) = fs::read_dir(&folder) else {
        return names;
    };
    let preferences = read::<Preferences>(&config.join("config.json"));
    let preferences = preferences.and_then(|preferences| preferences.plugins);
    for entry in entries.flatten() {
        let may_be_folder = entry
            .file_type()
            .is_ok_and(|kind| kind.is_dir() || kind.is_symlink());
        let Ok(plugin) = entry.file_name().into_string() else {
            continue;
        };
        let preferred = preferences
            .as_ref()
            .and_then(|preferences| preferences.get(&plugin))
            .and_then(|preference| preference.enabled);
        if !may_be_folder || !loaded(&entry.path(), preferred) {
            continue;
        }
        // `agy` names a plugin's server `<plugin>_<server>`.
        let theirs = enabled(&entry.path().join("mcp_config.json"));
        names.extend(theirs.into_iter().map(|name| format!("{plugin}_{name}")));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    #[test]
    fn the_profiles_servers_and_those_of_its_loaded_plugins_are_named() {
        let profile = tempfile::tempdir().unwrap();
        let root = profile.path();
        assert!(names(root).is_empty());
        write(
            root,
            "config/mcp_config.json",
            r#"{"mcpServers": {"own": {"command": "x"}, "off": {"disabled": true}}}"#,
        );
        let servers = r#"{"mcpServers": {"tool": {}}}"#;
        for (plugin, manifest) in [
            ("on", "{}"),
            ("off", r#"{"disabled": true}"#),
            ("forced", r#"{"disabled": true}"#),
            ("broken", "{"),
            ("refused", "{}"),
        ] {
            write(
                root,
                &format!("config/plugins/{plugin}/plugin.json"),
                manifest,
            );
            write(
                root,
                &format!("config/plugins/{plugin}/mcp_config.json"),
                servers,
            );
        }
        write(root, "config/plugins/bare/mcp_config.json", servers);
        write(
            root,
            "config/config.json",
            r#"{"plugins": {"forced": {"enabled": true}, "refused": {"enabled": false}}}"#,
        );
        let found: Vec<String> = names(root).into_iter().collect();
        assert_eq!(found, ["forced_tool", "on_tool", "own"]);
    }
}

//! Whether a CLI is to connect to Claude in Chrome (`resolveClaudeInChrome`,
//! `ClaudeChrome.ts`). Looks which extensions the browsers of the server's user
//! have and at what Claude's account file says of them; writes nothing.

use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;
use talia_prims::js;

use crate::launch;
use crate::settings::{Instance, var};

/// The Chrome Web Store id of the extension Claude Code connects to.
const EXTENSION: &str = "fcoeoabgfenejglbffodgkkbkcdhcgfn";

/// The Chromium-family browsers Claude Code connects to, by their user data
/// folders.
fn browsers(home: &Path, config_home: Option<&str>) -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        let support = home.join("Library/Application Support");
        return [
            "Google/Chrome",
            "Google/Chrome Beta",
            "Google/Chrome Canary",
            "Chromium",
            "Microsoft Edge",
            "BraveSoftware/Brave-Browser",
            "Arc/User Data",
            "Vivaldi",
            "com.operasoftware.Opera",
        ]
        .map(|folder| support.join(folder))
        .to_vec();
    }
    // The XDG spec ignores an empty or relative one.
    let config = config_home
        .map(Path::new)
        .filter(|dir| dir.is_absolute())
        .map_or_else(|| home.join(".config"), Path::to_path_buf);
    [
        "google-chrome",
        "google-chrome-beta",
        "google-chrome-unstable",
        "chromium",
        "microsoft-edge",
        "BraveSoftware/Brave-Browser",
        "vivaldi",
        "opera",
    ]
    .map(|folder| config.join(folder))
    .to_vec()
}

fn is_profile(name: &str) -> bool {
    let numbered = name.strip_prefix("Profile ").is_some_and(|number| {
        !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
    });
    name == "Default" || numbered
}

fn has_extension(browser: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(browser) else {
        return false;
    };
    let profiles = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| is_profile(name));
    // Opera keeps its one profile in the data folder itself.
    std::iter::once(String::new())
        .chain(profiles)
        .any(|profile| {
            let extensions = browser.join(profile).join("Extensions");
            extensions.join(EXTENSION).exists()
        })
}

/// Claude Code's "Enabled by default" of `/chrome`. An account file that is
/// there and cannot be read counts as off, so that a failure never overrides
/// a person who turned it off.
fn not_turned_off(account: &Path) -> bool {
    let text = match std::fs::read_to_string(account) {
        Ok(text) => text,
        Err(error) => return error.kind() == io::ErrorKind::NotFound,
    };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Object(config)) => {
            config.get("claudeInChromeDefaultEnabled") != Some(&Value::Bool(false))
        }
        _ => false,
    }
}

/// For a session that has the server's browser tools.
pub(crate) fn wanted(instance: &Instance, cwd: Option<&str>) -> bool {
    // Somebody has decided already.
    let mut names = instance.env.keys();
    if names.any(|name| name.eq_ignore_ascii_case("CLAUDE_CODE_ENABLE_CFC")) {
        return false;
    }
    let flags = launch::flags(&instance.settings.launch_args);
    if flags.contains_key("chrome") || flags.contains_key("no-chrome") {
        return false;
    }
    let home = &instance.places.home;
    let config_home = var(&instance.env, "XDG_CONFIG_HOME");
    if !browsers(home, config_home)
        .iter()
        .any(|browser| has_extension(browser))
    {
        return false;
    }
    let config = var(&instance.env, "CLAUDE_CONFIG_DIR").map(js::trim);
    let account = match config.filter(|dir| !dir.is_empty()) {
        Some(dir) => launch::resolve(cwd, dir).join(".claude.json"),
        None => home.join(".claude.json"),
    };
    not_turned_off(&account)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_profile_with_the_extension_counts_unless_claude_was_told_not() {
        let home = tempfile::tempdir().unwrap();
        let account = home.path().join(".claude.json");
        let browser = browsers(home.path(), None).remove(0);
        assert!(!has_extension(&browser));
        fs::create_dir_all(browser.join("Profile x/Extensions").join(EXTENSION)).unwrap();
        assert!(!has_extension(&browser));
        fs::create_dir_all(browser.join("Profile 2/Extensions").join(EXTENSION)).unwrap();
        assert!(has_extension(&browser));

        assert!(not_turned_off(&account));
        for (text, on) in [
            ("{}", true),
            (r#"{"claudeInChromeDefaultEnabled": true}"#, true),
            (r#"{"claudeInChromeDefaultEnabled": false}"#, false),
            ("[]", false),
            ("not json", false),
        ] {
            fs::write(&account, text).unwrap();
            assert_eq!(not_turned_off(&account), on, "{text}");
        }
    }
}

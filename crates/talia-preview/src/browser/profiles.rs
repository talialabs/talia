//! Where a profile's cookies live, and what a page is allowed beyond the web's
//! usual. Security-relevant: a profile id comes from a client or an agent and
//! names a directory, and the permissions decide what a page can reach.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::tools::broker::HostError;

pub const DEFAULT: &str = "default";
/// Kept in memory and gone with its tab.
pub const INCOGNITO: &str = "incognito";

/// The profiles there are (`BUILT_IN_BROWSER_PROFILES`): id and name.
const BUILT_IN: [(&str, &str); 2] = [(DEFAULT, "Default"), (INCOGNITO, "Incognito")];

/// The profiles as an agent is told of them.
#[must_use]
pub fn listed() -> Value {
    BUILT_IN
        .iter()
        .map(|(id, name)| {
            let mut profile = json!({ "id": id, "name": name });
            if *id == INCOGNITO {
                profile["incognito"] = true.into();
            }
            profile
        })
        .collect()
}

/// The profile an agent asked for by id or name.
pub(crate) fn resolve(asked: Option<&str>) -> Result<Option<String>, HostError> {
    let Some(asked) = asked else { return Ok(None) };
    let wanted = asked.to_lowercase();
    let found = BUILT_IN.iter().find(|(id, _)| *id == asked).or_else(|| {
        BUILT_IN
            .iter()
            .find(|(_, name)| name.to_lowercase() == wanted)
    });
    match found {
        Some((id, _)) => Ok(Some((*id).to_owned())),
        None => {
            let choices: Vec<String> = BUILT_IN
                .iter()
                .map(|(id, name)| format!("{name} (id {id})"))
                .collect();
            Err(HostError {
                tag: "PreviewAutomationUnknownProfileError".to_owned(),
                message: format!(
                    "No browser profile is named \"{asked}\". Use one of: {}.",
                    choices.join(", ")
                ),
                detail: None,
            })
        }
    }
}

/// `encodeURIComponent`, with `.` and `..` spelled out, so that no id leaves
/// the directory of profiles or names it.
#[must_use]
pub fn directory_name(profile: &str) -> String {
    let mut name = String::with_capacity(profile.len());
    for byte in profile.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            name.push(char::from(byte));
        } else {
            name.push_str(&format!("%{byte:02X}"));
        }
    }
    if name == "." || name == ".." {
        name = name.replace('.', "%2E");
    }
    name
}

/// `<state>/server-browser/profiles/<id>`.
#[must_use]
pub fn directory(state_dir: &Path, profile: &str) -> PathBuf {
    state_dir
        .join("server-browser/profiles")
        .join(directory_name(profile))
}

/// The directory of the browser whose tabs share nothing with any profile.
#[must_use]
pub fn scratch_directory(state_dir: &Path) -> PathBuf {
    state_dir.join("server-browser/scratch")
}

/// Upstream's grant (`setPreviewPermissions`): the clipboard, and the machine's
/// own loopback, so that a page can talk to a local server beside it. Not the
/// local network.
#[must_use]
pub fn permissions(browser_context: Option<&str>) -> Value {
    let mut params = json!({
        "permissions": ["clipboardSanitizedWrite", "loopbackNetwork"],
    });
    if let Some(context) = browser_context {
        params["browserContextId"] = context.into();
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_id_leaves_the_directory_of_profiles() {
        for (id, name) in [
            ("default", "default"),
            ("..", "%2E%2E"),
            (".", "%2E"),
            ("../../x", "..%2F..%2Fx"),
            ("/etc", "%2Fetc"),
            ("a b\0", "a%20b%00"),
            ("é", "%C3%A9"),
        ] {
            assert_eq!(directory_name(id), name);
            assert!(!directory_name(id).contains('/'));
        }
        let base = Path::new("/state");
        assert!(directory(base, "../..").starts_with("/state/server-browser/profiles"));
    }
}
